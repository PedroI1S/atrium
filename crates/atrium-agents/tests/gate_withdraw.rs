//! CR-18 / P2: both Claude and Codex adapters call `ToolGate::withdraw` when a
//! request is withdrawn (provider cancellation, turn end, interrupt/shutdown,
//! saturation decline, or an `Ask` never followed by `can_use_tool`).
//!
//! Runs against `examples/claude-fake.rs` and `examples/codex-fake.rs` (never a
//! real provider) backed by a real `SessionGate` + `SqliteStore`.

mod common;

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use atrium_agents::claude::{ClaudeAdapter, ClaudeOptions};
use atrium_agents::codex::{CodexAdapter, CodexNormalizer, CodexOptions};
use atrium_agents::{
    AdapterInput, AgentAdapter, ApprovalTicket, BoxFuture, GateDecision, Normalizer,
    PermissionPolicy, Session, SessionConfig, ToolCheck, ToolGate, Transport,
};
use atrium_core::policy::{Ledger, SessionGate, SessionGateConfig, StoreRules};
use atrium_core::store::{SqliteStore, StoreOptions};
use atrium_core::{NewThread, Signal, Store};
use atrium_host::supervise::{ProcessIdentity, kill_recorded};
use atrium_protocol::agent::{AgentEvent, MessageBody, Provider, SessionCommand};
use atrium_protocol::policy::Preset;
use atrium_protocol::thread::{Location, ThreadId};

use common::fake_bin;

/// How long a test waits for something that is bound to happen.
const SOON: Duration = Duration::from_secs(60);
/// What the Codex adapter holds back beyond the event channel before it stops
/// reading Codex (`PENDING_LIMIT` in `src/codex/adapter.rs`).
const PENDING_LIMIT: usize = 4096;

/// A folder of this test's own, removed on drop.
struct Scratch(PathBuf);

impl std::ops::Deref for Scratch {
    type Target = Path;
    fn deref(&self) -> &Path {
        &self.0
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Stops the session's fake if the test fails: `kill_recorded` signals only a
/// process that is still the recorded one.
struct KillGroupOnFailure(ProcessIdentity);

impl KillGroupOnFailure {
    fn of(session: &Session) -> Self {
        Self(session.process.clone().expect("the session has a process"))
    }
}

impl Drop for KillGroupOnFailure {
    fn drop(&mut self) {
        if std::thread::panicking() {
            let _ = kill_recorded(&self.0);
        }
    }
}

fn scratch(name: &str) -> Scratch {
    static SEQ: AtomicUsize = AtomicUsize::new(0);
    let n = SEQ.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "atrium-gate-withdraw-{}-{}-{n}",
        std::process::id(),
        name
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    Scratch(dir)
}

struct SpyGate {
    inner: Arc<SessionGate>,
    asked: Mutex<Vec<ApprovalTicket>>,
    withdrawn: Mutex<Vec<ApprovalTicket>>,
    hold: Option<
        Arc<(
            std::sync::atomic::AtomicBool,
            tokio::sync::Notify,
            AtomicUsize,
        )>,
    >,
}

impl SpyGate {
    fn new(inner: Arc<SessionGate>) -> Arc<Self> {
        Arc::new(Self {
            inner,
            asked: Mutex::default(),
            withdrawn: Mutex::default(),
            hold: None,
        })
    }

    fn holding(
        inner: Arc<SessionGate>,
    ) -> (
        Arc<Self>,
        Arc<(
            std::sync::atomic::AtomicBool,
            tokio::sync::Notify,
            AtomicUsize,
        )>,
    ) {
        let hold = Arc::new((
            std::sync::atomic::AtomicBool::new(false),
            tokio::sync::Notify::new(),
            AtomicUsize::new(0),
        ));
        let gate = Arc::new(Self {
            inner,
            asked: Mutex::default(),
            withdrawn: Mutex::default(),
            hold: Some(hold.clone()),
        });
        (gate, hold)
    }

    fn asked(&self) -> Vec<String> {
        self.asked
            .lock()
            .unwrap()
            .iter()
            .map(|t| t.request_id.clone())
            .collect()
    }

    fn withdrawn(&self) -> Vec<String> {
        self.withdrawn
            .lock()
            .unwrap()
            .iter()
            .map(|t| t.request_id.clone())
            .collect()
    }
}

impl ToolGate for SpyGate {
    fn check<'a>(&'a self, check: &'a ToolCheck) -> BoxFuture<'a, GateDecision> {
        Box::pin(async move {
            if let Some(h) = &self.hold {
                h.2.fetch_add(1, Ordering::AcqRel);
                while !h.0.load(Ordering::Acquire) {
                    h.1.notified().await;
                }
            }
            let d = self.inner.check(check).await;
            if let GateDecision::Ask { ticket } = &d {
                self.asked.lock().unwrap().push(ticket.clone());
            }
            d
        })
    }

    fn redeem<'a>(
        &'a self,
        ticket: &'a ApprovalTicket,
        check: &'a ToolCheck,
    ) -> BoxFuture<'a, GateDecision> {
        self.inner.redeem(ticket, check)
    }

    fn question_ticket(&self, turn: Option<u32>) -> BoxFuture<'_, Option<ApprovalTicket>> {
        Box::pin(async move {
            if let Some(h) = &self.hold {
                h.2.fetch_add(1, Ordering::AcqRel);
                while !h.0.load(Ordering::Acquire) {
                    h.1.notified().await;
                }
            }
            let t = self.inner.question_ticket(turn).await;
            if let Some(ticket) = &t {
                self.asked.lock().unwrap().push(ticket.clone());
            }
            t
        })
    }

    fn withdraw<'a>(&'a self, ticket: &'a ApprovalTicket) -> BoxFuture<'a, ()> {
        Box::pin(async move {
            self.withdrawn.lock().unwrap().push(ticket.clone());
            self.inner.withdraw(ticket).await;
        })
    }
}

struct RealLedger {
    store: Arc<SqliteStore>,
    thread: ThreadId,
    inc: u32,
    gate: Arc<SpyGate>,
    _dir: Scratch,
}

impl RealLedger {
    async fn new(provider: Provider, home: &Path, preset: Preset) -> Self {
        Self::build(provider, home, preset, false).await.0
    }

    async fn holding(
        provider: Provider,
        home: &Path,
        preset: Preset,
    ) -> (
        Self,
        Arc<(
            std::sync::atomic::AtomicBool,
            tokio::sync::Notify,
            AtomicUsize,
        )>,
    ) {
        let (me, hold) = Self::build(provider, home, preset, true).await;
        (me, hold.unwrap())
    }

    async fn build(
        provider: Provider,
        home: &Path,
        preset: Preset,
        with_hold: bool,
    ) -> (
        Self,
        Option<
            Arc<(
                std::sync::atomic::AtomicBool,
                tokio::sync::Notify,
                AtomicUsize,
            )>,
        >,
    ) {
        let dir = scratch("ledger");
        let store = Arc::new(
            SqliteStore::open(&dir.join("atrium.db"), StoreOptions::default())
                .await
                .unwrap(),
        );
        let ledger = Arc::new(Ledger::new(store.requests()));
        let s = store
            .create_thread(NewThread {
                provider,
                model: None,
                effort: None,
                preset,
                location: Location::Home,
                title: "adapter-withdraw".into(),
            })
            .await
            .unwrap();
        let inc = store.begin_incarnation(&s.thread_id).await.unwrap();
        store.signal(&s.thread_id, Signal::Starting).await.unwrap();
        let canon_home = fs::canonicalize(home).unwrap();
        let inner = Arc::new(SessionGate::new(
            SessionGateConfig {
                thread: s.thread_id.clone(),
                incarnation: inc,
                cwd: canon_home.clone(),
                home: canon_home.clone(),
                atrium_data_paths: vec![canon_home.join(".local/share/atrium")],
                atrium_protected_paths: vec![canon_home.join(".config/atrium")],
                preset,
                provider,
                folder: None,
                git_dirs: Vec::new(),
                workspace_id: None,
            },
            ledger,
            Arc::new(StoreRules(store.clone())),
        ));
        let (gate, hold) = if with_hold {
            let (g, h) = SpyGate::holding(inner);
            (g, Some(h))
        } else {
            (SpyGate::new(inner), None)
        };
        (
            Self {
                store,
                thread: s.thread_id,
                inc,
                gate,
                _dir: dir,
            },
            hold,
        )
    }

    async fn open_count(&self) -> u64 {
        self.store
            .requests()
            .open_count(&self.thread, self.inc)
            .await
            .unwrap()
    }
}

fn say(text: &str) -> SessionCommand {
    SessionCommand::SendUserMessage { text: text.into() }
}

async fn next_matching(
    session: &mut Session,
    pred: impl Fn(&AgentEvent) -> bool,
) -> Vec<AgentEvent> {
    let deadline = tokio::time::Instant::now() + SOON;
    let mut out = Vec::new();
    loop {
        let ev = tokio::time::timeout_at(deadline, session.events.recv())
            .await
            .expect("timed out waiting for event")
            .expect("event stream ended early");
        let matched = pred(&ev.event);
        out.push(ev.event);
        if matched {
            return out;
        }
    }
}

/// Ends the session. An adapter sends `SessionEnded` after its last
/// withdrawals, so a test may look at the ledger once this returns.
async fn shutdown(mut session: Session) {
    let _ = session.commands.send(SessionCommand::Shutdown).await;
    next_matching(&mut session, |e| {
        matches!(e, AgentEvent::SessionEnded { .. })
    })
    .await;
}

fn approval_shown(e: &AgentEvent) -> bool {
    matches!(e, AgentEvent::ApprovalRequested { .. })
}

fn turn_done(e: &AgentEvent) -> bool {
    matches!(e, AgentEvent::TurnCompleted { .. })
}

/// A session whose fake asks for a tool call and gives it up 300 ms later,
/// with the approval already open. `over` is the event that shows the end.
///
/// On a busy machine the gate can need longer than that to open the approval,
/// or the adapter sees the request and its end together and never asks: such
/// a session shows nothing about an open approval, and another is started.
async fn given_up_with_the_approval_open(
    name: &str,
    mode: &str,
    over: impl Fn(&AgentEvent) -> bool,
) -> (Scratch, RealLedger, Session, KillGroupOnFailure) {
    let trying = Instant::now();
    loop {
        let dir = scratch(name);
        let ledger = RealLedger::new(Provider::Claude, &dir, Preset::Careful).await;
        let mut session = ClaudeAdapter::new(claude_opts())
            .start(
                claude_config(&dir, mode, ledger.gate.clone()),
                Transport::Local,
            )
            .await
            .unwrap();
        let guard = KillGroupOnFailure::of(&session);
        session.commands.send(say("go")).await.unwrap();
        let seen = next_matching(&mut session, &over).await;
        if seen.iter().any(approval_shown) {
            return (dir, ledger, session, guard);
        }
        shutdown(session).await;
        assert!(
            trying.elapsed() < SOON,
            "{name}: no approval was open when the request was given up"
        );
    }
}

fn claude_config(dir: &Path, mode: &str, gate: Arc<dyn ToolGate>) -> SessionConfig {
    SessionConfig {
        cwd: dir.to_path_buf(),
        model: Some("haiku".into()),
        effort: None,
        permissions: PermissionPolicy::Ask,
        gate,
        mcp_servers: vec![],
        resume: None,
        env: vec![
            ("FAKE_MODE".into(), mode.into()),
            ("FAKE_DIR".into(), dir.display().to_string()),
            (
                "CLAUDE_CONFIG_DIR".into(),
                dir.join("user").display().to_string(),
            ),
        ],
        program: Some(fake_bin("claude-fake")),
        on_spawn: None,
    }
}

fn claude_opts() -> ClaudeOptions {
    ClaudeOptions {
        managed_settings: Some(vec![]),
        // Also how long the adapter waits for a withdrawal before it goes on.
        gate_deadline: SOON,
        ..ClaudeOptions::default()
    }
}

fn codex_config(dir: &Path, mode: &str, gate: Arc<dyn ToolGate>) -> SessionConfig {
    let user_dir = dir.join("empty-codex-home");
    fs::create_dir_all(&user_dir).unwrap();
    SessionConfig {
        cwd: dir.to_path_buf(),
        model: Some("gpt-5".into()),
        effort: None,
        permissions: PermissionPolicy::Ask,
        resume: None,
        mcp_servers: vec![],
        gate,
        env: vec![
            ("FAKE_MODE".into(), mode.into()),
            ("FAKE_DIR".into(), dir.display().to_string()),
            ("CODEX_HOME".into(), user_dir.display().to_string()),
        ],
        program: Some(fake_bin("codex-fake")),
        on_spawn: None,
    }
}

fn codex_opts(dir: &Path) -> CodexOptions {
    CodexOptions {
        user_dir: Some(dir.join("empty-codex-home")),
        system_dir: Some(dir.join("empty-codex-system")),
        withdraw_timeout: Some(SOON),
        ..CodexOptions::default()
    }
}

#[tokio::test]
async fn claude_adapter_withdraws_cancelled_and_turn_ended_requests() {
    // 1. Provider cancels an open `can_use_tool` request (`control_cancel_request`).
    //    The fake's next words show that the adapter is past the cancellation.
    {
        let (_dir, ledger, session, _guard) =
            given_up_with_the_approval_open("claude-cancel", "canuse-cancel", |e| {
                matches!(e, AgentEvent::MessageCompleted {
                    body: MessageBody::Inline { text }, ..
                } if text == "after-cancel")
            })
            .await;
        let asked = ledger.gate.asked();
        assert_eq!(asked.len(), 1);
        assert_eq!(
            ledger.gate.withdrawn(),
            asked,
            "a cancelled request must be withdrawn"
        );
        assert_eq!(ledger.open_count().await, 0);
        shutdown(session).await;
    }

    // 2. Turn ends (`result`) while a `can_use_tool` Ask is still pending.
    let (_dir, ledger, session, _guard) =
        given_up_with_the_approval_open("claude-result", "canuse-result", turn_done).await;
    let asked = ledger.gate.asked();
    assert_eq!(asked.len(), 1);
    assert_eq!(
        ledger.gate.withdrawn(),
        asked,
        "a request must be withdrawn when its turn ends"
    );
    assert_eq!(ledger.open_count().await, 0);
    shutdown(session).await;
}

#[tokio::test]
async fn claude_adapter_withdraws_unmatched_hook_ask_when_input_changes() {
    let dir = scratch("claude-hook-changed");
    let ledger = RealLedger::new(Provider::Claude, &dir, Preset::Home).await;
    let mut session = ClaudeAdapter::new(claude_opts())
        .start(
            claude_config(&dir, "hook-ask-changed", ledger.gate.clone()),
            Transport::Local,
        )
        .await
        .unwrap();
    let _guard = KillGroupOnFailure::of(&session);
    session.commands.send(say("go")).await.unwrap();
    // Wait until the second Ask (for the changed `can_use_tool`) is emitted:
    // the unmatched hook Ask ticket must already have been withdrawn.
    next_matching(&mut session, approval_shown).await;
    let asked = ledger.gate.asked();
    assert_eq!(asked.len(), 2, "expected hook Ask + can_use_tool Ask");
    let withdrawn = ledger.gate.withdrawn();
    assert_eq!(
        withdrawn,
        vec![asked[0].clone()],
        "unmatched hook Ask must be withdrawn immediately"
    );
    assert_eq!(ledger.open_count().await, 1);

    // Interrupt/shutdown withdraws the remaining open approval too.
    shutdown(session).await;
    assert_eq!(ledger.open_count().await, 0);
}

#[tokio::test]
async fn codex_adapter_withdraws_interrupted_approval_and_question_and_saturation() {
    // 1. Interrupted turn with an open approval (`Bash` command `touch x.txt`).
    let dir = scratch("codex-interrupt-approval");
    let ledger = RealLedger::new(Provider::Codex, &dir, Preset::Home).await;
    let mut cfg = codex_config(&dir, "gate", ledger.gate.clone());
    cfg.env.push(("FAKE_CMD".into(), "touch x.txt".into()));
    let mut session = CodexAdapter::with_options(codex_opts(&dir))
        .start(cfg, Transport::Local)
        .await
        .unwrap();
    let _guard = KillGroupOnFailure::of(&session);
    session.commands.send(say("go")).await.unwrap();
    next_matching(&mut session, approval_shown).await;
    assert_eq!(ledger.open_count().await, 1);
    session
        .commands
        .send(SessionCommand::Interrupt)
        .await
        .unwrap();
    next_matching(&mut session, turn_done).await;
    let asked = ledger.gate.asked();
    assert_eq!(asked.len(), 1);
    assert_eq!(
        ledger.gate.withdrawn(),
        asked,
        "an interrupted turn's approval must be withdrawn"
    );
    assert_eq!(ledger.open_count().await, 0);
    shutdown(session).await;

    // 2. Interrupted turn with an open question.
    let dir = scratch("codex-interrupt-question");
    let ledger = RealLedger::new(Provider::Codex, &dir, Preset::Home).await;
    let mut session = CodexAdapter::with_options(codex_opts(&dir))
        .start(
            codex_config(&dir, "question", ledger.gate.clone()),
            Transport::Local,
        )
        .await
        .unwrap();
    let _guard = KillGroupOnFailure::of(&session);
    session.commands.send(say("ask")).await.unwrap();
    next_matching(&mut session, |e| {
        matches!(e, AgentEvent::QuestionAsked { .. })
    })
    .await;
    assert_eq!(ledger.open_count().await, 1);
    session
        .commands
        .send(SessionCommand::Interrupt)
        .await
        .unwrap();
    next_matching(&mut session, turn_done).await;
    let asked = ledger.gate.asked();
    assert_eq!(asked.len(), 1);
    assert_eq!(
        ledger.gate.withdrawn(),
        asked,
        "an interrupted turn's question must be withdrawn"
    );
    assert_eq!(ledger.open_count().await, 0);
    shutdown(session).await;

    // 3. Saturation (`flood-then-ask`) opens tickets then declines them on
    //    saturation: must withdraw so no ledger slot leaks.
    let dir = scratch("codex-saturation");
    let (ledger, hold) = RealLedger::holding(Provider::Codex, &dir, Preset::Careful).await;
    let mut cfg = codex_config(&dir, "flood-then-ask", ledger.gate.clone());
    cfg.env.push(("FAKE_FLOOD_COUNT".into(), "5500".into()));
    // A normalizer of the test's own sees the same inputs as the adapter, and
    // counts the events they make.
    let made = Arc::new(AtomicUsize::new(0));
    let count = made.clone();
    let normalizer = Mutex::new(CodexNormalizer::new());
    let mut options = codex_opts(&dir);
    options.tap = Some(Arc::new(move |input: &AdapterInput, _ms| {
        let events = normalizer.lock().unwrap().on_input(input);
        count.fetch_add(events.len(), Ordering::AcqRel);
    }));
    let session = CodexAdapter::with_options(options)
        .start(cfg, Transport::Local)
        .await
        .unwrap();
    let _guard = KillGroupOnFailure::of(&session);
    session.commands.send(say("flood")).await.unwrap();
    // Full: every event the adapter can hold has been made, and none was read.
    let full = PENDING_LIMIT + session.events.max_capacity();
    let wait_end = Instant::now() + SOON;
    while session.events.len() < session.events.max_capacity()
        || hold.2.load(Ordering::Acquire) < 2
        || made.load(Ordering::Acquire) < full
    {
        assert!(
            Instant::now() < wait_end,
            "never full: {} of {full} events made, {} queued, {} gates started",
            made.load(Ordering::Acquire),
            session.events.len(),
            hold.2.load(Ordering::Acquire)
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(hold.2.load(Ordering::Acquire), 2);
    hold.0.store(true, Ordering::Release);
    hold.1.notify_waiters();

    // Wait until both tickets were opened and withdrawn without draining `events`.
    let wait_withdraw = Instant::now() + SOON;
    loop {
        let asked = ledger.gate.asked();
        let withdrawn = ledger.gate.withdrawn();
        if asked.len() == 2
            && asked.iter().all(|id| withdrawn.contains(id))
            && ledger.open_count().await == 0
        {
            break;
        }
        assert!(
            Instant::now() < wait_withdraw,
            "both opened tickets must be withdrawn on saturation: opened {asked:?}, \
             withdrawn {withdrawn:?}"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    shutdown(session).await;
}
