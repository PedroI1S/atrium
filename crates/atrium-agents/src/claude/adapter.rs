//! `ClaudeAdapter`: runs Claude Code headless and routes every tool call
//! through the [`ToolGate`].
//!
//! # How the gate sees every tool call
//!
//! The session starts `claude -p --input-format stream-json --output-format
//! stream-json --permission-prompt-tool stdio` and sends an `initialize`
//! control request that registers a `PreToolUse` **hook callback**. Claude
//! Code then sends a `hook_callback` control request before every tool call
//! (built-ins, MCP tools, subagent tools), and we answer it from the gate:
//!
//! - `Allow` → `permissionDecision: allow`;
//! - `Deny` → `permissionDecision: deny` (the tool never runs);
//! - `Ask { ticket }` → `permissionDecision: ask`, which makes Claude Code
//!   send a `can_use_tool` request for the same `tool_use_id`; that becomes
//!   [`AgentEvent::ApprovalRequested`] (with the ticket's id) and waits for
//!   the client.
//!
//! Anything that goes wrong on our side (gate panics, times out, malformed
//! request) answers `deny`. Claude Code fails **open** on an error response
//! or an invalid decision, so the adapter must always send an explicit one;
//! it fails closed only on its own hook timeout.
//!
//! # Approvals are redeemed (D-046)
//!
//! `ResolveApproval { Allow }` calls [`ToolGate::redeem`] immediately before
//! answering `can_use_tool`, with a [`ToolCheck`] built from that request's
//! own payload. Only an `Allow` from `redeem` lets the tool run; anything
//! else, and every other decision, answers deny. An approval whose request
//! was cancelled or whose turn ended is gone: a late `Allow` changes nothing.
//!
//! # A request is always answered (M2S1-16)
//!
//! Claude Code waits for the answer to a hook call or `can_use_tool` without a
//! time limit of its own that we could rely on, so a request the adapter gives
//! up is answered `deny` ([`Actor::give_up`]): at the end of its turn, when its
//! subagent ends, when the CLI withdraws it, and, before stdin closes, when the
//! session ends.
//!
//! A background subagent's request belongs to no turn: it stays open when one
//! ends, and its [`ToolCheck::turn`] is [`NO_TURN`], so what a gate does at the
//! end of a turn doesn't touch it either. The normalizer knows which subagents
//! those are.
//!
//! # Interrupts and shutdown
//!
//! `SessionCommand::Interrupt` sends the `interrupt` control request. Claude
//! Code ends the turn with a `result` (`error_during_execution`) and stays
//! alive for the next message. If the turn doesn't end within
//! [`SHUTDOWN_GRACE`], the session ends (the adapter never spawns a second
//! process; the daemon resumes in a new incarnation). `Shutdown` closes
//! stdin, waits [`SHUTDOWN_GRACE`], then `atrium_host::supervise::terminate`
//! kills the process group. The closing events go through a bounded tail and
//! are delivered when the receiver drains.

use std::collections::{HashMap, VecDeque};
use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use atrium_host::supervise::{self, ProcessIdentity, SupervisedChild};
use atrium_protocol::agent::{
    AgentEvent, AgentEventEnvelope, ApprovalDecision, Provider, QuestionAnswer, SessionCommand,
};
use atrium_protocol::limits::{
    MAX_DIAGNOSTIC_LINE_BYTES, MAX_PARTIAL_ARGS_BYTES, MAX_PENDING_REQUESTS,
    MAX_PROVIDER_RECORD_BYTES, TERMINAL_TAIL_EVENTS,
};
use atrium_protocol::policy::{
    ClassCoverage, Coverage, EnforcementDescriptor, EnforcementReason, ReasonCode, ToolClass,
};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncWriteExt, BufReader};
use tokio::process::Command;
use tokio::sync::{Notify, OwnedSemaphorePermit, Semaphore, mpsc, oneshot};
use tokio::task::{AbortHandle, JoinHandle, JoinSet};
use tokio::time::{Instant as TokioInstant, sleep_until, timeout, timeout_at};

use super::normalizer::{
    ClaudeNormalizer, DEADLINE_INTERRUPT, DEADLINE_RECORD_TOO_LARGE, NO_TURN, outlives_turn,
};
use super::settings::{InspectInput, Inspection, inspect};
use super::tools::{UNKNOWN_CWD, command_cwd, gate_key, tool_check_in};
use crate::fixture::FixtureLine;
use crate::{
    AdapterError, AdapterInput, AgentAdapter, ApprovalTicket, BoxFuture, COMMAND_BUFFER,
    EVENT_BUFFER, GateDecision, Normalizer, PermissionPolicy, SHUTDOWN_GRACE, STARTUP_TIMEOUT,
    Session, SessionConfig, ToolCheck, ToolGate, Transport,
};

const INIT_REQUEST_ID: &str = "atrium-init";
const HOOK_CALLBACK_ID: &str = "atrium-pre-tool-use";
const ASK_USER_QUESTION: &str = "AskUserQuestion";
/// Why a subagent's request is refused without asking the gate.
const REFUSED: &str = "no running subagent and call belong to the request";
/// Events held back when the client is not reading, before the adapter stops
/// reading the provider (the pipe then applies backpressure to Claude Code).
const PENDING_LIMIT: usize = 4096;
/// Maximum number of inner `gate.check` / `gate.question_ticket` calls (and
/// their compensation withdrawals) that may be outstanding at once.
const MAX_IN_FLIGHT_GATE_CALLS: usize = MAX_PENDING_REQUESTS;
/// How often a provider that closed nothing is checked for being gone (a
/// grandchild can keep its pipes open after it exited).
const ALIVE_POLL: Duration = Duration::from_millis(500);
/// `claude --version` must answer within this.
const VERSION_TIMEOUT: Duration = Duration::from_secs(5);
/// Longest stderr line kept (the rest of the line is dropped).
const STDERR_LINE_BYTES: usize = MAX_DIAGNOSTIC_LINE_BYTES;

/// The CLI versions the fixtures were recorded with (and so the only ones a
/// session can be Full on).
pub const TESTED_VERSIONS: &[&str] = &["2.1.308"];

/// The CLI versions a recording shows to accept `--thinking-display` (contract
/// M2 stage 1 §8, M2S1-17). The flag isn't in `--help`, and a CLI that refuses
/// it doesn't start, so a version is listed only on that evidence: the live
/// `thinking-text` fixture. Without the flag, thinking is shown with its time
/// only.
pub const THINKING_DISPLAY_VERSIONS: &[&str] = &["2.1.308"];

/// The arguments that ask for summarised thinking text: none unless `version`
/// is one of `accepted`.
pub fn thinking_display_args(version: Option<&str>, accepted: &[&str]) -> Vec<String> {
    if version.is_some_and(|v| accepted.contains(&v)) {
        vec!["--thinking-display".to_owned(), "summarized".to_owned()]
    } else {
        Vec::new()
    }
}

/// Knobs that are not part of the shared [`SessionConfig`].
#[derive(Clone)]
pub struct ClaudeOptions {
    /// `--setting-sources` value. `None` leaves Claude Code's default (user,
    /// project and local settings). The recorder uses an empty list so
    /// fixtures don't carry the recorder's personal configuration.
    pub setting_sources: Option<String>,
    /// Extra CLI arguments, appended last. `--settings` and `--plugin-dir`
    /// are inspected for the enforcement descriptor.
    pub extra_args: Vec<String>,
    /// How long the gate has to answer a call before it is denied.
    pub gate_deadline: Duration,
    /// Override for how long `drain_withdrawals` waits before detaching slow
    /// withdrawals in the background (defaults to `gate_deadline`). Bounds only
    /// the drain; `gate_deadline` itself is unchanged.
    pub withdraw_timeout: Option<Duration>,
    /// Managed settings files to inspect; `None` = this platform's defaults.
    pub managed_settings: Option<Vec<PathBuf>>,
    /// Receives every [`AdapterInput`] with the time since the session
    /// started, for the fixture recorder.
    pub tap: Option<mpsc::UnboundedSender<FixtureLine>>,
}

impl Default for ClaudeOptions {
    fn default() -> Self {
        Self {
            setting_sources: None,
            extra_args: Vec::new(),
            gate_deadline: Duration::from_secs(20),
            withdraw_timeout: None,
            managed_settings: None,
            tap: None,
        }
    }
}

#[derive(Default)]
pub struct ClaudeAdapter {
    options: ClaudeOptions,
}

impl ClaudeAdapter {
    pub fn new(options: ClaudeOptions) -> Self {
        Self { options }
    }
}

fn program_of(config: &SessionConfig) -> PathBuf {
    config
        .program
        .clone()
        .unwrap_or_else(|| PathBuf::from("claude"))
}

/// `claude --version`, e.g. `2.1.308 (Claude Code)` → `2.1.308`.
async fn cli_version(config: &SessionConfig) -> Option<String> {
    let mut cmd = Command::new(program_of(config));
    cmd.arg("--version")
        .current_dir(&config.cwd)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    cmd.envs(config.env.iter().map(|(k, v)| (k, v)));
    let out = timeout(VERSION_TIMEOUT, cmd.output()).await.ok()?.ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let first = text.split_whitespace().next()?;
    first
        .chars()
        .next()
        .is_some_and(|c| c.is_ascii_digit())
        .then(|| first.to_owned())
}

/// What the evidence supports, per tool class. Every class is intercepted by
/// the `PreToolUse` hook, which fires for built-ins, MCP tools, subagent
/// tools and Claude's own tools in every permission mode.
fn coverage() -> Vec<ClassCoverage> {
    let ev = |class: ToolClass, evidence: &str| ClassCoverage {
        class,
        coverage: Coverage::Intercepted,
        evidence: Some(format!("fixtures/agents/claude/{evidence}")),
    };
    vec![
        ev(ToolClass::Read, "gate-deny"),
        ev(ToolClass::Edit, "gate-deny-edit"),
        // Claude Code has no delete or move tool: `rm` and `mv` run through
        // Bash, which the hook intercepts.
        ev(ToolClass::Delete, "gate-deny-delete"),
        ev(ToolClass::Move, "gate-deny-delete"),
        ev(ToolClass::Search, "gate-deny"),
        ev(ToolClass::Execute, "gate-deny-exec"),
        ev(ToolClass::Fetch, "gate-deny-fetch"),
        ev(ToolClass::Mcp, "gate-deny-mcp"),
        ev(ToolClass::Subagent, "gate-deny-subagent"),
        // The hook is generic: Claude's own tools (ToolSearch, Skill,
        // Monitor...) pass the same gate.
        ev(ToolClass::ProviderSpecific, "mcp-allow"),
    ]
}

/// What the session knows to build its descriptor from.
#[derive(Clone)]
struct DescriptorInputs {
    cwd: PathBuf,
    env: Vec<(String, String)>,
    setting_sources: Option<String>,
    extra_args: Vec<String>,
    managed: Option<Vec<PathBuf>>,
    version: Option<String>,
    gate_unreachable: bool,
}

impl DescriptorInputs {
    fn descriptor(&self) -> EnforcementDescriptor {
        let Inspection {
            sources,
            mut reasons,
        } = inspect(&InspectInput {
            cwd: &self.cwd,
            env: &self.env,
            setting_sources: self.setting_sources.as_deref(),
            extra_args: &self.extra_args,
            managed: self.managed.as_deref(),
        });
        if self.gate_unreachable {
            reasons.push(EnforcementReason {
                code: ReasonCode::GateUnreachable,
                message: "The policy gate didn't answer; calls were denied".to_owned(),
            });
        }
        let tested = self
            .version
            .as_deref()
            .is_some_and(|v| TESTED_VERSIONS.contains(&v));
        EnforcementDescriptor::evaluate(
            Provider::Claude,
            self.version.clone(),
            tested,
            coverage(),
            sources,
            reasons,
        )
    }
}

impl AgentAdapter for ClaudeAdapter {
    fn provider(&self) -> Provider {
        Provider::Claude
    }

    fn tested_versions(&self) -> &'static [&'static str] {
        TESTED_VERSIONS
    }

    fn probe<'a>(&'a self, config: &'a SessionConfig) -> BoxFuture<'a, EnforcementDescriptor> {
        Box::pin(async move {
            let version = cli_version(config).await;
            self.inputs(config, version).descriptor()
        })
    }

    fn start(
        &self,
        config: SessionConfig,
        transport: Transport,
    ) -> BoxFuture<'_, Result<Session, AdapterError>> {
        let options = self.options.clone();
        Box::pin(async move {
            match transport {
                Transport::Local => {}
                #[allow(unreachable_patterns)]
                _ => return Err(AdapterError::Unsupported("transport".into())),
            }
            let version = cli_version(&config).await;
            let inputs = self.inputs(&config, version);
            let descriptor = inputs.descriptor();
            let (events_tx, events_rx) = mpsc::channel(EVENT_BUFFER);
            let (commands_tx, commands_rx) = mpsc::channel(COMMAND_BUFFER);
            let mut actor = Actor::new(
                config,
                options,
                inputs,
                descriptor.clone(),
                events_tx,
                commands_rx,
            )?;
            let identity = actor.launch()?;
            // If this future is dropped during the handshake, `Proc`'s drop
            // kills the whole process group.
            if let Err(e) = actor.handshake().await {
                actor.discard();
                return Err(e);
            }
            tokio::spawn(actor.run());
            Ok(Session {
                descriptor,
                process: Some(identity),
                events: events_rx,
                commands: commands_tx,
            })
        })
    }
}

impl ClaudeAdapter {
    fn inputs(&self, config: &SessionConfig, version: Option<String>) -> DescriptorInputs {
        DescriptorInputs {
            cwd: config.cwd.clone(),
            env: config.env.clone(),
            setting_sources: self.options.setting_sources.clone(),
            extra_args: self.options.extra_args.clone(),
            managed: self.options.managed_settings.clone(),
            version,
            gate_unreachable: false,
        }
    }
}

// ---------------------------------------------------------------------------

enum Out {
    Stdout(String),
    Stderr(String),
    /// A stdout record longer than [`MAX_PROVIDER_RECORD_BYTES`]; the reader
    /// stops.
    Oversize,
}

enum Ev {
    Command(Option<SessionCommand>),
    Internal(Box<Internal>),
    Withdraw(ApprovalTicket, Option<OwnedSemaphorePermit>),
    InterruptDeadline,
    Flushed,
    ConsumerGone,
    Output(Option<Out>),
    AlivePoll,
}

enum Internal {
    Gate {
        reply: Reply,
        check: ToolCheck,
        decision: GateDecision,
        failed: bool,
        permit: Option<OwnedSemaphorePermit>,
    },
    Redeem {
        native: String,
        ticket: ApprovalTicket,
        check: ToolCheck,
        input: Value,
        decision: GateDecision,
        failed: bool,
    },
    Question {
        native: String,
        ticket: Option<ApprovalTicket>,
        input: Value,
        failed: bool,
        permit: Option<OwnedSemaphorePermit>,
    },
}

struct InFlightCheck {
    count: Arc<AtomicUsize>,
    settled: Arc<Notify>,
    permit: Option<OwnedSemaphorePermit>,
}

impl InFlightCheck {
    fn try_enter(
        permits: &Arc<Semaphore>,
        count: &Arc<AtomicUsize>,
        settled: &Arc<Notify>,
    ) -> Option<Self> {
        let permit = permits.clone().try_acquire_owned().ok()?;
        count.fetch_add(1, Ordering::AcqRel);
        Some(Self {
            count: count.clone(),
            settled: settled.clone(),
            permit: Some(permit),
        })
    }

    fn take_permit(&mut self) -> Option<OwnedSemaphorePermit> {
        self.permit.take()
    }

    fn restore_permit(&mut self, permit: Option<OwnedSemaphorePermit>) {
        self.permit = permit;
    }
}

impl Drop for InFlightCheck {
    fn drop(&mut self) {
        drop(self.permit.take());
        if self.count.fetch_sub(1, Ordering::AcqRel) == 1 {
            self.settled.notify_waiters();
        }
    }
}

struct OrphanGuard {
    ticket: Option<ApprovalTicket>,
    withdraw_tx: mpsc::UnboundedSender<(ApprovalTicket, Option<OwnedSemaphorePermit>)>,
    gate: Arc<dyn ToolGate>,
    in_flight: Option<InFlightCheck>,
}

impl OrphanGuard {
    fn arm(
        ticket: Option<ApprovalTicket>,
        withdraw_tx: mpsc::UnboundedSender<(ApprovalTicket, Option<OwnedSemaphorePermit>)>,
        gate: Arc<dyn ToolGate>,
        in_flight: Option<InFlightCheck>,
    ) -> Self {
        Self {
            ticket,
            withdraw_tx,
            gate,
            in_flight,
        }
    }

    fn set_ticket(&mut self, ticket: Option<ApprovalTicket>) {
        self.ticket = ticket;
    }

    fn take_permit(&mut self) -> Option<OwnedSemaphorePermit> {
        self.in_flight.as_mut().and_then(InFlightCheck::take_permit)
    }

    fn restore_permit(&mut self, permit: Option<OwnedSemaphorePermit>) {
        if let Some(in_flight) = self.in_flight.as_mut() {
            in_flight.restore_permit(permit);
        }
    }

    fn disarm(&mut self) {
        self.ticket = None;
    }
}

impl Drop for OrphanGuard {
    fn drop(&mut self) {
        let mut in_flight = self.in_flight.take();
        if let Some(ticket) = self.ticket.take() {
            let permit = in_flight.as_mut().and_then(InFlightCheck::take_permit);
            if let Err(mpsc::error::SendError((ticket, permit))) =
                self.withdraw_tx.send((ticket, permit))
                && let Ok(handle) = tokio::runtime::Handle::try_current()
            {
                let gate = self.gate.clone();
                handle.spawn(async move {
                    let _keep_inflight = in_flight;
                    let _keep_permit = permit;
                    gate.withdraw(&ticket).await;
                });
            }
        }
    }
}

/// What to do with a gate decision.
enum Reply {
    /// A `PreToolUse` hook callback.
    Hook { request_id: String },
    /// A `can_use_tool` request the CLI asked directly.
    CanUse { request_id: String, input: Value },
}

impl Reply {
    /// The request this answers, in its own namespace.
    fn key(&self) -> Req {
        match self {
            Reply::Hook { request_id } => Req::Hook(request_id.clone()),
            Reply::CanUse { request_id, .. } => Req::CanUse(request_id.clone()),
        }
    }
}

/// A request of the provider. A hook call and a `can_use_tool` request are
/// two requests even when the CLI gives them the same id: answering one
/// must not retire the other.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
enum Req {
    Hook(String),
    CanUse(String),
}

/// Who asked, and the turn the request was bound to when it arrived
/// ([`ClaudeNormalizer::request_turn`]).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Origin {
    /// The subagent's `agent_id`; `None` for the main thread.
    agent: Option<String>,
    turn: u32,
}

impl Origin {
    fn outlives_turn(&self) -> bool {
        outlives_turn(self.agent.as_deref(), self.turn)
    }
}

/// A `can_use_tool` approval waiting for the client, by ticket id.
struct PendingApproval {
    native: String,
    ticket: ApprovalTicket,
    permit: Option<OwnedSemaphorePermit>,
    tool_use_id: Option<String>,
    name: String,
    input: Value,
    /// The folder a command runs in, as [`command_cwd`] gives it.
    cwd: Option<String>,
}

struct AbortOnDrop(AbortHandle);

impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        self.0.abort();
    }
}

struct TempDir(PathBuf);

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

struct Proc {
    /// `None` once `stop_process` has taken it to terminate and reap it.
    child: Option<SupervisedChild>,
    identity: ProcessIdentity,
    stdin_tx: Option<mpsc::UnboundedSender<String>>,
    writer: JoinHandle<()>,
    readers: Vec<JoinHandle<()>>,
}

impl Drop for Proc {
    /// A `Proc` dropped while its process is still ours (a `start` abandoned
    /// during the handshake, a panicked session task) must not leave the
    /// process group behind: `kill_on_drop` reaches the leader only.
    ///
    /// The group is killed with `supervise::terminate_blocking` (it signals the
    /// group while the leader is still unreaped, so the group id can't have
    /// been reused, and only then reaps it without relying on any tokio
    /// runtime's reactor): here and now on a plain thread, on a short-lived
    /// thread when the caller has a runtime (which may be going away or
    /// blocked). `kill_recorded` is not enough: it signals nothing once the
    /// leader has exited, even as an unreaped zombie with its children still
    /// in the group (round 3, minor 5).
    fn drop(&mut self) {
        let Some(child) = self.child.take() else {
            return;
        };
        if tokio::runtime::Handle::try_current().is_ok() {
            std::thread::spawn(move || terminate_now(child));
        } else {
            terminate_now(child);
        }
    }
}

/// [`supervise::terminate_blocking`] with no grace; blocks without touching any
/// tokio runtime. Not to be called from inside a runtime.
fn terminate_now(mut child: SupervisedChild) {
    let _ = supervise::terminate_blocking(&mut child, Duration::ZERO);
}

/// A hook `ask`: its ticket waits for the `can_use_tool` that follows.
struct HookAsked {
    call_id: Option<String>,
    ticket: ApprovalTicket,
    permit: Option<OwnedSemaphorePermit>,
    origin: Origin,
}

struct Actor {
    config: SessionConfig,
    options: ClaudeOptions,
    gate: Arc<dyn ToolGate>,
    norm: ClaudeNormalizer,
    started: Instant,
    seq: u64,

    inputs: DescriptorInputs,
    descriptor: EnforcementDescriptor,

    events_tx: mpsc::Sender<AgentEventEnvelope>,
    commands_rx: Option<mpsc::Receiver<SessionCommand>>,
    internal_tx: mpsc::UnboundedSender<Internal>,
    internal_rx: mpsc::UnboundedReceiver<Internal>,
    withdraw_tx: mpsc::UnboundedSender<(ApprovalTicket, Option<OwnedSemaphorePermit>)>,
    withdraw_rx: mpsc::UnboundedReceiver<(ApprovalTicket, Option<OwnedSemaphorePermit>)>,
    pending: VecDeque<AgentEventEnvelope>,
    /// Closing events queued since the session began ending.
    closing: usize,
    finishing: bool,

    proc: Option<Proc>,
    out_rx: Option<mpsc::Receiver<Out>>,
    interrupt_deadline: Option<TokioInstant>,
    queue: VecDeque<String>,
    shutting_down: bool,
    /// In-flight gate calls; aborted when the session ends.
    gates: JoinSet<()>,
    /// Admission bound on inner `gate.check` / `gate.question_ticket` calls
    /// (including cancelled/timed-out calls still running or awaiting withdrawal).
    gate_permits: Arc<Semaphore>,
    /// Number of inner `gate.check` / `gate.question_ticket` tasks still running
    /// or holding an unclaimed `OrphanGuard`, so shutdown drains their withdrawals.
    gate_in_flight: Arc<AtomicUsize>,
    gate_settled: Arc<Notify>,

    /// The spellings of the session's folder: as configured, and resolved.
    session_dirs: Vec<PathBuf>,
    /// The folder the hook named for a call, by `tool_use_id`, until the call
    /// is over: `can_use_tool` doesn't carry it.
    cwds: HashMap<String, (Origin, Option<String>)>,
    /// Gate keys the hook answered `ask` for.
    hook_asked: HashMap<String, VecDeque<HookAsked>>,
    /// Requests of the provider (hook calls and `can_use_tool`, by its own
    /// ids) not answered yet. An answer for one that is not here is never
    /// sent: it has had its answer already.
    live: HashMap<Req, Origin>,
    /// The gate tasks in flight, by request.
    inflight: HashMap<Req, AbortHandle>,
    approvals: HashMap<String, PendingApproval>,
    /// Approvals currently in flight for `gate.redeem`, by native `can_use_tool` id.
    redeeming: HashMap<String, (ApprovalTicket, Option<OwnedSemaphorePermit>)>,
    /// Questions waiting for an answer, by ticket id: (native id, input, permit).
    questions: HashMap<String, (String, Value, Option<OwnedSemaphorePermit>)>,
    /// Tickets withdrawn by the provider, turn end, or unmatched hook `Ask`,
    /// drained asynchronously via `ToolGate::withdraw` (retaining any inner
    /// gate permit until compensation settles).
    pending_withdrawals: Vec<(ApprovalTicket, Option<OwnedSemaphorePermit>)>,

    mcp_dir: Option<TempDir>,
    mcp_path: PathBuf,
}

static SESSION_COUNTER: AtomicU64 = AtomicU64::new(0);

impl Actor {
    /// Single construction site for [`Actor`]; the withdraw timeout comes from
    /// `options.withdraw_timeout`.
    fn new(
        config: SessionConfig,
        options: ClaudeOptions,
        inputs: DescriptorInputs,
        descriptor: EnforcementDescriptor,
        events_tx: mpsc::Sender<AgentEventEnvelope>,
        commands_rx: mpsc::Receiver<SessionCommand>,
    ) -> Result<Self, AdapterError> {
        // A fresh name each try: a folder someone else made at a name is
        // never reused (gate finding N9).
        let names = (0..PRIVATE_DIR_TRIES).map(|_| {
            format!(
                "atrium-claude-{}-{}-{}",
                std::process::id(),
                SESSION_COUNTER.fetch_add(1, Ordering::Relaxed),
                SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .map(|d| d.as_nanos())
                    .unwrap_or(0)
            )
        });
        let dir = create_private_dir(&std::env::temp_dir(), names)?;
        let mcp_dir = TempDir(dir.clone());
        let mcp_path = dir.join("mcp.json");
        write_private(&mcp_path, mcp_config(&config).to_string().as_bytes())?;
        let (internal_tx, internal_rx) = mpsc::unbounded_channel();
        let (withdraw_tx, withdraw_rx) = mpsc::unbounded_channel();
        let mut session_dirs = vec![config.cwd.clone()];
        session_dirs.extend(fs::canonicalize(&config.cwd));
        Ok(Self {
            gate: config.gate.clone(),
            config,
            options,
            norm: ClaudeNormalizer::new(),
            started: Instant::now(),
            seq: 0,
            inputs,
            descriptor,
            events_tx,
            commands_rx: Some(commands_rx),
            internal_tx,
            internal_rx,
            withdraw_tx,
            withdraw_rx,
            pending: VecDeque::new(),
            closing: 0,
            finishing: false,
            proc: None,
            out_rx: None,
            interrupt_deadline: None,
            queue: VecDeque::new(),
            shutting_down: false,
            gates: JoinSet::new(),
            gate_permits: Arc::new(Semaphore::new(MAX_IN_FLIGHT_GATE_CALLS)),
            gate_in_flight: Arc::new(AtomicUsize::new(0)),
            gate_settled: Arc::new(Notify::new()),
            session_dirs,
            cwds: HashMap::new(),
            hook_asked: HashMap::new(),
            live: HashMap::new(),
            inflight: HashMap::new(),
            approvals: HashMap::new(),
            redeeming: HashMap::new(),
            questions: HashMap::new(),
            pending_withdrawals: Vec::new(),
            mcp_dir: Some(mcp_dir),
            mcp_path,
        })
    }

    // ---- process ---------------------------------------------------------

    fn args(&self) -> Vec<String> {
        self.args_with(THINKING_DISPLAY_VERSIONS)
    }

    /// The launch arguments, given the versions that accept `--thinking-display`
    /// (a test names its own list).
    fn args_with(&self, accepted: &[&str]) -> Vec<String> {
        let mut a: Vec<String> = [
            "-p",
            "--input-format",
            "stream-json",
            "--output-format",
            "stream-json",
            "--verbose",
            "--include-partial-messages",
            "--permission-prompt-tool",
            "stdio",
            "--strict-mcp-config",
            "--mcp-config",
        ]
        .map(String::from)
        .to_vec();
        a.push(self.mcp_path.display().to_string());
        // Ask and ReadOnly both use Claude's normal mode with every decision
        // routed to the gate; Claude has no separate read-only mode.
        if self.config.permissions == PermissionPolicy::FullAccess {
            a.extend(["--permission-mode".into(), "bypassPermissions".into()]);
        }
        if let Some(s) = &self.options.setting_sources {
            a.extend(["--setting-sources".into(), s.clone()]);
        }
        if let Some(m) = &self.config.model {
            a.extend(["--model".into(), m.clone()]);
        }
        if let Some(e) = &self.config.effort {
            a.extend(["--effort".into(), e.clone()]);
        }
        if let Some(r) = &self.config.resume {
            a.extend(["--resume".into(), r.clone()]);
        }
        // Unless the caller chose a display itself.
        let chosen = self
            .options
            .extra_args
            .iter()
            .any(|x| x == "--thinking-display" || x.starts_with("--thinking-display="));
        if !chosen {
            a.extend(thinking_display_args(
                self.inputs.version.as_deref(),
                accepted,
            ));
        }
        a.extend(self.options.extra_args.iter().cloned());
        a
    }

    /// Starts the process (as the leader of its own group), reports it
    /// through `on_spawn`, and sends `initialize`.
    fn launch(&mut self) -> Result<ProcessIdentity, AdapterError> {
        let mut cmd = Command::new(program_of(&self.config));
        cmd.args(self.args())
            .current_dir(&self.config.cwd)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        // Only this session's MCP servers; no claude.ai connectors.
        cmd.env("ENABLE_CLAUDEAI_MCP_SERVERS", "false");
        cmd.envs(self.config.env.iter().map(|(k, v)| (k, v)));
        let mut child = supervise::spawn_group(cmd)?;
        let identity = child.identity.clone();
        if let Some(on_spawn) = &self.config.on_spawn {
            on_spawn(&identity);
        }
        let stdin = child
            .child
            .stdin
            .take()
            .ok_or_else(|| AdapterError::Handshake("no stdin pipe".into()))?;
        let stdout = child
            .child
            .stdout
            .take()
            .ok_or_else(|| AdapterError::Handshake("no stdout pipe".into()))?;
        let stderr = child
            .child
            .stderr
            .take()
            .ok_or_else(|| AdapterError::Handshake("no stderr pipe".into()))?;

        let (out_tx, out_rx) = mpsc::channel::<Out>(64);
        let readers = vec![
            tokio::spawn(pump(stdout, out_tx.clone(), false)),
            tokio::spawn(pump(stderr, out_tx, true)),
        ];
        let (stdin_tx, mut stdin_rx) = mpsc::unbounded_channel::<String>();
        // Writes never block the session loop: a provider that doesn't read
        // its stdin holds up this task only.
        let writer = tokio::spawn(async move {
            let mut stdin = stdin;
            while let Some(line) = stdin_rx.recv().await {
                if stdin.write_all(line.as_bytes()).await.is_err()
                    || stdin.write_all(b"\n").await.is_err()
                    || stdin.flush().await.is_err()
                {
                    break;
                }
            }
            // Dropping `stdin` closes the pipe: Claude Code exits on EOF.
        });
        self.proc = Some(Proc {
            child: Some(child),
            identity: identity.clone(),
            stdin_tx: Some(stdin_tx),
            writer,
            readers,
        });
        self.out_rx = Some(out_rx);

        self.feed(AdapterInput::Enforcement {
            descriptor: self.descriptor.clone(),
        });
        self.write_value(&json!({
            "type": "control_request",
            "request_id": INIT_REQUEST_ID,
            "request": {
                "subtype": "initialize",
                "hooks": {
                    "PreToolUse": [{
                        "matcher": null,
                        "hookCallbackIds": [HOOK_CALLBACK_ID],
                        "timeout": self.options.gate_deadline.as_secs() + 10,
                    }]
                }
            }
        }));
        Ok(identity)
    }

    async fn handshake(&mut self) -> Result<(), AdapterError> {
        let deadline = TokioInstant::now() + STARTUP_TIMEOUT;
        let mut tail: VecDeque<String> = VecDeque::new();
        loop {
            let next = {
                let Some(rx) = self.out_rx.as_mut() else {
                    return Err(AdapterError::Handshake("no process".into()));
                };
                tokio::time::timeout_at(deadline, rx.recv()).await
            };
            match next {
                Ok(Some(Out::Stdout(line))) => {
                    let is_init = is_init_response(&line);
                    self.feed(AdapterInput::Stdout { line });
                    if is_init {
                        return Ok(());
                    }
                }
                Ok(Some(Out::Stderr(line))) => {
                    if tail.len() >= 3 {
                        tail.pop_front();
                    }
                    tail.push_back(line.clone());
                    self.feed(AdapterInput::Stderr { line });
                }
                Ok(Some(Out::Oversize)) => {
                    self.stop_process(Duration::ZERO).await;
                    return Err(AdapterError::Handshake(format!(
                        "claude sent a record over {MAX_PROVIDER_RECORD_BYTES} bytes"
                    )));
                }
                Ok(None) => {
                    let code = self.stop_process(Duration::ZERO).await;
                    let tail: Vec<String> = tail.into_iter().collect();
                    return Err(AdapterError::Handshake(format!(
                        "claude exited before answering initialize (code {code:?}): {}",
                        tail.join(" | ")
                    )));
                }
                Err(_) => {
                    self.stop_process(Duration::ZERO).await;
                    return Err(AdapterError::Handshake(format!(
                        "claude did not answer initialize within {STARTUP_TIMEOUT:?}"
                    )));
                }
            }
        }
    }

    /// A failed `start` returns an error instead of events.
    fn discard(&mut self) {
        self.pending.clear();
        self.mcp_dir = None;
    }

    /// Closes stdin (the soft stop), keeps draining the provider's output so
    /// a full pipe can't hold it up, and, after `grace`, kills its whole
    /// process group and reaps it (`atrium_host::supervise::terminate`).
    /// Returns the exit code.
    async fn stop_process(&mut self, grace: Duration) -> Option<i32> {
        let mut p = self.proc.take()?;
        let mut child = p.child.take()?;
        p.stdin_tx = None;
        let mut rx = self.out_rx.take();
        let result = {
            let term = supervise::terminate(&mut child, grace);
            tokio::pin!(term);
            loop {
                tokio::select! {
                    r = &mut term => break r,
                    out = recv_out(&mut rx) => match out {
                        Some(out) => self.on_out(out, false),
                        None => rx = None,
                    },
                }
            }
        };
        let code = match result {
            Ok(t) => {
                if t.killed {
                    self.feed(AdapterInput::Deadline {
                        what: "shutdown_grace".into(),
                    });
                }
                t.exit_code
            }
            Err(e) => {
                self.feed(AdapterInput::Stderr {
                    line: format!("atrium: could not verify the provider's process group: {e}"),
                });
                None
            }
        };
        // Whatever was written last.
        if let Some(mut rx) = rx {
            let end = TokioInstant::now() + Duration::from_millis(200);
            while let Ok(Some(out)) = tokio::time::timeout_at(end, rx.recv()).await {
                self.on_out(out, false);
            }
        }
        p.writer.abort();
        for r in std::mem::take(&mut p.readers) {
            r.abort();
        }
        code
    }

    // ---- inputs and events -------------------------------------------------

    fn feed(&mut self, input: AdapterInput) {
        // One observation time, for the recording and the normalizer alike.
        let ms = self.started.elapsed().as_millis() as u64;
        if let Some(tap) = &self.options.tap {
            let _ = tap.send(FixtureLine {
                ms,
                input: input.clone(),
            });
        }
        let events = self.norm.on_input_at(&input, Some(ms));
        for event in events {
            self.push_event(event);
        }
    }

    fn push_event(&mut self, event: AgentEvent) {
        if self.finishing {
            // The tail is bounded; `SessionEnded` is always kept.
            if self.closing >= TERMINAL_TAIL_EVENTS
                && !matches!(event, AgentEvent::SessionEnded { .. })
            {
                return;
            }
            self.closing += 1;
        }
        let at_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0);
        self.pending.push_back(AgentEventEnvelope {
            incarnation: 0,
            seq: self.seq,
            at_ms,
            event,
        });
        self.seq += 1;
    }

    fn write_value(&mut self, v: &Value) {
        let line = v.to_string();
        self.feed(AdapterInput::Stdin { line: line.clone() });
        if let Some(tx) = self.proc.as_ref().and_then(|p| p.stdin_tx.as_ref())
            && tx.send(line).is_err()
        {
            self.feed(AdapterInput::WriteFailed {
                error: "the provider's stdin is closed".into(),
            });
        }
    }

    fn respond(&mut self, request_id: &str, response: Value) {
        self.write_value(&json!({
            "type": "control_response",
            "response": {
                "subtype": "success",
                "request_id": request_id,
                "response": response,
            }
        }));
    }

    fn respond_hook(&mut self, request_id: &str, decision: &str, reason: Option<&str>) {
        let mut out = json!({
            "hookEventName": "PreToolUse",
            "permissionDecision": decision,
        });
        if let Some(r) = reason {
            out["permissionDecisionReason"] = json!(r);
        }
        self.respond(request_id, json!({ "hookSpecificOutput": out }));
    }

    fn deny_can_use(&mut self, request_id: &str, message: &str) {
        self.live.remove(&Req::CanUse(request_id.to_owned()));
        self.respond(request_id, json!({"behavior": "deny", "message": message}));
    }

    // ---- main loop -------------------------------------------------------------

    async fn run(mut self) {
        let mut consumer_gone = false;
        let mut alive = tokio::time::interval(ALIVE_POLL);
        alive.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            self.drain_withdrawals().await;
            if self.shutting_down {
                break;
            }
            if self.norm.pre_session_failed() || self.norm.wants_end() {
                // Nothing useful will come out of this process.
                self.finish(false, SHUTDOWN_GRACE).await;
                break;
            }
            let flush = !self.pending.is_empty() && !consumer_gone;
            let can_read = self.pending.len() < PENDING_LIMIT && self.out_rx.is_some();
            let deadline = self.interrupt_deadline;
            let ev = {
                let Some(commands_rx) = self.commands_rx.as_mut() else {
                    break;
                };
                tokio::select! {
                    biased;
                    cmd = commands_rx.recv() => Ev::Command(cmd),
                    Some(msg) = self.internal_rx.recv() => Ev::Internal(Box::new(msg)),
                    Some((ticket, permit)) = self.withdraw_rx.recv() => Ev::Withdraw(ticket, permit),
                    _ = sleep_until(deadline.unwrap_or_else(TokioInstant::now)), if deadline.is_some() => Ev::InterruptDeadline,
                    permit = self.events_tx.reserve(), if flush => match permit {
                        Ok(p) => {
                            if let Some(ev) = self.pending.pop_front() {
                                p.send(ev);
                            }
                            Ev::Flushed
                        }
                        Err(_) => Ev::ConsumerGone,
                    },
                    out = recv_out(&mut self.out_rx), if can_read => Ev::Output(out),
                    _ = alive.tick(), if self.proc.is_some() => Ev::AlivePoll,
                }
            };
            match ev {
                Ev::Command(Some(c)) => self.on_command(c).await,
                Ev::Command(None) => {
                    self.finish(true, SHUTDOWN_GRACE).await;
                    break;
                }
                Ev::Internal(msg) => self.on_internal(*msg),
                Ev::Withdraw(ticket, permit) => self.queue_withdraw(ticket, permit),
                Ev::InterruptDeadline => {
                    // The child ignored the interrupt: the session ends and
                    // the daemon resumes it in a new incarnation.
                    self.interrupt_deadline = None;
                    self.feed(AdapterInput::Deadline {
                        what: DEADLINE_INTERRUPT.into(),
                    });
                    self.finish(false, Duration::ZERO).await;
                    break;
                }
                Ev::Flushed => {}
                Ev::ConsumerGone => {
                    consumer_gone = true;
                    self.pending.clear();
                }
                Ev::Output(Some(out)) => self.on_out(out, true),
                // Both pipes closed.
                Ev::Output(None) => {
                    self.finish(false, Duration::ZERO).await;
                    break;
                }
                Ev::AlivePoll => {
                    let gone = self
                        .proc
                        .as_ref()
                        .is_some_and(|p| matches!(supervise::identify(p.identity.pid), Ok(None)));
                    if gone {
                        self.finish(false, Duration::ZERO).await;
                        break;
                    }
                }
            }
            if consumer_gone {
                self.pending.clear();
            }
        }
        self.give_up_all();
        while self.gates.join_next().await.is_some() {}
        // Close `internal_rx` and `withdraw_rx` before the final drain so late
        // `OrphanGuard` drops after the shutdown wait take the direct withdrawal
        // fallback instead of queuing into a channel that will never be read again.
        self.internal_rx.close();
        self.withdraw_rx.close();
        self.drain_internal_withdrawals();
        self.drain_withdrawals().await;
        self.commands_rx = None;
        // Closing events reach a receiver that was not reading as soon as it
        // drains; the task ends when everything is delivered or the receiver
        // is dropped.
        if !consumer_gone {
            while let Some(ev) = self.pending.pop_front() {
                if self.events_tx.send(ev).await.is_err() {
                    break;
                }
            }
        }
    }

    /// Ends the session: stop the provider (grace, then kill the group, reap),
    /// feed the closing inputs, and let `run` flush the events. `requested`
    /// is false for endings the adapter or the provider itself caused.
    async fn finish(&mut self, requested: bool, grace: Duration) {
        self.shutting_down = true;
        self.gates.abort_all();
        if requested {
            self.feed(AdapterInput::Command {
                command: SessionCommand::Shutdown,
            });
        }
        self.interrupt_deadline = None;
        // While the provider can still read an answer: stopping it closes its
        // stdin.
        self.give_up_all();
        let code = self.stop_process(grace).await;
        self.out_rx = None;
        // Only the closing tail counts against its bound: what the provider
        // wrote while winding down must not use it up.
        self.finishing = true;
        while self.gates.join_next().await.is_some() {}
        self.wait_for_in_flight_gates().await;
        self.internal_rx.close();
        self.withdraw_rx.close();
        self.drain_internal_withdrawals();
        self.drain_withdrawals().await;
        self.feed(AdapterInput::Exit { code });
        // The generated MCP config (it can hold credentials) goes with the
        // process, not with the delivery of the last events.
        self.mcp_dir = None;
    }

    fn queue_withdraw(&mut self, ticket: ApprovalTicket, permit: Option<OwnedSemaphorePermit>) {
        self.pending_withdrawals.push((ticket, permit));
    }

    async fn wait_for_in_flight_gates(&self) {
        // Bound the shutdown wait so a hung/unanswered gate (e.g. an abandoned
        // check on a finished turn) never blocks SessionEnded past shutdown
        // deadlines; slower gates still withdraw via OrphanGuard::drop.
        let cap = self.options.gate_deadline.min(Duration::from_millis(500));
        let deadline = TokioInstant::now() + cap;
        while self.gate_in_flight.load(Ordering::Acquire) > 0 {
            let notified = self.gate_settled.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            if self.gate_in_flight.load(Ordering::Acquire) == 0 {
                break;
            }
            if timeout_at(deadline, notified).await.is_err() {
                break;
            }
        }
    }

    async fn drain_withdrawals(&mut self) {
        while let Ok((ticket, permit)) = self.withdraw_rx.try_recv() {
            self.pending_withdrawals.push((ticket, permit));
        }
        let tickets = std::mem::take(&mut self.pending_withdrawals);
        if tickets.is_empty() {
            return;
        }
        let mut handles = Vec::with_capacity(tickets.len());
        for (ticket, permit) in tickets {
            let gate = self.gate.clone();
            handles.push(tokio::spawn(async move {
                let _permit = permit;
                gate.withdraw(&ticket).await;
            }));
        }
        let deadline = TokioInstant::now()
            + self
                .options
                .withdraw_timeout
                .unwrap_or(self.options.gate_deadline);
        for handle in handles {
            if timeout_at(deadline, handle).await.is_err() {
                // Keep unfinished withdrawals running in the background with
                // their permits so compensation settles and capacity stays
                // reserved until `gate.withdraw` completes.
                break;
            }
        }
    }

    fn drain_internal_withdrawals(&mut self) {
        while let Ok(msg) = self.internal_rx.try_recv() {
            match msg {
                Internal::Gate {
                    decision: GateDecision::Ask { ticket },
                    permit,
                    ..
                } => self.queue_withdraw(ticket, permit),
                Internal::Question {
                    ticket: Some(ticket),
                    permit,
                    ..
                } => self.queue_withdraw(ticket, permit),
                Internal::Redeem { .. } => {
                    // `give_up_all()` already drained `self.redeeming` with its permit.
                }
                _ => {}
            }
        }
    }

    fn withdraw_hook_for_call(&mut self, call_id: &str) {
        self.withdraw_hooks(|asked| asked.call_id.as_deref() == Some(call_id));
    }

    /// Withdraws the hook tickets that `over` picks.
    fn withdraw_hooks(&mut self, over: impl Fn(&HookAsked) -> bool) {
        let mut withdrawn = Vec::new();
        self.hook_asked.retain(|_, queue| {
            let (gone, kept) = std::mem::take(queue).into_iter().partition(|a| over(a));
            *queue = kept;
            withdrawn.extend::<VecDeque<HookAsked>>(gone);
            !queue.is_empty()
        });
        for asked in withdrawn {
            self.queue_withdraw(asked.ticket, asked.permit);
        }
    }

    /// Gives up the requests that `over` picks: nobody decides them any more,
    /// their tickets are withdrawn, and the provider, if it still runs, is
    /// told `deny`. The others stay as they are.
    fn give_up(&mut self, over: impl Fn(&Origin) -> bool, why: &str) {
        self.withdraw_hooks(|asked| over(&asked.origin));
        self.cwds.retain(|_, (origin, _)| !over(origin));
        let mut gone: Vec<Req> = self
            .live
            .iter()
            .filter(|(_, origin)| over(origin))
            .map(|(req, _)| req.clone())
            .collect();
        gone.sort();
        for req in gone {
            self.give_up_one(&req, why);
        }
    }

    fn give_up_all(&mut self) {
        self.give_up(|_| true, "the session is ending");
    }

    fn give_up_one(&mut self, req: &Req, why: &str) {
        if self.live.remove(req).is_none() {
            return;
        }
        if let Some(task) = self.inflight.remove(req) {
            task.abort();
        }
        if let Req::CanUse(native) = req {
            self.withdraw_native(native);
        }
        if self.proc.is_none() {
            return;
        }
        let message = deny_text(why);
        match req {
            Req::Hook(id) => self.respond_hook(id, "deny", Some(&message)),
            Req::CanUse(id) => self.deny_can_use(id, &message),
        }
    }

    // ---- provider output ---------------------------------------------------------

    /// `active` is false while the provider is winding down: its requests
    /// are recorded but not answered.
    fn on_out(&mut self, out: Out, active: bool) {
        match out {
            Out::Stdout(line) => {
                if active || self.pending.len() < PENDING_LIMIT {
                    self.on_stdout(line, active);
                }
            }
            Out::Stderr(line) => self.feed(AdapterInput::Stderr { line }),
            Out::Oversize => {
                self.feed(AdapterInput::Deadline {
                    what: DEADLINE_RECORD_TOO_LARGE.into(),
                });
            }
        }
    }

    fn on_stdout(&mut self, line: String, active: bool) {
        let parsed: Option<Value> = serde_json::from_str(&line).ok();
        let big = line.len() > MAX_PARTIAL_ARGS_BYTES;
        // Before the normalizer sees the record, which may open a turn: both
        // must bind the request to the same one.
        let origin = parsed.as_ref().and_then(|v| self.origin(v));
        self.feed(AdapterInput::Stdout { line });
        let ended = self.norm.take_ended_agents();
        let Some(v) = parsed.filter(|_| active) else {
            return;
        };
        for agent in ended {
            self.give_up(
                |o| o.agent.as_ref() == Some(&agent),
                "the subagent that asked has ended",
            );
        }
        match v.get("type").and_then(Value::as_str) {
            Some("control_request") => self.on_control_request(&v, big, origin),
            Some("control_cancel_request") => {
                if let Some(rid) = v.get("request_id").and_then(Value::as_str) {
                    self.forget_native(rid);
                }
            }
            Some("user") => self.on_user(&v),
            Some("result") => {
                // The turn is over: nothing it was waiting for can run. The
                // background subagents go on.
                self.interrupt_deadline = None;
                self.give_up(|o| !o.outlives_turn(), "the turn it was asked in has ended");
                self.dispatch_next();
            }
            _ => {}
        }
    }

    fn on_user(&mut self, v: &Value) {
        let Some(items) = v.pointer("/message/content").and_then(Value::as_array) else {
            return;
        };
        for item in items {
            if item.get("type").and_then(Value::as_str) == Some("tool_result")
                && let Some(id) = item.get("tool_use_id").and_then(Value::as_str)
            {
                self.withdraw_hook_for_call(id);
                self.cwds.remove(id);
            }
        }
    }

    /// The provider withdrew a request.
    fn forget_native(&mut self, native: &str) {
        // The cancellation names no kind: both are withdrawn.
        for req in [Req::Hook(native.to_owned()), Req::CanUse(native.to_owned())] {
            self.give_up_one(&req, "Claude Code withdrew the request");
        }
    }

    /// Withdraws the tickets of a `can_use_tool` request.
    fn withdraw_native(&mut self, native: &str) {
        let mut withdrawn = Vec::new();
        self.approvals.retain(|_, a| {
            if a.native == native {
                withdrawn.push((a.ticket.clone(), a.permit.take()));
                false
            } else {
                true
            }
        });
        if let Some((ticket, permit)) = self.redeeming.remove(native) {
            withdrawn.push((ticket, permit));
        }
        self.questions.retain(|request_id, (n, _, permit)| {
            if n == native {
                withdrawn.push((
                    ApprovalTicket::new(request_id.clone(), false),
                    permit.take(),
                ));
                false
            } else {
                true
            }
        });
        for (ticket, permit) in withdrawn {
            self.queue_withdraw(ticket, permit);
        }
    }

    /// Who sends a hook call or `can_use_tool`, or `None` for a request that is
    /// refused without asking anyone ([`ClaudeNormalizer::refuses`]).
    fn origin(&self, record: &Value) -> Option<Origin> {
        let request = record.get("request")?;
        // A hook call's `input` is the hook's; that of `can_use_tool` is the
        // tool's, written by the model, and says nothing about who asks.
        let from = match request.get("subtype").and_then(Value::as_str)? {
            "hook_callback" => request.get("input")?,
            _ => request,
        };
        let get = |key: &str| from.get(key).and_then(Value::as_str);
        let agent = get("agent_id");
        (!self.norm.refuses(agent, get("tool_use_id"))).then(|| Origin {
            agent: agent.map(str::to_owned),
            turn: self.norm.request_turn(agent),
        })
    }

    /// The turn a gate is asked with for a request from `origin`.
    fn turn_of(&self, origin: &Origin) -> u32 {
        if origin.outlives_turn() {
            NO_TURN
        } else {
            self.norm.turn_number()
        }
    }

    fn on_control_request(&mut self, v: &Value, big: bool, origin: Option<Origin>) {
        let Some(request_id) = v
            .get("request_id")
            .and_then(Value::as_str)
            .map(str::to_owned)
        else {
            return;
        };
        let req = v.get("request").cloned().unwrap_or(Value::Null);
        match req.get("subtype").and_then(Value::as_str) {
            Some("hook_callback") => self.on_hook(request_id, &req, big, origin),
            Some("can_use_tool") => self.on_can_use(request_id, &req, big, origin),
            _ => {
                // Unknown request: tell Claude Code we don't handle it.
                self.write_value(&json!({
                    "type": "control_response",
                    "response": {
                        "subtype": "error",
                        "request_id": request_id,
                        "error": "unsupported control request",
                    }
                }));
            }
        }
    }

    fn on_hook(&mut self, request_id: String, req: &Value, big: bool, origin: Option<Origin>) {
        let input = req.get("input").cloned().unwrap_or(Value::Null);
        let name = input.get("tool_name").and_then(Value::as_str);
        let callback = req.get("callback_id").and_then(Value::as_str);
        let (Some(name), true) = (name, callback == Some(HOOK_CALLBACK_ID)) else {
            self.respond_hook(
                &request_id,
                "deny",
                Some("Denied by Atrium: malformed hook call"),
            );
            return;
        };
        let tool_input = input.get("tool_input").cloned().unwrap_or(Value::Null);
        if big && tool_input.to_string().len() > MAX_PARTIAL_ARGS_BYTES {
            // Never shown to the gate (contract §6: oversize arguments).
            self.respond_hook(
                &request_id,
                "deny",
                Some("Denied by Atrium: the tool arguments are too large"),
            );
            return;
        }
        let Some(origin) = origin else {
            self.respond_hook(&request_id, "deny", Some(&deny_text(REFUSED)));
            return;
        };
        if name == ASK_USER_QUESTION {
            // The question is the interaction: its ticket comes with the
            // `can_use_tool` request that follows, and the user answers it.
            self.respond_hook(&request_id, "allow", None);
            return;
        }
        let call_id = input.get("tool_use_id").and_then(Value::as_str);
        let cwd = command_cwd(&self.session_dirs, input.get("cwd").and_then(Value::as_str));
        if let Some(id) = call_id {
            self.cwds
                .insert(id.to_owned(), (origin.clone(), cwd.clone()));
        }
        let check = tool_check_in(call_id, name, &tool_input, self.turn_of(&origin), cwd);
        self.live.insert(Req::Hook(request_id.clone()), origin);
        self.spawn_gate(Reply::Hook { request_id }, check);
    }

    /// The folder the hook named for this call, as [`command_cwd`] gives it.
    /// A call no hook told us about runs in an unknown one.
    fn cwd_of(&self, call_id: Option<&str>) -> Option<String> {
        match call_id.and_then(|id| self.cwds.get(id)) {
            Some((_, cwd)) => cwd.clone(),
            None => Some(UNKNOWN_CWD.to_owned()),
        }
    }

    fn on_can_use(&mut self, request_id: String, req: &Value, big: bool, origin: Option<Origin>) {
        let name = req.get("tool_name").and_then(Value::as_str).unwrap_or("");
        let input = req.get("input").cloned().unwrap_or(Value::Null);
        let tool_use_id = req
            .get("tool_use_id")
            .and_then(Value::as_str)
            .map(str::to_owned);
        if big && input.to_string().len() > MAX_PARTIAL_ARGS_BYTES {
            if let Some(id) = &tool_use_id {
                self.withdraw_hook_for_call(id);
            }
            // Never shown to the gate (contract §6: oversize arguments).
            self.respond(
                &request_id,
                json!({"behavior": "deny", "message": "Denied by Atrium: the tool arguments are too large"}),
            );
            return;
        }
        let Some(origin) = origin else {
            if let Some(id) = &tool_use_id {
                self.withdraw_hook_for_call(id);
            }
            self.deny_can_use(&request_id, &deny_text(REFUSED));
            return;
        };
        self.live
            .insert(Req::CanUse(request_id.clone()), origin.clone());
        if name == ASK_USER_QUESTION {
            let turn = (!origin.outlives_turn()).then(|| self.norm.turn_number());
            self.spawn_question(request_id, input, turn);
            return;
        }
        let cwd = self.cwd_of(tool_use_id.as_deref());
        let key = gate_key(tool_use_id.as_deref(), name, &input);
        if let Some((ticket, permit)) = self.take_hook_ticket(&key, origin.turn) {
            self.approvals.insert(
                ticket.request_id.clone(),
                PendingApproval {
                    native: request_id,
                    ticket,
                    permit,
                    tool_use_id,
                    name: name.to_owned(),
                    input,
                    cwd,
                },
            );
            return;
        }
        // Any earlier hook Ask for this tool_use_id (e.g. input changed before
        // can_use_tool) will not be matched now.
        if let Some(id) = &tool_use_id {
            self.withdraw_hook_for_call(id);
        }
        // Nobody asked the gate about this one: it does now.
        let check = tool_check_in(
            tool_use_id.as_deref(),
            name,
            &input,
            self.turn_of(&origin),
            cwd,
        );
        self.spawn_gate(Reply::CanUse { request_id, input }, check);
    }

    fn spawn_gate(&mut self, reply: Reply, check: ToolCheck) {
        let Some(in_flight) =
            InFlightCheck::try_enter(&self.gate_permits, &self.gate_in_flight, &self.gate_settled)
        else {
            let decision = GateDecision::Deny {
                reason: "too many pending gate checks".into(),
            };
            self.feed(AdapterInput::Gate {
                check: check.clone(),
                decision: decision.clone(),
            });
            self.on_gate_decision(reply, check, decision, None);
            return;
        };
        let gate = self.gate.clone();
        let tx = self.internal_tx.clone();
        let withdraw_tx = self.withdraw_tx.clone();
        let deadline = self.options.gate_deadline;
        let native = reply.key();
        let task = self.gates.spawn(async move {
            let for_gate = check.clone();
            let gate_orphan = gate.clone();
            let (res_tx, res_rx) = oneshot::channel();
            // Run `gate.check` to completion without aborting on cancellation or
            // timeout so an already-queued DB insert cannot leak an approval row.
            tokio::spawn(async move {
                let mut guard = OrphanGuard::arm(None, withdraw_tx, gate_orphan, Some(in_flight));
                let d = gate.check(&for_gate).await;
                if let GateDecision::Ask { ticket } = &d {
                    guard.set_ticket(Some(ticket.clone()));
                }
                let _ = res_tx.send((d, guard));
            });
            let (decision, failed) = match timeout(deadline, res_rx).await {
                Ok(Ok((d, mut guard))) => {
                    let permit = if matches!(d, GateDecision::Ask { .. }) {
                        guard.take_permit()
                    } else {
                        None
                    };
                    match tx.send(Internal::Gate {
                        reply,
                        check,
                        decision: d,
                        failed: false,
                        permit,
                    }) {
                        Ok(()) => guard.disarm(),
                        Err(mpsc::error::SendError(Internal::Gate { permit, .. })) => {
                            guard.restore_permit(permit);
                        }
                        Err(_) => {}
                    }
                    return;
                }
                Ok(Err(_)) => (
                    GateDecision::Deny {
                        reason: GuardFail::Panicked.reason().into(),
                    },
                    true,
                ),
                Err(_) => (
                    GateDecision::Deny {
                        reason: GuardFail::TimedOut.reason().into(),
                    },
                    true,
                ),
            };
            let _ = tx.send(Internal::Gate {
                reply,
                check,
                decision,
                failed,
                permit: None,
            });
        });
        self.inflight.insert(native, task);
    }

    /// The oldest ticket the hook got for this call and input, bound to the
    /// same turn: the gate would refuse to redeem another one. (The normalizer
    /// picks the ticket it shows by the same rule.)
    fn take_hook_ticket(
        &mut self,
        key: &str,
        turn: u32,
    ) -> Option<(ApprovalTicket, Option<OwnedSemaphorePermit>)> {
        let queue = self.hook_asked.get_mut(key)?;
        let at = queue.iter().position(|asked| asked.origin.turn == turn)?;
        let asked = queue.remove(at)?;
        if queue.is_empty() {
            self.hook_asked.remove(key);
        }
        Some((asked.ticket, asked.permit))
    }

    fn spawn_question(&mut self, native: String, input: Value, turn: Option<u32>) {
        let Some(in_flight) =
            InFlightCheck::try_enter(&self.gate_permits, &self.gate_in_flight, &self.gate_settled)
        else {
            self.feed(AdapterInput::QuestionTicket {
                id: native.clone(),
                ticket: None,
            });
            self.deny_can_use(
                &native,
                "Atrium declined the question: too many pending gate checks",
            );
            return;
        };
        let gate = self.gate.clone();
        let tx = self.internal_tx.clone();
        let withdraw_tx = self.withdraw_tx.clone();
        let deadline = self.options.gate_deadline;
        let key = Req::CanUse(native.clone());
        let task = self.gates.spawn(async move {
            let gate_orphan = gate.clone();
            let (res_tx, res_rx) = oneshot::channel();
            tokio::spawn(async move {
                let mut guard = OrphanGuard::arm(None, withdraw_tx, gate_orphan, Some(in_flight));
                let t = gate.question_ticket(turn).await;
                guard.set_ticket(t.clone());
                let _ = res_tx.send((t, guard));
            });
            let (ticket, failed) = match timeout(deadline, res_rx).await {
                Ok(Ok((t, mut guard))) => {
                    let permit = if t.is_some() {
                        guard.take_permit()
                    } else {
                        None
                    };
                    match tx.send(Internal::Question {
                        native,
                        ticket: t,
                        input,
                        failed: false,
                        permit,
                    }) {
                        Ok(()) => guard.disarm(),
                        Err(mpsc::error::SendError(Internal::Question { permit, .. })) => {
                            guard.restore_permit(permit);
                        }
                        Err(_) => {}
                    }
                    return;
                }
                Err(_) | Ok(Err(_)) => (None, true),
            };
            let _ = tx.send(Internal::Question {
                native,
                ticket,
                input,
                failed,
                permit: None,
            });
        });
        self.inflight.insert(key, task);
    }

    fn spawn_redeem(&mut self, a: PendingApproval) {
        let gate = self.gate.clone();
        let tx = self.internal_tx.clone();
        let deadline = self.options.gate_deadline;
        // Built from the provider's own approval request, now.
        let key = Req::CanUse(a.native.clone());
        let turn = match self.live.get(&key) {
            Some(origin) => self.turn_of(origin),
            None => self.norm.turn_number(),
        };
        let check = tool_check_in(
            a.tool_use_id.as_deref(),
            &a.name,
            &a.input,
            turn,
            a.cwd.clone(),
        );
        let task = self.gates.spawn(async move {
            let (for_gate, ticket) = (check.clone(), a.ticket.clone());
            let inner = tokio::spawn(async move { gate.redeem(&ticket, &for_gate).await });
            let (decision, failed) = match guarded(deadline, inner).await {
                Ok(d) => (d, false),
                Err(why) => (
                    GateDecision::Deny {
                        reason: why.reason().into(),
                    },
                    true,
                ),
            };
            let _ = tx.send(Internal::Redeem {
                native: a.native,
                ticket: a.ticket,
                check,
                input: a.input,
                decision,
                failed,
            });
        });
        self.inflight.insert(key, task);
    }

    fn on_internal(&mut self, msg: Internal) {
        while self.gates.try_join_next().is_some() {}
        match &msg {
            Internal::Gate { reply, .. } => self.inflight.remove(&reply.key()),
            Internal::Redeem { native, .. } | Internal::Question { native, .. } => {
                self.inflight.remove(&Req::CanUse(native.clone()))
            }
        };
        let failed = match &msg {
            Internal::Gate { failed, .. }
            | Internal::Redeem { failed, .. }
            | Internal::Question { failed, .. } => *failed,
        };
        match msg {
            Internal::Gate {
                reply,
                check,
                decision,
                permit,
                ..
            } => {
                // The request may have been withdrawn, or its turn ended,
                // while the gate decided: then nobody is waiting for the
                // answer, and a ticket it opened must not outlive it.
                if self.live.contains_key(&reply.key()) {
                    self.feed(AdapterInput::Gate {
                        check: check.clone(),
                        decision: decision.clone(),
                    });
                    self.on_gate_decision(reply, check, decision, permit);
                } else if let GateDecision::Ask { ticket } = decision {
                    self.queue_withdraw(ticket, permit);
                }
            }
            Internal::Redeem {
                native,
                ticket,
                check,
                input,
                decision,
                ..
            } => {
                let redeeming = self.redeeming.remove(&native);
                // The request may have been withdrawn, or its turn ended, while
                // the gate decided: then nothing is recorded or shown for it
                // (a refused redeem would otherwise deny a call nobody asks
                // about any more) and nothing is answered.
                let req = Req::CanUse(native.clone());
                if self.live.contains_key(&req) {
                    self.feed(AdapterInput::Redeem {
                        ticket: ticket.clone(),
                        check,
                        decision: decision.clone(),
                    });
                    let permit = redeeming.and_then(|(_, p)| p);
                    if self.live.remove(&req).is_some() && self.proc.is_some() {
                        let response = match &decision {
                            GateDecision::Allow => {
                                json!({"behavior": "allow", "updatedInput": input})
                            }
                            GateDecision::Deny { reason } => {
                                json!({"behavior": "deny", "message": deny_text(reason)})
                            }
                            GateDecision::Ask { .. } => {
                                json!({"behavior": "deny", "message": deny_text("approval needs another decision")})
                            }
                        };
                        self.respond(&native, response);
                        if !matches!(decision, GateDecision::Allow) {
                            self.queue_withdraw(ticket, permit);
                        }
                    } else {
                        self.queue_withdraw(ticket, permit);
                    }
                } else if let Some((redeem_ticket, permit)) = redeeming {
                    self.queue_withdraw(redeem_ticket, permit);
                }
            }
            Internal::Question {
                native,
                ticket,
                input,
                permit,
                ..
            } => {
                // As for a redeem: a question that is no longer asked is not shown.
                if self.live.contains_key(&Req::CanUse(native.clone())) {
                    self.feed(AdapterInput::QuestionTicket {
                        id: native.clone(),
                        ticket: ticket.clone(),
                    });
                    if self.proc.is_some() {
                        match ticket {
                            Some(t) => {
                                self.questions.insert(t.request_id, (native, input, permit));
                            }
                            None => self.deny_can_use(&native, "Atrium declined the question"),
                        }
                    } else if let Some(t) = ticket {
                        self.queue_withdraw(t, permit);
                    }
                } else if let Some(t) = ticket {
                    self.queue_withdraw(t, permit);
                }
            }
        }
        if failed {
            self.gate_failed();
        }
    }

    fn on_gate_decision(
        &mut self,
        reply: Reply,
        check: ToolCheck,
        decision: GateDecision,
        permit: Option<OwnedSemaphorePermit>,
    ) {
        // A gate answer for a process that is gone has nobody to hear it.
        if self.proc.is_none() {
            if let GateDecision::Ask { ticket } = decision {
                self.queue_withdraw(ticket, permit);
            }
            return;
        }
        match reply {
            Reply::Hook { request_id } => {
                // Answered now: the hook call is over.
                let origin = self
                    .live
                    .remove(&Req::Hook(request_id.clone()))
                    .unwrap_or_default();
                match decision {
                    GateDecision::Allow => self.respond_hook(&request_id, "allow", None),
                    GateDecision::Deny { reason } => {
                        self.respond_hook(&request_id, "deny", Some(&deny_text(&reason)));
                    }
                    GateDecision::Ask { ticket } => {
                        let key = gate_key(check.call_id.as_deref(), &check.name, &check.input);
                        self.hook_asked
                            .entry(key)
                            .or_default()
                            .push_back(HookAsked {
                                call_id: check.call_id,
                                ticket,
                                permit,
                                origin,
                            });
                        self.respond_hook(&request_id, "ask", None);
                    }
                }
            }
            Reply::CanUse { request_id, input } => match decision {
                GateDecision::Allow => {
                    self.live.remove(&Req::CanUse(request_id.clone()));
                    self.respond(
                        &request_id,
                        json!({"behavior": "allow", "updatedInput": input}),
                    );
                }
                GateDecision::Deny { reason } => {
                    self.deny_can_use(&request_id, &deny_text(&reason));
                }
                GateDecision::Ask { ticket } => {
                    let cwd = self.cwd_of(check.call_id.as_deref());
                    self.approvals.insert(
                        ticket.request_id.clone(),
                        PendingApproval {
                            native: request_id,
                            ticket,
                            permit,
                            tool_use_id: check.call_id,
                            name: check.name,
                            input,
                            cwd,
                        },
                    );
                }
            },
        }
    }

    /// The gate failed to answer: calls were denied, and the descriptor says so.
    fn gate_failed(&mut self) {
        self.feed(AdapterInput::Deadline {
            what: "hook".into(),
        });
        if !self.inputs.gate_unreachable {
            self.inputs.gate_unreachable = true;
            self.refresh_enforcement();
        }
    }

    /// Rebuilds the descriptor (a settings file or plugin may have changed)
    /// and records it when it differs.
    fn refresh_enforcement(&mut self) {
        let descriptor = self.inputs.descriptor();
        if descriptor != self.descriptor {
            self.descriptor = descriptor.clone();
            self.feed(AdapterInput::Enforcement { descriptor });
        }
    }

    // ---- client commands -----------------------------------------------------------------

    async fn on_command(&mut self, command: SessionCommand) {
        match command {
            SessionCommand::Shutdown => {
                self.finish(true, SHUTDOWN_GRACE).await;
            }
            SessionCommand::Interrupt => {
                self.feed(AdapterInput::Command {
                    command: SessionCommand::Interrupt,
                });
                if self.proc.is_some() && self.norm.turn_in_flight() {
                    self.write_value(&json!({
                        "type": "control_request",
                        "request_id": format!("atrium-interrupt-{}", self.seq),
                        "request": {"subtype": "interrupt"},
                    }));
                    self.interrupt_deadline = Some(TokioInstant::now() + SHUTDOWN_GRACE);
                }
            }
            SessionCommand::SendUserMessage { text } => {
                // The normalizer owns the limit, so a replay refuses the same
                // messages; this only keeps the texts.
                let busy = self.norm.turn_in_flight() || !self.queue.is_empty();
                self.feed(AdapterInput::Command {
                    command: SessionCommand::SendUserMessage { text: text.clone() },
                });
                if self.norm.take_rejected() {
                    return;
                }
                self.queue.push_back(text);
                if !busy {
                    self.dispatch_next();
                }
            }
            SessionCommand::ResolveApproval {
                request_id,
                decision,
            } => {
                let approval = self.approvals.remove(&request_id);
                self.feed(AdapterInput::Command {
                    command: SessionCommand::ResolveApproval {
                        request_id: request_id.clone(),
                        decision: decision.clone(),
                    },
                });
                // Unknown, expired or withdrawn: nothing happens.
                let Some(mut a) = approval else {
                    return;
                };
                match decision {
                    ApprovalDecision::Allow => {
                        self.redeeming
                            .insert(a.native.clone(), (a.ticket.clone(), a.permit.take()));
                        self.spawn_redeem(a);
                    }
                    ApprovalDecision::Deny { message } => {
                        let text = message.unwrap_or_else(|| "Denied by the user".into());
                        self.deny_can_use(&a.native, &text);
                    }
                }
            }
            SessionCommand::AnswerQuestion {
                request_id,
                answers,
            } => {
                let question = self.questions.remove(&request_id);
                self.feed(AdapterInput::Command {
                    command: SessionCommand::AnswerQuestion {
                        request_id: request_id.clone(),
                        answers: answers.clone(),
                    },
                });
                if let Some((native, input, _permit)) = question {
                    self.live.remove(&Req::CanUse(native.clone()));
                    let updated = answered_input(&input, &answers);
                    self.respond(
                        &native,
                        json!({"behavior": "allow", "updatedInput": updated}),
                    );
                }
            }
            SessionCommand::DeclineQuestion { request_id } => {
                let question = self.questions.remove(&request_id);
                self.feed(AdapterInput::Command {
                    command: SessionCommand::DeclineQuestion {
                        request_id: request_id.clone(),
                    },
                });
                if let Some((native, _input, permit)) = question {
                    self.queue_withdraw(ApprovalTicket::new(request_id, false), permit);
                    self.deny_can_use(&native, "The user declined to answer.");
                }
            }
        }
    }

    /// Writes the next queued message unless a turn is running.
    fn dispatch_next(&mut self) {
        if self.norm.turn_in_flight() || self.queue.is_empty() || self.proc.is_none() {
            return;
        }
        if let Some(text) = self.queue.pop_front() {
            // A settings file or plugin may have changed since the last turn.
            self.refresh_enforcement();
            self.write_value(&json!({
                "type": "user",
                "message": {"role": "user", "content": text},
            }));
        }
    }
}

enum GuardFail {
    Panicked,
    TimedOut,
}

impl GuardFail {
    fn reason(&self) -> &'static str {
        match self {
            GuardFail::Panicked => "policy gate failed",
            GuardFail::TimedOut => "policy gate timed out",
        }
    }
}

/// Waits for a gate call that runs in its own task, so a panic is contained;
/// the task is aborted when the deadline passes or this future is dropped.
async fn guarded<T: Send + 'static>(
    deadline: Duration,
    inner: JoinHandle<T>,
) -> Result<T, GuardFail> {
    let _guard = AbortOnDrop(inner.abort_handle());
    match timeout(deadline, inner).await {
        Ok(Ok(v)) => Ok(v),
        Ok(Err(_)) => Err(GuardFail::Panicked),
        Err(_) => Err(GuardFail::TimedOut),
    }
}

async fn recv_out(rx: &mut Option<mpsc::Receiver<Out>>) -> Option<Out> {
    match rx {
        Some(rx) => rx.recv().await,
        None => std::future::pending().await,
    }
}

/// Reads lines from a pipe with a length limit: a stdout record over
/// [`MAX_PROVIDER_RECORD_BYTES`] ends the reader with [`Out::Oversize`]; a
/// stderr line is cut to [`STDERR_LINE_BYTES`].
async fn pump<R: AsyncRead + Unpin>(reader: R, tx: mpsc::Sender<Out>, stderr: bool) {
    let limit = if stderr {
        STDERR_LINE_BYTES
    } else {
        MAX_PROVIDER_RECORD_BYTES
    };
    let mut reader = BufReader::new(reader);
    let mut line: Vec<u8> = Vec::new();
    let mut over = false;
    loop {
        let chunk = match reader.fill_buf().await {
            Ok(c) if !c.is_empty() => c,
            _ => {
                if !line.is_empty() && !over {
                    let _ = tx.send(out_of(&line, stderr)).await;
                }
                return;
            }
        };
        let (piece, rest, ends) = match chunk.iter().position(|b| *b == b'\n') {
            Some(i) => (&chunk[..i], i + 1, true),
            None => (chunk, chunk.len(), false),
        };
        if !over {
            let room = limit.saturating_sub(line.len());
            if piece.len() > room {
                if stderr {
                    line.extend_from_slice(&piece[..room]);
                }
                over = true;
            } else {
                line.extend_from_slice(piece);
            }
        }
        reader.consume(rest);
        if ends {
            let sent = if over && !stderr {
                let _ = tx.send(Out::Oversize).await;
                return;
            } else {
                tx.send(out_of(&line, stderr)).await
            };
            if sent.is_err() {
                return;
            }
            line.clear();
            over = false;
        }
    }
}

fn out_of(line: &[u8], stderr: bool) -> Out {
    let text = String::from_utf8_lossy(line).into_owned();
    if stderr {
        Out::Stderr(text)
    } else {
        Out::Stdout(text)
    }
}

fn is_init_response(line: &str) -> bool {
    serde_json::from_str::<Value>(line).is_ok_and(|v| {
        v.get("type").and_then(Value::as_str) == Some("control_response")
            && v.pointer("/response/request_id").and_then(Value::as_str) == Some(INIT_REQUEST_ID)
    })
}

fn deny_text(reason: &str) -> String {
    format!("Denied by Atrium policy: {reason}")
}

fn mcp_config(config: &SessionConfig) -> Value {
    let mut servers = serde_json::Map::new();
    for s in &config.mcp_servers {
        let env: serde_json::Map<String, Value> = s
            .env
            .iter()
            .map(|(k, v)| (k.clone(), Value::String(v.clone())))
            .collect();
        servers.insert(
            s.name.clone(),
            json!({
                "command": s.command,
                "args": s.args,
                "env": env,
            }),
        );
    }
    json!({ "mcpServers": servers })
}

/// How many names [`create_private_dir`] tries before giving up.
const PRIVATE_DIR_TRIES: usize = 16;

/// Creates a folder only this user can enter (the MCP config can hold
/// credentials) in `base`, the shared temp folder, under the first of
/// `names` that is free.
///
/// Each folder is created on its own (not recursively), so a name that
/// already exists, whoever made it and whatever it is (a folder, a file, a
/// symlink), fails with `AlreadyExists` and the next name is tried: an
/// existing folder is never reused (gate finding N9). The new folder must
/// then be a real folder with mode `0700`; its owner is checked against the
/// first file written in it ([`write_private`]).
fn create_private_dir(
    base: &Path,
    names: impl IntoIterator<Item = String>,
) -> std::io::Result<PathBuf> {
    use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
    for name in names {
        let path = base.join(name);
        match fs::DirBuilder::new().mode(0o700).create(&path) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
        let meta = fs::symlink_metadata(&path)?;
        if !meta.is_dir() || meta.file_type().is_symlink() {
            return Err(std::io::Error::other(format!(
                "{} is not the folder just created",
                path.display()
            )));
        }
        // The umask can only take bits away; make it exactly 0700.
        if meta.permissions().mode() & 0o7777 != 0o700 {
            fs::set_permissions(&path, fs::Permissions::from_mode(0o700))?;
            let mode = fs::symlink_metadata(&path)?.permissions().mode() & 0o7777;
            if mode != 0o700 {
                return Err(std::io::Error::other(format!(
                    "{} has mode {mode:04o}, expected 0700",
                    path.display()
                )));
            }
        }
        return Ok(path);
    }
    Err(std::io::Error::new(
        std::io::ErrorKind::AlreadyExists,
        format!(
            "no free name for the session's private folder in {}",
            base.display()
        ),
    ))
}

/// Writes a new `0600` file. The folder it is in must be owned by the user
/// that owns the file just created, this process's user, and closed to
/// everyone else; otherwise nothing is written.
fn write_private(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
    let mut f = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)?;
    let mine = f.metadata()?.uid();
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    let dir = fs::symlink_metadata(parent)?;
    if dir.uid() != mine || dir.mode() & 0o077 != 0 || !dir.is_dir() {
        drop(f);
        let _ = fs::remove_file(path);
        return Err(std::io::Error::other(format!(
            "{} is not a private folder of this user",
            parent.display()
        )));
    }
    f.write_all(bytes)
}

/// Builds the `updatedInput` for `AskUserQuestion`: Claude Code reads the
/// answers from an `answers` object keyed by question text, one string per
/// question (labels joined by `, ` for multi-select, or the free text).
fn answered_input(input: &Value, answers: &[QuestionAnswer]) -> Value {
    let mut updated = input.clone();
    let mut map = serde_json::Map::new();
    let questions = input
        .get("questions")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    for a in answers {
        let Some(qi) = a
            .question_id
            .strip_prefix('q')
            .and_then(|n| n.parse::<usize>().ok())
        else {
            continue;
        };
        let Some(q) = questions.get(qi) else {
            continue;
        };
        let text = q.get("question").and_then(Value::as_str).unwrap_or("");
        let options = q
            .get("options")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        let mut parts: Vec<String> = a
            .selected
            .iter()
            .filter_map(|id| {
                let oi = id.strip_prefix('o')?.parse::<usize>().ok()?;
                options
                    .get(oi)?
                    .get("label")
                    .and_then(Value::as_str)
                    .map(str::to_owned)
            })
            .collect();
        if let Some(t) = &a.text {
            parts.push(t.clone());
        }
        map.insert(text.to_owned(), Value::String(parts.join(", ")));
    }
    updated["answers"] = Value::Object(map);
    updated
}

#[cfg(test)]
mod tests {
    use super::super::tools::tool_check;
    use super::*;
    use atrium_protocol::agent::ToolStatus;

    #[test]
    fn answers_are_keyed_by_question_text_with_labels_joined() {
        let input = json!({"questions":[
            {"question":"Pick some","options":[{"label":"A"},{"label":"B"},{"label":"C"}],"multiSelect":true},
            {"question":"Why?","options":[]}]});
        let answers = [
            QuestionAnswer {
                question_id: "q0".into(),
                selected: vec!["o2".into(), "o0".into()],
                text: None,
            },
            QuestionAnswer {
                question_id: "q1".into(),
                selected: vec![],
                text: Some("because".into()),
            },
            QuestionAnswer {
                question_id: "q9".into(),
                selected: vec![],
                text: Some("ignored".into()),
            },
        ];
        let out = answered_input(&input, &answers);
        assert_eq!(out["answers"]["Pick some"], "C, A");
        assert_eq!(out["answers"]["Why?"], "because");
        assert_eq!(out["answers"].as_object().unwrap().len(), 2);
        assert_eq!(out["questions"], input["questions"]);
    }

    // ---- fix round 2, item 7: `live` is checked before the normalizer ----

    struct NoGate;

    impl ToolGate for NoGate {
        fn check<'a>(&'a self, _: &'a ToolCheck) -> BoxFuture<'a, GateDecision> {
            Box::pin(async { GateDecision::Allow })
        }
        fn redeem<'a>(
            &'a self,
            _: &'a ApprovalTicket,
            _: &'a ToolCheck,
        ) -> BoxFuture<'a, GateDecision> {
            Box::pin(async { GateDecision::Allow })
        }
        fn question_ticket(&self, _: Option<u32>) -> BoxFuture<'_, Option<ApprovalTicket>> {
            Box::pin(async { None })
        }
    }

    /// An actor with no process, in a folder of its own, that has seen the
    /// records in `lines`.
    fn actor(name: &str, lines: &[Value]) -> Actor {
        let dir =
            std::env::temp_dir().join(format!("atrium-claude-unit-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let config = SessionConfig {
            cwd: dir.clone(),
            model: None,
            effort: None,
            permissions: PermissionPolicy::Ask,
            gate: Arc::new(NoGate),
            mcp_servers: vec![],
            resume: None,
            env: vec![(
                "CLAUDE_CONFIG_DIR".into(),
                dir.join("user").display().to_string(),
            )],
            program: None,
            on_spawn: None,
        };
        let inputs = DescriptorInputs {
            cwd: dir.clone(),
            env: config.env.clone(),
            setting_sources: None,
            extra_args: vec![],
            managed: Some(vec![]),
            version: None,
            gate_unreachable: false,
        };
        let descriptor = inputs.descriptor();
        let (events_tx, _events_rx) = mpsc::channel(8);
        let (_commands_tx, commands_rx) = mpsc::channel(8);
        let mut a = Actor::new(
            config,
            ClaudeOptions::default(),
            inputs,
            descriptor,
            events_tx,
            commands_rx,
        )
        .unwrap();
        for l in lines {
            a.feed(AdapterInput::Stdout {
                line: l.to_string(),
            });
        }
        a.pending.clear();
        a
    }

    fn init_line() -> Value {
        json!({"type":"system","subtype":"init","session_id":"s","model":"m","tools":["Bash"],"cwd":"."})
    }

    fn bash_call() -> Value {
        json!({"type":"assistant","message":{"model":"m","id":"msg_1","content":[{"type":"tool_use","id":"toolu_1","name":"Bash","input":{"command":"ls"}}]},"session_id":"s"})
    }

    fn shown(a: &Actor) -> Vec<&AgentEvent> {
        a.pending.iter().map(|e| &e.event).collect()
    }

    #[test]
    fn the_launch_asks_for_thinking_unless_the_caller_chose_a_display() {
        let mut a = actor("thinking-args", &[]);
        a.inputs.version = Some("7.0.1".into());
        let flags = |a: &Actor| {
            let args = a.args_with(&["7.0.1"]);
            args.iter()
                .enumerate()
                .filter(|(_, x)| x.starts_with("--thinking-display"))
                .map(|(i, _)| args[i..args.len().min(i + 2)].join(" "))
                .collect::<Vec<_>>()
        };
        assert_eq!(flags(&a), ["--thinking-display summarized"]);
        // The launch itself reads the shipped list, which has no such version.
        assert!(!a.args().iter().any(|x| x.starts_with("--thinking-display")));
        // The caller's own choice wins, in either spelling, and appears once.
        a.options.extra_args = vec!["--thinking-display".into(), "omitted".into()];
        assert_eq!(flags(&a), ["--thinking-display omitted"]);
        a.options.extra_args = vec!["--thinking-display=omitted".into()];
        assert_eq!(flags(&a), ["--thinking-display=omitted"]);
        // A flag that only starts with the same letters is another flag.
        a.options.extra_args = vec!["--thinking-display-other".into()];
        assert_eq!(
            flags(&a),
            ["--thinking-display summarized", "--thinking-display-other"]
        );
        // A version that is not listed gets no flag.
        a.options.extra_args = vec![];
        a.inputs.version = Some("7.0.2".into());
        assert!(flags(&a).is_empty());
    }

    fn redeem_denied(native: &str) -> Internal {
        let input = json!({"command":"ls"});
        Internal::Redeem {
            native: native.into(),
            ticket: ApprovalTicket::new("T1".into(), false),
            check: tool_check(Some("toolu_1"), "Bash", &input, 1),
            input,
            decision: GateDecision::Deny {
                reason: "expired".into(),
            },
            failed: false,
        }
    }

    fn is_denied(e: &&AgentEvent) -> bool {
        matches!(
            e,
            AgentEvent::ToolCallFinished {
                status: ToolStatus::Denied,
                ..
            }
        )
    }

    /// A redeem that comes back after its request was withdrawn (queued
    /// before the withdrawal, handled after) shows nothing.
    #[tokio::test]
    async fn a_redeem_for_a_request_that_is_not_live_is_not_fed() {
        let mut a = actor("redeem-not-live", &[init_line(), bash_call()]);
        a.on_internal(redeem_denied("c1"));
        assert!(
            !shown(&a).iter().any(is_denied),
            "a withdrawn request denied its call: {:?}",
            shown(&a)
        );
        // The same redeem for a live request is shown.
        let mut a = actor("redeem-live", &[init_line(), bash_call()]);
        a.live.insert(Req::CanUse("c1".into()), Origin::default());
        a.on_internal(redeem_denied("c1"));
        assert!(shown(&a).iter().any(is_denied), "{:?}", shown(&a));
    }

    /// A hook call and a `can_use_tool` request with one id are two
    /// requests: the answer for one is not fed because the other is live.
    #[tokio::test]
    async fn a_hook_call_does_not_keep_a_can_use_request_of_the_same_id_live() {
        let input = json!({"command":"ls"});
        let gate_for_can_use = || Internal::Gate {
            reply: Reply::CanUse {
                request_id: "r1".into(),
                input: input.clone(),
            },
            check: tool_check(Some("toolu_1"), "Bash", &input, 1),
            decision: GateDecision::Deny {
                reason: "no".into(),
            },
            failed: false,
            permit: None,
        };
        let mut a = actor("namespaces", &[init_line(), bash_call()]);
        a.live.insert(Req::Hook("r1".into()), Origin::default());
        a.on_internal(gate_for_can_use());
        assert!(shown(&a).is_empty(), "{:?}", shown(&a));
        assert!(a.live.contains_key(&Req::Hook("r1".into())));
        // Withdrawing "r1" withdraws both.
        a.live.insert(Req::CanUse("r1".into()), Origin::default());
        a.forget_native("r1");
        assert!(a.live.is_empty());
    }

    /// A question ticket for a request that is not live is not shown.
    #[tokio::test]
    async fn a_question_ticket_for_a_request_that_is_not_live_is_not_fed() {
        let question = json!({"type":"control_request","request_id":"c1","request":{"subtype":"can_use_tool","tool_name":"AskUserQuestion","tool_use_id":"toolu_q","input":{"questions":[{"question":"Q?","options":[{"label":"A"},{"label":"B"}]}]}}});
        let ask = |a: &mut Actor| {
            a.on_internal(Internal::Question {
                native: "c1".into(),
                ticket: Some(ApprovalTicket::new("Q1".into(), false)),
                input: json!({}),
                failed: false,
                permit: None,
            });
        };
        let mut a = actor("question-not-live", &[init_line(), question.clone()]);
        ask(&mut a);
        assert!(
            !shown(&a)
                .iter()
                .any(|e| matches!(e, AgentEvent::QuestionAsked { .. })),
            "{:?}",
            shown(&a)
        );
        let mut a = actor("question-live", &[init_line(), question]);
        a.live.insert(Req::CanUse("c1".into()), Origin::default());
        ask(&mut a);
        assert!(
            shown(&a)
                .iter()
                .any(|e| matches!(e, AgentEvent::QuestionAsked { .. })),
            "{:?}",
            shown(&a)
        );
    }

    #[tokio::test]
    async fn withdrawing_hook_ask_and_redeeming_tickets_queues_gate_withdraw() {
        // 1. A hook Ask followed by tool_result (never followed by can_use_tool)
        //    is queued for withdrawal.
        let mut a = actor("hook-tool-result", &[init_line(), bash_call()]);
        let input = json!({"command": "ls"});
        let check = tool_check(Some("toolu_1"), "Bash", &input, 1);
        let key = gate_key(Some("toolu_1"), "Bash", &input);
        a.hook_asked.entry(key).or_default().push_back(HookAsked {
            call_id: Some("toolu_1".into()),
            ticket: ApprovalTicket::new("H1".into(), false),
            permit: None,
            origin: Origin::default(),
        });
        let tool_result = json!({
            "type": "user",
            "message": {
                "role": "user",
                "content": [{"type": "tool_result", "tool_use_id": "toolu_1", "content": "ok", "is_error": false}]
            },
            "session_id": "s"
        });
        a.on_stdout(tool_result.to_string(), true);
        assert!(a.hook_asked.is_empty());
        assert_eq!(
            a.pending_withdrawals
                .iter()
                .map(|(t, _)| t.request_id.as_str())
                .collect::<Vec<_>>(),
            vec!["H1"]
        );

        // 2. An approval currently redeeming that gets cancelled via control_cancel_request
        //    is queued for withdrawal.
        let mut a = actor("redeeming-cancel", &[init_line(), bash_call()]);
        a.live.insert(Req::CanUse("c1".into()), Origin::default());
        a.redeeming
            .insert("c1".into(), (ApprovalTicket::new("R1".into(), false), None));
        a.forget_native("c1");
        assert_eq!(
            a.pending_withdrawals
                .iter()
                .map(|(t, _)| t.request_id.as_str())
                .collect::<Vec<_>>(),
            vec!["R1"]
        );

        // 3. An in-flight Gate Ask arriving after the request left `live` is queued for withdrawal.
        let mut a = actor("late-ask", &[init_line(), bash_call()]);
        a.on_internal(Internal::Gate {
            reply: Reply::CanUse {
                request_id: "c1".into(),
                input,
            },
            check,
            decision: GateDecision::Ask {
                ticket: ApprovalTicket::new("L1".into(), false),
            },
            failed: false,
            permit: None,
        });
        assert_eq!(
            a.pending_withdrawals
                .iter()
                .map(|(t, _)| t.request_id.as_str())
                .collect::<Vec<_>>(),
            vec!["L1"]
        );
    }

    struct BlockingWithdrawGate {
        started: Arc<AtomicUsize>,
        release: tokio::sync::watch::Receiver<bool>,
    }

    impl ToolGate for BlockingWithdrawGate {
        fn check<'a>(&'a self, _: &'a ToolCheck) -> BoxFuture<'a, GateDecision> {
            Box::pin(async { GateDecision::Allow })
        }
        fn redeem<'a>(
            &'a self,
            _: &'a ApprovalTicket,
            _: &'a ToolCheck,
        ) -> BoxFuture<'a, GateDecision> {
            Box::pin(async { GateDecision::Allow })
        }
        fn question_ticket(&self, _: Option<u32>) -> BoxFuture<'_, Option<ApprovalTicket>> {
            Box::pin(async { None })
        }
        fn withdraw<'a>(&'a self, _: &'a ApprovalTicket) -> BoxFuture<'a, ()> {
            self.started.fetch_add(1, Ordering::AcqRel);
            let mut rx = self.release.clone();
            Box::pin(async move {
                let _ = rx.wait_for(|v| *v).await;
            })
        }
    }

    #[tokio::test(start_paused = true)]
    async fn withdraw_timeout_bounds_drain_without_shrinking_gate_deadline() {
        let gate_deadline = Duration::from_secs(73);
        let override_timeout = Duration::from_secs(11);

        let adapter = ClaudeAdapter::new(ClaudeOptions {
            gate_deadline,
            withdraw_timeout: Some(override_timeout),
            ..ClaudeOptions::default()
        });
        assert_eq!(adapter.options.gate_deadline, gate_deadline);
        assert_eq!(adapter.options.withdraw_timeout, Some(override_timeout));

        // 1. With an explicit `withdraw_timeout`, `drain_withdrawals` stays
        //    pending before `override_timeout` (11 s) and detaches at exact
        //    `override_timeout` rather than `gate_deadline` (73 s).
        let started = Arc::new(AtomicUsize::new(0));
        let (release_tx, release_rx) = tokio::sync::watch::channel(false);
        let mut a = actor("withdraw-timeout", &[init_line()]);
        a.options.gate_deadline = gate_deadline;
        a.options.withdraw_timeout = Some(override_timeout);
        a.gate = Arc::new(BlockingWithdrawGate {
            started: started.clone(),
            release: release_rx,
        });
        a.queue_withdraw(ApprovalTicket::new("W1".into(), false), None);

        let start = TokioInstant::now();
        {
            let mut drain = Box::pin(a.drain_withdrawals());
            tokio::select! {
                biased;
                _ = &mut drain => panic!("drain_withdrawals detached immediately"),
                _ = std::future::ready(()) => {}
            }
            tokio::time::advance(override_timeout - Duration::from_secs(1)).await;
            tokio::select! {
                biased;
                _ = &mut drain => panic!("drain_withdrawals detached before withdraw_timeout"),
                _ = std::future::ready(()) => {}
            }
            assert_eq!(started.load(Ordering::Acquire), 1);

            tokio::time::advance(Duration::from_secs(1)).await;
            tokio::select! {
                biased;
                _ = &mut drain => {}
                _ = std::future::ready(()) => {
                    panic!("drain_withdrawals did not detach at withdraw_timeout")
                }
            }
        }
        assert_eq!(start.elapsed(), override_timeout);
        assert!(a.pending_withdrawals.is_empty());
        assert_eq!(started.load(Ordering::Acquire), 1);
        let _ = release_tx.send(true);

        // 2. With no override (`withdraw_timeout = None`), `drain_withdrawals`
        //    falls back to `options.gate_deadline`, stays pending past
        //    `override_timeout` all the way to `gate_deadline - 1 s`, and
        //    detaches at exact `gate_deadline` (73 s).
        let started_fb = Arc::new(AtomicUsize::new(0));
        let (release_fb_tx, release_fb_rx) = tokio::sync::watch::channel(false);
        let mut b = actor("withdraw-timeout-fallback", &[init_line()]);
        b.options.gate_deadline = gate_deadline;
        b.options.withdraw_timeout = None;
        b.gate = Arc::new(BlockingWithdrawGate {
            started: started_fb.clone(),
            release: release_fb_rx,
        });
        b.queue_withdraw(ApprovalTicket::new("W2".into(), false), None);

        let start_fb = TokioInstant::now();
        {
            let mut drain_fb = Box::pin(b.drain_withdrawals());
            tokio::select! {
                biased;
                _ = &mut drain_fb => panic!("fallback drain_withdrawals detached immediately"),
                _ = std::future::ready(()) => {}
            }
            tokio::time::advance(gate_deadline - Duration::from_secs(1)).await;
            tokio::select! {
                biased;
                _ = &mut drain_fb => {
                    panic!("fallback drain_withdrawals detached before gate_deadline")
                }
                _ = std::future::ready(()) => {}
            }
            assert_eq!(started_fb.load(Ordering::Acquire), 1);

            tokio::time::advance(Duration::from_secs(1)).await;
            tokio::select! {
                biased;
                _ = &mut drain_fb => {}
                _ = std::future::ready(()) => {
                    panic!("fallback drain_withdrawals did not detach at gate_deadline")
                }
            }
        }
        assert_eq!(start_fb.elapsed(), gate_deadline);
        assert!(b.pending_withdrawals.is_empty());
        assert_eq!(started_fb.load(Ordering::Acquire), 1);
        let _ = release_fb_tx.send(true);
    }

    /// Setting `ClaudeOptions::withdraw_timeout` before `start()` must reach the
    /// running `Actor` through the public `AgentAdapter::start` path.
    #[tokio::test]
    async fn withdraw_timeout_option_propagates_through_start() {
        use std::os::unix::fs::PermissionsExt;

        struct QuestionBlockingWithdrawGate {
            withdraw_started: tokio::sync::watch::Sender<bool>,
            release_withdraw: tokio::sync::watch::Receiver<bool>,
            withdrawn: Arc<std::sync::Mutex<Vec<String>>>,
        }

        impl ToolGate for QuestionBlockingWithdrawGate {
            fn check<'a>(&'a self, _: &'a ToolCheck) -> BoxFuture<'a, GateDecision> {
                Box::pin(async { GateDecision::Allow })
            }
            fn redeem<'a>(
                &'a self,
                _: &'a ApprovalTicket,
                _: &'a ToolCheck,
            ) -> BoxFuture<'a, GateDecision> {
                Box::pin(async { GateDecision::Allow })
            }
            fn question_ticket(&self, _: Option<u32>) -> BoxFuture<'_, Option<ApprovalTicket>> {
                Box::pin(async { Some(ApprovalTicket::new("Q_PROP".into(), false)) })
            }
            fn withdraw<'a>(&'a self, ticket: &'a ApprovalTicket) -> BoxFuture<'a, ()> {
                self.withdrawn
                    .lock()
                    .unwrap()
                    .push(ticket.request_id.clone());
                let _ = self.withdraw_started.send(true);
                let mut rx = self.release_withdraw.clone();
                Box::pin(async move {
                    let _ = rx.wait_for(|v| *v).await;
                })
            }
        }

        let dir = std::env::temp_dir().join(format!(
            "atrium-claude-unit-{}-withdraw-propagate",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let script = dir.join("fake-claude-prop.py");
        fs::write(
            &script,
            r#"#!/usr/bin/env python3
import json, sys
if len(sys.argv) > 1 and sys.argv[1] == "--version":
    print("2.1.308 (Claude Code)")
    sys.exit(0)
for line in sys.stdin:
    v = json.loads(line)
    t = v.get("type")
    if t == "control_request" and v.get("request", {}).get("subtype") == "initialize":
        print(json.dumps({"type":"control_response","response":{"subtype":"success","request_id":v["request_id"],"response":{"commands":[]}}}), flush=True)
    elif t == "user":
        print(json.dumps({"type":"system","subtype":"init","session_id":"s-prop","model":"m","tools":["AskUserQuestion"],"cwd":"."}), flush=True)
        print(json.dumps({"type":"control_request","request_id":"q1","request":{"subtype":"can_use_tool","tool_name":"AskUserQuestion","tool_use_id":"tu_q1","input":{"questions":[{"question":"Q?","options":[{"label":"A"},{"label":"B"}]}]}}}), flush=True)
    elif t == "control_response":
        break
"#,
        )
        .unwrap();
        fs::set_permissions(&script, fs::Permissions::from_mode(0o700)).unwrap();

        let (withdraw_started_tx, mut withdraw_started_rx) = tokio::sync::watch::channel(false);
        let (release_withdraw_tx, release_withdraw_rx) = tokio::sync::watch::channel(false);
        let withdrawn = Arc::new(std::sync::Mutex::new(Vec::new()));
        let gate = Arc::new(QuestionBlockingWithdrawGate {
            withdraw_started: withdraw_started_tx,
            release_withdraw: release_withdraw_rx,
            withdrawn: withdrawn.clone(),
        });

        let config = SessionConfig {
            cwd: dir.clone(),
            model: None,
            effort: None,
            permissions: PermissionPolicy::Ask,
            gate,
            mcp_servers: vec![],
            resume: None,
            env: vec![(
                "CLAUDE_CONFIG_DIR".into(),
                dir.join("user").display().to_string(),
            )],
            program: Some(script),
            on_spawn: None,
        };

        let mut session = ClaudeAdapter::new(ClaudeOptions {
            gate_deadline: Duration::from_secs(600),
            withdraw_timeout: Some(Duration::from_millis(20)),
            managed_settings: Some(vec![]),
            ..ClaudeOptions::default()
        })
        .start(config, Transport::Local)
        .await
        .unwrap();

        session
            .commands
            .send(SessionCommand::SendUserMessage { text: "go".into() })
            .await
            .unwrap();

        let req_id = timeout(Duration::from_secs(30), async {
            while let Some(env) = session.events.recv().await {
                if let AgentEvent::QuestionAsked { request_id, .. } = env.event {
                    return request_id;
                }
            }
            panic!("session ended before QuestionAsked");
        })
        .await
        .expect("timed out waiting for QuestionAsked");
        assert_eq!(req_id, "Q_PROP");

        session
            .commands
            .send(SessionCommand::DeclineQuestion { request_id: req_id })
            .await
            .unwrap();

        timeout(
            Duration::from_secs(30),
            withdraw_started_rx.wait_for(|v| *v),
        )
        .await
        .expect("timed out waiting for gate.withdraw")
        .unwrap();

        // If `withdraw_timeout: Some(20 ms)` did not propagate through `start()`,
        // `drain_withdrawals` would block the actor loop for `gate_deadline` (600 s)
        // and this shutdown would time out.
        let _ = session.commands.send(SessionCommand::Shutdown).await;
        drop(session.commands);
        timeout(Duration::from_secs(30), async {
            while let Some(env) = session.events.recv().await {
                if matches!(env.event, AgentEvent::SessionEnded { .. }) {
                    break;
                }
            }
        })
        .await
        .expect("shutdown blocked on gate_deadline instead of propagated withdraw_timeout");

        assert_eq!(withdrawn.lock().unwrap().as_slice(), ["Q_PROP"]);
        let _ = release_withdraw_tx.send(true);
        let _ = fs::remove_dir_all(&dir);
    }

    /// A `question_ticket` that resolves after `gate_deadline` must:
    /// - deny the `AskUserQuestion` on the provider pipe with no `QuestionAsked`,
    /// - hold the in-flight slot and permit while the late ticket call is running,
    /// - withdraw the late ticket (`L1`) exactly once via `OrphanGuard::drop`,
    /// - hold the permit until that withdrawal finishes.
    #[tokio::test(start_paused = true)]
    async fn late_question_ticket_denies_without_event_and_withdraws_orphan() {
        struct LateQuestionGate {
            ticket_entered: tokio::sync::watch::Sender<bool>,
            release_ticket: tokio::sync::watch::Receiver<bool>,
            withdraw_started: tokio::sync::watch::Sender<bool>,
            release_withdraw: tokio::sync::watch::Receiver<bool>,
            withdraw_finished: tokio::sync::watch::Sender<bool>,
            withdrawn: Arc<std::sync::Mutex<Vec<String>>>,
        }

        impl ToolGate for LateQuestionGate {
            fn check<'a>(&'a self, _: &'a ToolCheck) -> BoxFuture<'a, GateDecision> {
                Box::pin(async { GateDecision::Allow })
            }
            fn redeem<'a>(
                &'a self,
                _: &'a ApprovalTicket,
                _: &'a ToolCheck,
            ) -> BoxFuture<'a, GateDecision> {
                Box::pin(async { GateDecision::Allow })
            }
            fn question_ticket(&self, _: Option<u32>) -> BoxFuture<'_, Option<ApprovalTicket>> {
                let _ = self.ticket_entered.send(true);
                let mut rx = self.release_ticket.clone();
                Box::pin(async move {
                    let _ = rx.wait_for(|v| *v).await;
                    Some(ApprovalTicket::new("L1".into(), false))
                })
            }
            fn withdraw<'a>(&'a self, ticket: &'a ApprovalTicket) -> BoxFuture<'a, ()> {
                self.withdrawn
                    .lock()
                    .unwrap()
                    .push(ticket.request_id.clone());
                let _ = self.withdraw_started.send(true);
                let mut rx = self.release_withdraw.clone();
                let finished = self.withdraw_finished.clone();
                Box::pin(async move {
                    let _ = rx.wait_for(|v| *v).await;
                    let _ = finished.send(true);
                })
            }
        }

        let (ticket_entered_tx, mut ticket_entered_rx) = tokio::sync::watch::channel(false);
        let (release_ticket_tx, release_ticket_rx) = tokio::sync::watch::channel(false);
        let (withdraw_started_tx, mut withdraw_started_rx) = tokio::sync::watch::channel(false);
        let (release_withdraw_tx, release_withdraw_rx) = tokio::sync::watch::channel(false);
        let (withdraw_finished_tx, mut withdraw_finished_rx) = tokio::sync::watch::channel(false);
        let withdrawn = Arc::new(std::sync::Mutex::new(Vec::new()));

        let gate = Arc::new(LateQuestionGate {
            ticket_entered: ticket_entered_tx,
            release_ticket: release_ticket_rx,
            withdraw_started: withdraw_started_tx,
            release_withdraw: release_withdraw_rx,
            withdraw_finished: withdraw_finished_tx,
            withdrawn: withdrawn.clone(),
        });

        let dir = std::env::temp_dir().join(format!(
            "atrium-claude-unit-{}-late-question-ticket",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let config = SessionConfig {
            cwd: dir.clone(),
            model: None,
            effort: None,
            permissions: PermissionPolicy::Ask,
            gate,
            mcp_servers: vec![],
            resume: None,
            env: vec![(
                "CLAUDE_CONFIG_DIR".into(),
                dir.join("user").display().to_string(),
            )],
            program: None,
            on_spawn: None,
        };
        let inputs = DescriptorInputs {
            cwd: dir.clone(),
            env: config.env.clone(),
            setting_sources: None,
            extra_args: vec![],
            managed: Some(vec![]),
            version: None,
            gate_unreachable: false,
        };
        let descriptor = inputs.descriptor();
        let (events_tx, mut events_rx) = mpsc::channel(32);
        let (commands_tx, commands_rx) = mpsc::channel(8);
        let (stdin_tx, mut stdin_rx) = mpsc::unbounded_channel();
        let (out_tx, out_rx) = mpsc::channel(8);

        let mut a = Actor::new(
            config,
            ClaudeOptions {
                gate_deadline: Duration::from_millis(20),
                ..ClaudeOptions::default()
            },
            inputs,
            descriptor,
            events_tx,
            commands_rx,
        )
        .unwrap();
        let gate_permits = a.gate_permits.clone();
        let gate_in_flight = a.gate_in_flight.clone();
        a.proc = Some(Proc {
            child: None,
            identity: ProcessIdentity {
                pid: std::process::id(),
                pgid: std::process::id(),
                start_time: 0,
                executable: PathBuf::new(),
            },
            stdin_tx: Some(stdin_tx),
            writer: tokio::spawn(async {}),
            readers: Vec::new(),
        });
        a.out_rx = Some(out_rx);

        let actor_task = tokio::spawn(a.run());

        out_tx
            .send(Out::Stdout(init_line().to_string()))
            .await
            .unwrap();
        let question = json!({
            "type": "control_request",
            "request_id": "c1",
            "request": {
                "subtype": "can_use_tool",
                "tool_name": "AskUserQuestion",
                "tool_use_id": "toolu_late_q",
                "input": {
                    "questions": [{
                        "question": "Late?",
                        "options": [{"label": "Yes"}, {"label": "No"}]
                    }]
                }
            }
        });
        out_tx
            .send(Out::Stdout(question.to_string()))
            .await
            .unwrap();

        // Wait until `question_ticket` is blocked inside the gate.
        timeout(Duration::from_secs(2), ticket_entered_rx.wait_for(|v| *v))
            .await
            .expect("timed out waiting for question_ticket entry")
            .unwrap();
        assert_eq!(gate_in_flight.load(Ordering::Acquire), 1);
        assert_eq!(
            gate_permits.available_permits(),
            MAX_IN_FLIGHT_GATE_CALLS - 1
        );

        // `gate_deadline` (20 ms) expires and denies on the provider pipe.
        let line = timeout(Duration::from_secs(2), stdin_rx.recv())
            .await
            .expect("timed out waiting for deny on provider pipe")
            .expect("provider stdin closed before deny");
        let reply: Value = serde_json::from_str(&line).unwrap();
        assert_eq!(reply["type"], "control_response");
        assert_eq!(reply["response"]["request_id"], "c1");
        assert_eq!(reply["response"]["response"]["behavior"], "deny");

        // No `QuestionAsked` was emitted, and both the in-flight slot and permit
        // remain held while the timed-out `question_ticket` is still running.
        while let Ok(env) = events_rx.try_recv() {
            assert!(
                !matches!(env.event, AgentEvent::QuestionAsked { .. }),
                "unexpected QuestionAsked after timeout: {:?}",
                env.event
            );
        }
        assert_eq!(gate_in_flight.load(Ordering::Acquire), 1);
        assert_eq!(
            gate_permits.available_permits(),
            MAX_IN_FLIGHT_GATE_CALLS - 1
        );

        // Release the late ticket: `OrphanGuard::drop` queues `L1` for withdrawal
        // and keeps the permit held until `gate.withdraw` completes.
        let _ = release_ticket_tx.send(true);
        timeout(Duration::from_secs(2), withdraw_started_rx.wait_for(|v| *v))
            .await
            .expect("timed out waiting for late-ticket withdrawal")
            .unwrap();
        assert_eq!(withdrawn.lock().unwrap().as_slice(), ["L1"]);
        assert_eq!(
            gate_permits.available_permits(),
            MAX_IN_FLIGHT_GATE_CALLS - 1,
            "permit must stay held until late-ticket withdrawal finishes"
        );

        // Release the withdrawal and verify the permit and in-flight slot clear.
        let _ = release_withdraw_tx.send(true);
        timeout(
            Duration::from_secs(2),
            withdraw_finished_rx.wait_for(|v| *v),
        )
        .await
        .expect("timed out waiting for withdrawal to finish")
        .unwrap();
        let all_permits = timeout(
            Duration::from_secs(2),
            gate_permits.acquire_many(MAX_IN_FLIGHT_GATE_CALLS as u32),
        )
        .await
        .expect("permit was not released after late-ticket withdrawal finished")
        .unwrap();
        drop(all_permits);
        assert_eq!(gate_in_flight.load(Ordering::Acquire), 0);
        assert_eq!(withdrawn.lock().unwrap().as_slice(), ["L1"]);

        drop(commands_tx);
        drop(out_tx);
        timeout(Duration::from_secs(2), actor_task)
            .await
            .expect("actor did not shut down cleanly")
            .unwrap();
        while let Some(env) = events_rx.recv().await {
            assert!(
                !matches!(env.event, AgentEvent::QuestionAsked { .. }),
                "unexpected QuestionAsked before shutdown: {:?}",
                env.event
            );
        }
        let _ = fs::remove_dir_all(&dir);
    }

    /// Gate finding N9: the session's MCP folder in the shared temp folder
    /// was created with `recursive(true)`, which accepts a folder someone
    /// else already made at that path. A taken name is now skipped.
    #[test]
    fn a_folder_already_at_the_chosen_path_is_never_reused() {
        use std::os::unix::fs::PermissionsExt;
        let base =
            std::env::temp_dir().join(format!("atrium-claude-private-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(&base).unwrap();

        // Someone else's folder, open to all, with a planted config.
        let taken = base.join("taken");
        fs::create_dir_all(&taken).unwrap();
        fs::write(taken.join("mcp.json"), "planted").unwrap();
        fs::set_permissions(&taken, fs::Permissions::from_mode(0o777)).unwrap();
        // A symlink to a folder, and a plain file, at the next names.
        let elsewhere = base.join("elsewhere");
        fs::create_dir_all(&elsewhere).unwrap();
        std::os::unix::fs::symlink(&elsewhere, base.join("link")).unwrap();
        fs::write(base.join("file"), "x").unwrap();

        let names = ["taken", "link", "file", "fresh"].map(str::to_owned);
        let dir = create_private_dir(&base, names).unwrap();
        assert_eq!(dir, base.join("fresh"));
        let mode = fs::symlink_metadata(&dir).unwrap().permissions().mode() & 0o7777;
        assert_eq!(mode, 0o700);
        write_private(&dir.join("mcp.json"), b"{}").unwrap();
        // Nothing of the taken names was touched.
        assert_eq!(
            fs::read_to_string(taken.join("mcp.json")).unwrap(),
            "planted"
        );
        let taken_mode = fs::metadata(&taken).unwrap().permissions().mode() & 0o7777;
        assert_eq!(taken_mode, 0o777);
        assert_eq!(fs::read_dir(&elsewhere).unwrap().count(), 0);

        // Only taken names: refused, nothing created.
        let err = create_private_dir(&base, ["taken".to_owned()]).unwrap_err();
        assert_eq!(err.kind(), std::io::ErrorKind::AlreadyExists);

        // A config is never written into a folder others can enter.
        let err = write_private(&taken.join("other.json"), b"{}").unwrap_err();
        assert!(err.to_string().contains("not a private folder"), "{err}");
        assert!(!taken.join("other.json").exists());

        let _ = fs::remove_dir_all(&base);
    }
}
