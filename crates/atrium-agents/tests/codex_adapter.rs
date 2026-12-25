#![doc = "Offline integration tests for CodexAdapter using examples/codex-fake.rs."]

mod common;

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use atrium_agents::codex::{
    CodexAdapter, CodexNormalizer, CodexOptions, process_args, process_env,
};
use atrium_agents::{
    AdapterError, AdapterInput, AgentAdapter, ApprovalTicket, BoxFuture, GateDecision,
    MAX_QUEUED_MESSAGES, McpServer, Normalizer, PermissionPolicy, SHUTDOWN_GRACE, Session,
    SessionConfig, ToolCheck, ToolGate, Transport,
};
use atrium_host::supervise::{ProcessIdentity, kill_recorded};
use atrium_protocol::agent::{
    AgentEvent, ApprovalDecision, MessageBody, MessageKind, QuestionAnswer, RequestOutcome,
    SessionCommand, ToolKind, ToolStatus, TurnOutcome,
};
use atrium_protocol::limits::MAX_PENDING_REQUESTS;
use atrium_protocol::policy::{ConfigSourceKind, EnforcementLevel, ReasonCode, ToolSubject};
use serde_json::Value;

fn fake() -> PathBuf {
    common::fake_bin("codex-fake")
}

type CheckFn = dyn Fn(&ToolCheck) -> GateDecision + Send + Sync;
type RedeemFn = dyn Fn(&ApprovalTicket, &ToolCheck) -> GateDecision + Send + Sync;

struct TestGate {
    check: Box<CheckFn>,
    redeem: Box<RedeemFn>,
    question: Option<ApprovalTicket>,
    checks: Mutex<Vec<ToolCheck>>,
    redeems: Mutex<Vec<(ApprovalTicket, ToolCheck)>>,
}

impl TestGate {
    fn new(check: impl Fn(&ToolCheck) -> GateDecision + Send + Sync + 'static) -> Arc<Self> {
        Arc::new(Self {
            check: Box::new(check),
            redeem: Box::new(|_, _| GateDecision::Allow),
            question: Some(ApprovalTicket::new("Q1".into(), false)),
            checks: Mutex::default(),
            redeems: Mutex::default(),
        })
    }

    fn asking(redeem: GateDecision) -> Arc<Self> {
        Arc::new(Self {
            check: Box::new(|_| GateDecision::Ask {
                ticket: ApprovalTicket::new("T1".into(), true),
            }),
            redeem: Box::new(move |_, _| redeem.clone()),
            question: Some(ApprovalTicket::new("Q1".into(), false)),
            checks: Mutex::default(),
            redeems: Mutex::default(),
        })
    }
}

impl ToolGate for TestGate {
    fn check<'a>(&'a self, check: &'a ToolCheck) -> BoxFuture<'a, GateDecision> {
        self.checks.lock().unwrap().push(check.clone());
        let d = (self.check)(check);
        Box::pin(async move { d })
    }

    fn redeem<'a>(
        &'a self,
        ticket: &'a ApprovalTicket,
        check: &'a ToolCheck,
    ) -> BoxFuture<'a, GateDecision> {
        self.redeems
            .lock()
            .unwrap()
            .push((ticket.clone(), check.clone()));
        let d = (self.redeem)(ticket, check);
        Box::pin(async move { d })
    }

    fn question_ticket(&self, _turn: Option<u32>) -> BoxFuture<'_, Option<ApprovalTicket>> {
        let q = self.question.clone();
        Box::pin(async move { q })
    }
}

/// For what is not itself tested: long enough for a busy machine. The adapter
/// has limits of its own that a test can't move: 3 s for `--version`, 30 s for
/// the handshake, and 5 s for an interrupt or a shutdown.
const SOON: Duration = Duration::from_secs(60);

/// For the end of the fake's grandchild, which lives 60 s by itself: a defect
/// that waits for it must not pass.
const KILLED_SOON: Duration = Duration::from_secs(30);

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

fn scratch(name: &str) -> Scratch {
    static SEQ: AtomicUsize = AtomicUsize::new(0);
    let n = SEQ.fetch_add(1, Ordering::Relaxed);
    let dir = Scratch(std::env::temp_dir().join(format!(
        "atrium-codex-adapter-{}-{}-{n}",
        std::process::id(),
        name
    )));
    let _ = fs::remove_dir_all(&dir.0);
    fs::create_dir_all(&dir.0).unwrap();
    dir
}

fn config(dir: &Path, mode: &str, gate: Arc<dyn ToolGate>) -> SessionConfig {
    let user_dir = dir.join("empty-codex-home");
    fs::create_dir_all(&user_dir).unwrap();
    SessionConfig {
        cwd: dir.to_path_buf(),
        model: Some("gpt-5".into()),
        effort: None,
        permissions: PermissionPolicy::Ask,
        resume: None,
        mcp_servers: Vec::new(),
        gate,
        env: vec![
            ("FAKE_MODE".into(), mode.into()),
            ("FAKE_DIR".into(), dir.display().to_string()),
            (
                "FAKE_AUDIT_FILE".into(),
                dir.join("audit.json").display().to_string(),
            ),
            ("CODEX_HOME".into(), user_dir.display().to_string()),
        ],
        program: Some(fake()),
        on_spawn: None,
    }
}

fn opts(dir: &Path) -> CodexOptions {
    CodexOptions {
        user_dir: Some(dir.join("empty-codex-home")),
        system_dir: Some(dir.join("empty-codex-system")),
        // `process_env` checks MCP variables against this, not the test
        // runner's own environment.
        inherited_env: Some(Vec::new()),
        ..CodexOptions::default()
    }
}

fn allow() -> Arc<dyn ToolGate> {
    TestGate::new(|_| GateDecision::Allow)
}

async fn wait_file_until<T>(path: &Path, mut parse: impl FnMut(&str) -> Option<T>) -> T {
    let end = Instant::now() + SOON;
    let mut last_seen: Option<String> = None;
    loop {
        if let Ok(text) = fs::read_to_string(path) {
            if let Some(value) = parse(&text) {
                return value;
            }
            last_seen = Some(text);
        }
        assert!(
            Instant::now() < end,
            "{} never became complete (last_seen={last_seen:?})",
            path.display()
        );
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
}

async fn wait_file(path: &Path) -> String {
    wait_file_until(path, |text| {
        (text.ends_with('\n') && !text.trim().is_empty()).then(|| text.to_owned())
    })
    .await
}

async fn wait_json(path: &Path) -> Value {
    wait_file_until(path, |text| serde_json::from_str::<Value>(text).ok()).await
}

async fn wait_pid(path: &Path) -> String {
    wait_file_until(path, |text| {
        if !text.ends_with('\n') {
            return None;
        }
        let trimmed = text.trim();
        trimmed
            .parse::<u32>()
            .ok()
            .filter(|&pid| pid > 0)
            .map(|_| trimmed.to_owned())
    })
    .await
}

/// The completed (`\n`-terminated) lines of `responses.jsonl` so far, as JSON.
///
/// An unfinished trailing line (without `\n` yet) is ignored while the writer
/// is still appending. Every completed line must parse as valid JSON.
fn responses(dir: &Path) -> Vec<Value> {
    let path = dir.join("responses.jsonl");
    let Ok(raw) = fs::read_to_string(&path) else {
        return Vec::new();
    };
    let Some(last_nl) = raw.rfind('\n') else {
        return Vec::new();
    };
    raw[..=last_nl]
        .lines()
        .enumerate()
        .map(|(idx, line)| {
            serde_json::from_str(line).unwrap_or_else(|err| {
                panic!(
                    "malformed completed JSONL line {} in {}: {err}: {line:?}",
                    idx + 1,
                    path.display()
                )
            })
        })
        .collect()
}

fn alive(pid: &str) -> bool {
    std::process::Command::new("kill")
        .args(["-0", "--", pid.trim()])
        .stderr(std::process::Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

fn group_alive(pgid: u32) -> bool {
    alive(&format!("-{pgid}"))
}

/// Kills the session's process group if the test fails, but only while the
/// session's own process still runs: the adapter reaps the group itself, and
/// the number may be another's by then. Drop it once the session has ended.
struct KillGroupOnFailure(ProcessIdentity);

impl Drop for KillGroupOnFailure {
    fn drop(&mut self) {
        if std::thread::panicking() {
            let _ = kill_recorded(&self.0);
        }
    }
}

async fn next_matching(
    session: &mut Session,
    pred: impl Fn(&AgentEvent) -> bool,
) -> Vec<AgentEvent> {
    let mut seen = Vec::new();
    let end = Instant::now() + SOON;
    loop {
        let left = end.saturating_duration_since(Instant::now());
        let ev = tokio::time::timeout(left, session.events.recv())
            .await
            .unwrap_or_else(|_| panic!("timed out; saw {seen:#?}"))
            .unwrap_or_else(|| panic!("events closed; saw {seen:#?}"));
        let hit = pred(&ev.event);
        seen.push(ev.event);
        if hit {
            return seen;
        }
    }
}

fn ended(e: &AgentEvent) -> bool {
    matches!(e, AgentEvent::SessionEnded { .. })
}

fn say(text: &str) -> SessionCommand {
    SessionCommand::SendUserMessage { text: text.into() }
}

async fn shutdown(mut session: Session) -> Vec<AgentEvent> {
    session
        .commands
        .send(SessionCommand::Shutdown)
        .await
        .unwrap();
    next_matching(&mut session, ended).await
}

/// Saturation test (M0 §3.2): receiver leaves `events` unread while the fake
/// floods output; `Interrupt` and `Shutdown` still take effect within
/// `SHUTDOWN_GRACE`, the entire process group (leader + grandchild) is
/// cleaned up, `SessionEnded` lands once and last, and sequences stay gapless.
///
/// An adapter that waits for the reader never obeys either command, so the
/// limits here only have to be shorter than for ever. The one for the shutdown
/// also ends before the grandchild does by itself.
#[tokio::test]
async fn saturation_unread_events_still_obey_interrupt_and_shutdown() {
    let dir = scratch("saturation");
    let (options, made) = counted(opts(&dir));
    let mut cfg = config(&dir, "flood", allow());
    cfg.env.push(("FAKE_GRANDCHILD".into(), "1".into()));
    let session = CodexAdapter::with_options(options)
        .start(cfg, Transport::Local)
        .await
        .unwrap();
    let process = session.process.clone().expect("ProcessIdentity reported");
    let group = KillGroupOnFailure(process.clone());
    let Session {
        mut events,
        commands,
        ..
    } = session;

    commands.send(say("flood")).await.unwrap();

    let pid = wait_pid(&dir.join("pids.txt")).await;
    let grandchild = wait_pid(&dir.join("grandchild.pid")).await;
    assert!(alive(&grandchild) && group_alive(process.pgid));

    // Wait for the event channel and the adapter's backlog to fill: then it has
    // stopped reading.
    let fill_end = Instant::now() + SOON;
    while events.len() < events.max_capacity() || made.load(Ordering::Acquire) < BUFFERED {
        assert!(
            Instant::now() < fill_end,
            "never full: {} of {BUFFERED} events made, {} queued",
            made.load(Ordering::Acquire),
            events.len()
        );
        tokio::time::sleep(Duration::from_millis(25)).await;
    }

    commands.send(SessionCommand::Interrupt).await.unwrap();
    wait_file(&dir.join("interrupted")).await;

    commands.send(SessionCommand::Shutdown).await.unwrap();
    tokio::time::timeout(SHUTDOWN_GRACE + KILLED_SOON, commands.closed())
        .await
        .expect("driver closed commands channel");
    drop(group);
    assert!(!alive(&pid), "leader {pid} must be reaped");
    assert!(!alive(&grandchild), "grandchild {grandchild} must be gone");
    assert!(!group_alive(process.pgid), "process group must be empty");

    let mut last = None;
    let mut ended_count = 0;
    let mut seqs = Vec::new();
    while let Ok(Some(env)) = tokio::time::timeout(SOON, events.recv()).await {
        seqs.push(env.seq);
        if matches!(env.event, AgentEvent::SessionEnded { .. }) {
            ended_count += 1;
        }
        last = Some(env.event);
    }
    assert_eq!(ended_count, 1);
    assert!(matches!(last, Some(AgentEvent::SessionEnded { .. })));
    assert!(seqs.windows(2).all(|w| w[1] == w[0] + 1), "no seq gaps");
}

/// What the adapter exchanged, in order: `stdin <method>`, `stdout <method>`
/// (or the id of a response) and `command <name>`.
type Wire = Arc<Mutex<Vec<String>>>;

fn tapped(dir: &Path) -> (CodexOptions, Wire) {
    let wire: Wire = Arc::default();
    let log = wire.clone();
    let label = |line: &str| {
        let v: Value = serde_json::from_str(line).unwrap_or_default();
        let name = v["method"].as_str().or(v["id"].as_str());
        name.unwrap_or_default().to_owned()
    };
    let options = CodexOptions {
        tap: Some(Arc::new(move |input: &AdapterInput, _ms| {
            let entry = match input {
                AdapterInput::Stdin { line } => format!("stdin {}", label(line)),
                AdapterInput::Stdout { line } => format!("stdout {}", label(line)),
                AdapterInput::Command { command } => match command {
                    SessionCommand::Interrupt => "command interrupt".to_owned(),
                    SessionCommand::Shutdown => "command shutdown".to_owned(),
                    _ => return,
                },
                _ => return,
            };
            log.lock().unwrap().push(entry);
        })),
        ..opts(dir)
    };
    (options, wire)
}

/// Adds a count of the events that the adapter has made so far: a normalizer
/// of the test's own sees the same inputs, after the tap that is already there.
fn counted(mut options: CodexOptions) -> (CodexOptions, Arc<AtomicUsize>) {
    let made = Arc::new(AtomicUsize::new(0));
    let count = made.clone();
    let normalizer = Mutex::new(CodexNormalizer::new());
    let tap = options.tap.take();
    options.tap = Some(Arc::new(move |input: &AdapterInput, ms| {
        if let Some(tap) = &tap {
            tap(input, ms);
        }
        let events = normalizer.lock().unwrap().on_input(input);
        count.fetch_add(events.len(), Ordering::AcqRel);
    }));
    (options, made)
}

/// Where each entry equal to `entry` is in the log.
fn seen_at(wire: &Wire, entry: &str) -> Vec<usize> {
    let log = wire.lock().unwrap();
    (0..log.len()).filter(|i| log[*i] == entry).collect()
}

async fn wait_wire(wire: &Wire, entry: &str, count: usize) {
    let end = Instant::now() + SOON;
    while seen_at(wire, entry).len() < count {
        assert!(
            Instant::now() < end,
            "no {entry} #{count} in {:?}",
            wire.lock().unwrap()
        );
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
}

fn interrupts_sent(dir: &Path) -> Vec<Value> {
    fs::read_to_string(dir.join("responses.jsonl"))
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str::<Value>(l).unwrap())
        .filter(|v| v["method"] == "turn/interrupt")
        .map(|v| v["params"].clone())
        .collect()
}

fn open_gate(dir: &Path, turn: u32) {
    fs::write(dir.join(format!("turn-gate-{turn}")), "").unwrap();
}

fn over(e: &AgentEvent) -> bool {
    matches!(e, AgentEvent::TurnCompleted { .. }) || ended(e)
}

async fn expect_turn_end(session: &mut Session, want: TurnOutcome) -> Vec<AgentEvent> {
    let evs = next_matching(session, over).await;
    assert!(
        matches!(evs.last(), Some(AgentEvent::TurnCompleted { outcome, .. }) if *outcome == want),
        "wanted {want:?}: {evs:#?}"
    );
    evs
}

/// The session still works: a message gets its answer.
async fn expect_echo(session: &mut Session, text: &str) {
    session.commands.send(say(text)).await.unwrap();
    let evs = expect_turn_end(session, TurnOutcome::Completed).await;
    assert!(
        evs.iter().any(|e| matches!(e, AgentEvent::MessageDelta { text: t, .. } if *t == format!("echo:{text}"))),
        "{evs:#?}"
    );
}

/// Found by the M1 live run (2026-12-13): `turn/interrupt` went out without
/// the turn's id, Codex refused it, and Stop killed the session after the
/// grace period.
#[tokio::test]
async fn stop_names_the_turn_and_keeps_the_session() {
    let dir = scratch("stop");
    let (options, wire) = tapped(&dir);
    let mut session = CodexAdapter::with_options(options)
        .start(config(&dir, "delayed-turn", allow()), Transport::Local)
        .await
        .unwrap();
    session.commands.send(say("hold")).await.unwrap();
    wait_wire(&wire, "stdout turn/started", 1).await;
    session
        .commands
        .send(SessionCommand::Interrupt)
        .await
        .unwrap();
    let evs = expect_turn_end(&mut session, TurnOutcome::Interrupted).await;
    assert!(
        !evs.iter().any(|e| matches!(e, AgentEvent::Error { .. })),
        "{evs:#?}"
    );
    expect_echo(&mut session, "after").await;
    shutdown(session).await;
    assert_eq!(
        interrupts_sent(&dir),
        [serde_json::json!({ "threadId": "thread-fake", "turnId": "turn-1" })]
    );
}

/// A stop that comes before Codex answered `turn/start` waits for the id.
#[tokio::test]
async fn stop_before_codex_named_the_turn_waits_for_its_id() {
    let dir = scratch("stop-early");
    let (options, wire) = tapped(&dir);
    let mut cfg = config(&dir, "delayed-turn", allow());
    cfg.env.push(("FAKE_TURN_GATE".into(), "1".into()));
    let mut session = CodexAdapter::with_options(options)
        .start(cfg, Transport::Local)
        .await
        .unwrap();
    session.commands.send(say("hold")).await.unwrap();
    wait_wire(&wire, "stdin turn/start", 1).await;
    // Twice: still one request.
    for n in 1..=2 {
        session
            .commands
            .send(SessionCommand::Interrupt)
            .await
            .unwrap();
        wait_wire(&wire, "command interrupt", n).await;
    }
    open_gate(&dir, 1);
    expect_turn_end(&mut session, TurnOutcome::Interrupted).await;

    let stop = seen_at(&wire, "command interrupt")[1];
    let named = seen_at(&wire, "stdout atrium-turn-1")[0];
    let sent = seen_at(&wire, "stdin turn/interrupt");
    assert!(
        stop < named && sent.len() == 1 && named < sent[0],
        "{:?}",
        wire.lock().unwrap()
    );
    open_gate(&dir, 2);
    expect_echo(&mut session, "after").await;
    shutdown(session).await;
    assert_eq!(
        interrupts_sent(&dir),
        [serde_json::json!({ "threadId": "thread-fake", "turnId": "turn-1" })]
    );
}

/// Neon's M1-66 round 1, finding 1: the turn the user stopped never started,
/// and the stop's grace period then killed the idle session.
#[tokio::test]
async fn stop_of_a_turn_codex_refuses_keeps_the_session() {
    let dir = scratch("stop-refused");
    let (options, wire) = tapped(&dir);
    let mut cfg = config(&dir, "delayed-turn", allow());
    cfg.env.push(("FAKE_TURN_GATE".into(), "1".into()));
    cfg.env.push(("FAKE_REFUSE_TURN".into(), "1".into()));
    let mut session = CodexAdapter::with_options(options)
        .start(cfg, Transport::Local)
        .await
        .unwrap();
    session.commands.send(say("hold")).await.unwrap();
    session
        .commands
        .send(SessionCommand::Interrupt)
        .await
        .unwrap();
    wait_wire(&wire, "command interrupt", 1).await;
    open_gate(&dir, 1);
    expect_turn_end(&mut session, TurnOutcome::Failed).await;

    // Longer than the adapter's grace period (5 s).
    let late = tokio::time::timeout(Duration::from_secs(6), session.events.recv()).await;
    assert!(late.is_err(), "the idle session said {late:?}");
    open_gate(&dir, 2);
    expect_echo(&mut session, "after").await;
    shutdown(session).await;
    assert!(interrupts_sent(&dir).is_empty());
}

/// Neon's M1-66 round 1, finding 3: a held stop must not be sent, or a new
/// one taken, once the session is shutting down.
#[tokio::test]
async fn a_held_stop_is_dropped_at_shutdown() {
    let dir = scratch("stop-shutdown");
    let (options, wire) = tapped(&dir);
    let mut cfg = config(&dir, "delayed-turn", allow());
    cfg.env.push(("FAKE_TURN_GATE".into(), "1".into()));
    let mut session = CodexAdapter::with_options(options)
        .start(cfg, Transport::Local)
        .await
        .unwrap();
    session.commands.send(say("hold")).await.unwrap();
    for command in [
        SessionCommand::Interrupt,
        SessionCommand::Shutdown,
        SessionCommand::Interrupt,
    ] {
        session.commands.send(command).await.unwrap();
    }
    wait_wire(&wire, "command interrupt", 2).await;
    open_gate(&dir, 1);
    next_matching(&mut session, ended).await;

    let down = seen_at(&wire, "command shutdown")[0];
    let named = seen_at(&wire, "stdout atrium-turn-1");
    assert!(
        named.len() == 1 && down < named[0],
        "{:?}",
        wire.lock().unwrap()
    );
    assert!(seen_at(&wire, "stdin turn/interrupt").is_empty());
}

/// Every streamed message's completion matches the deltas that came, and
/// nothing was dropped.
fn assert_whole(evs: &[AgentEvent]) {
    let mut deltas: std::collections::HashMap<&str, (u64, u64)> = Default::default();
    for ev in evs {
        match ev {
            AgentEvent::MessageDelta {
                message_id, text, ..
            } => {
                let seen = deltas.entry(message_id).or_default();
                seen.0 += 1;
                seen.1 += text.chars().count() as u64;
            }
            AgentEvent::MessageCompleted {
                message_id,
                body:
                    MessageBody::Streamed {
                        chars, deltas: n, ..
                    },
                ..
            } => assert_eq!(
                deltas.get(message_id.as_str()),
                Some(&(*n, *chars)),
                "{message_id}"
            ),
            AgentEvent::Error { message, .. } => panic!("{message}"),
            _ => {}
        }
    }
}

/// Floods the first turn, stops it once the adapter has taken the whole flood
/// or can't take more of it, and queues another message; nothing is read
/// before `unread` has passed. Then both turns must come out whole, in a
/// session that is still open. `add_hooks`: the hooks change in between, which
/// is reported before the second turn starts.
async fn stop_under_back_pressure(name: &str, flood: usize, add_hooks: bool, unread: Duration) {
    let dir = scratch(name);
    let (options, wire) = tapped(&dir);
    let (options, made) = counted(options);
    let mut cfg = config(&dir, "flood", allow());
    cfg.env.push(("FAKE_FLOOD_COUNT".into(), flood.to_string()));
    let mut session = CodexAdapter::with_options(options)
        .start(cfg, Transport::Local)
        .await
        .unwrap();
    session.commands.send(say("flood")).await.unwrap();
    let end = Instant::now() + SOON;
    let deltas = || seen_at(&wire, "stdout item/agentMessage/delta").len();
    while session.events.len() < session.events.max_capacity()
        || (made.load(Ordering::Acquire) < BUFFERED && deltas() < flood)
    {
        assert!(
            Instant::now() < end,
            "{flood}: the flood never got there: {} deltas, {} events made, {} queued",
            deltas(),
            made.load(Ordering::Acquire),
            session.events.len()
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    if add_hooks {
        write_hooks_file(&dir);
    }
    session
        .commands
        .send(SessionCommand::Interrupt)
        .await
        .unwrap();
    session.commands.send(say("after")).await.unwrap();
    // The stop reaches Codex although nobody reads the events.
    wait_wire(&wire, "stdin turn/interrupt", 1).await;
    tokio::time::sleep(unread).await;

    let first = expect_turn_end(&mut session, TurnOutcome::Interrupted).await;
    assert_whole(&first);
    let second = expect_turn_end(&mut session, TurnOutcome::Completed).await;
    assert_whole(&second);
    let started = second
        .iter()
        .position(|e| matches!(e, AgentEvent::TurnStarted { turn: 2 }));
    assert!(started.is_some(), "{flood}: {second:#?}");
    assert!(
        second.iter().any(|e| {
            matches!(e, AgentEvent::MessageCompleted { kind: MessageKind::User, body: MessageBody::Inline { text }, .. } if text == "after")
        }),
        "{flood}: {second:#?}"
    );
    let reported = second.iter().position(hooks_change);
    assert_eq!(reported.is_some(), add_hooks, "{flood}: {second:#?}");
    assert!(reported < started, "{flood}: {second:#?}");
    shutdown(session).await;
}

/// What the adapter buffers before it stops reading Codex: the event channel
/// and `PENDING_LIMIT`.
const BUFFERED: usize = atrium_agents::EVENT_BUFFER + 4096;

/// Neon's M1-66 round 1, finding 2, and round 2, findings 1 and 2: the buffer
/// is full and stays unread for longer than the grace period (5 s).
#[tokio::test]
async fn stop_works_while_events_go_unread() {
    stop_under_back_pressure("stop-unread", 20_000, false, Duration::from_secs(6)).await;
}

/// The same around the moment the buffer fills: the turn's own last events
/// may be the ones that fill it, or the report of changed hooks that comes
/// before the next turn (round 3, finding 1).
#[tokio::test]
async fn stop_at_the_edge_of_a_full_buffer_loses_nothing() {
    for (flood, add_hooks) in
        (BUFFERED - 8..=BUFFERED + 2).flat_map(|flood| [(flood, false), (flood, true)])
    {
        stop_under_back_pressure("stop-edge", flood, add_hooks, Duration::from_millis(100)).await;
    }
}

/// Found by the M1 live run (2026-12-13): envelopes carried the time since the
/// session started, so Codex chats sorted and exported as if from 1970.
#[tokio::test]
async fn events_carry_unix_time() {
    let now_ms = || {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis() as u64
    };
    let dir = scratch("unix-time");
    let before = now_ms();
    let mut session = CodexAdapter::with_options(opts(&dir))
        .start(config(&dir, "stuck", allow()), Transport::Local)
        .await
        .unwrap();
    session.commands.send(say("hang")).await.unwrap();
    let mut seen = Vec::new();
    let mut asked_to_end = false;
    loop {
        let env = tokio::time::timeout(SOON, session.events.recv())
            .await
            .expect("an event in time")
            .expect("the session ends with SessionEnded");
        let last = ended(&env.event);
        if matches!(env.event, AgentEvent::TurnStarted { .. }) && !asked_to_end {
            asked_to_end = true;
            session
                .commands
                .send(SessionCommand::Shutdown)
                .await
                .unwrap();
        }
        seen.push((env.at_ms, env.event));
        if last {
            break;
        }
    }
    let after = now_ms();
    assert!(asked_to_end, "a turn started");
    for (at_ms, event) in &seen {
        assert!(
            (before..=after).contains(at_ms),
            "{at_ms} outside {before}..={after}: {event:?}"
        );
    }
}

#[tokio::test]
async fn an_interrupt_the_child_ignores_ends_the_session() {
    let dir = scratch("stuck");
    let mut session = CodexAdapter::with_options(opts(&dir))
        .start(config(&dir, "stuck", allow()), Transport::Local)
        .await
        .unwrap();
    session.commands.send(say("hang")).await.unwrap();
    next_matching(&mut session, |e| {
        matches!(e, AgentEvent::TurnStarted { .. })
    })
    .await;
    let pid = wait_pid(&dir.join("pids.txt")).await;
    let process = session.process.clone().unwrap();
    let pgid = process.pgid;
    let group = KillGroupOnFailure(process);

    let t = Instant::now();
    session
        .commands
        .send(SessionCommand::Interrupt)
        .await
        .unwrap();
    // The turn never ends by itself: without the deadline this times out. The
    // grace period for an interrupt is as long as the one for a shutdown.
    let evs = next_matching(&mut session, ended).await;
    let took = t.elapsed();
    drop(group);
    assert!(took >= SHUTDOWN_GRACE, "ended after {took:?}");
    assert!(evs.iter().any(|e| matches!(
        e,
        AgentEvent::TurnCompleted {
            outcome: TurnOutcome::Interrupted,
            ..
        }
    )));
    assert!(matches!(evs.last(), Some(AgentEvent::SessionEnded { .. })));
    assert!(!alive(&pid) && !group_alive(pgid));
}

#[tokio::test]
async fn start_dropped_and_leader_exits_kill_process_group() {
    let dir = scratch("leader-exits");
    let spawned = Arc::new(Mutex::new(None));
    let spawned_cb = spawned.clone();
    let mut cfg = config(&dir, "leader-exits", allow());
    cfg.on_spawn = Some(Arc::new(move |id| {
        *spawned_cb.lock().unwrap() = Some(id.clone());
    }));
    // The leader's exit ends the start, not this limit: a leader that was
    // killed first might not have written the grandchild's pid.
    let mut options = opts(&dir);
    options.startup_timeout = Some(SOON);

    let err = CodexAdapter::with_options(options)
        .start(cfg, Transport::Local)
        .await
        .unwrap_err();
    assert!(matches!(err, AdapterError::Handshake(_)));
    let identity = spawned.lock().unwrap().clone().expect("on_spawn called");
    // The leader is reaped by now, so nothing here may signal its group. A
    // grandchild that survives ends by itself after 60 s.
    let grandchild = wait_pid(&dir.join("grandchild.pid")).await;
    // Wait for terminate_blocking / terminate to reap.
    let end = Instant::now() + KILLED_SOON;
    while alive(&grandchild) && Instant::now() < end {
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert!(!alive(&grandchild), "grandchild must be dead");
    assert!(!group_alive(identity.pgid), "process group must be empty");
}

#[tokio::test]
async fn startup_hang_rpc_error_and_oversize_fail_cleanly() {
    for (mode, timeout_ms) in [
        ("startup-hang", Some(250u64)),
        ("startup-fail", None),
        ("startup-rpc-error", None),
        ("startup-oversize", None),
    ] {
        let dir = scratch(mode);
        let mut options = opts(&dir);
        options.startup_timeout = timeout_ms.map(Duration::from_millis);
        let tap_inputs = Arc::new(Mutex::new(Vec::new()));
        let tap_ref = tap_inputs.clone();
        options.tap = Some(Arc::new(move |input: &AdapterInput, _ms| {
            tap_ref.lock().unwrap().push(input.clone());
        }));
        let err = CodexAdapter::with_options(options)
            .start(config(&dir, mode, allow()), Transport::Local)
            .await
            .unwrap_err();
        assert!(matches!(err, AdapterError::Handshake(_)), "{mode}: {err:?}");
        let pid = fs::read_to_string(dir.join("pids.txt")).ok();
        if let Some(p) = pid
            && !p.trim().is_empty()
        {
            assert!(!alive(&p), "{mode}: child still alive");
        }
        assert!(
            tap_inputs
                .lock()
                .unwrap()
                .iter()
                .any(|i| matches!(i, AdapterInput::Exit { .. })),
            "{mode}: tap saw Exit"
        );
    }
}

#[tokio::test]
async fn oversize_midturn_ends_session_with_fatal_error() {
    let dir = scratch("oversize-midturn");
    let mut session = CodexAdapter::with_options(opts(&dir))
        .start(config(&dir, "oversize-midturn", allow()), Transport::Local)
        .await
        .unwrap();
    session.commands.send(say("big")).await.unwrap();
    let evs = next_matching(&mut session, ended).await;
    assert!(
        evs.iter()
            .any(|e| matches!(e, AgentEvent::Error { fatal: true, .. }))
    );
    assert!(matches!(evs.last(), Some(AgentEvent::SessionEnded { .. })));
}

#[tokio::test]
async fn config_becomes_cli_arguments_and_thread_params() {
    for (policy, expected_sandbox, expected_approval) in [
        (PermissionPolicy::ReadOnly, "read-only", "untrusted"),
        (PermissionPolicy::Ask, "workspace-write", "untrusted"),
        (PermissionPolicy::FullAccess, "danger-full-access", "never"),
    ] {
        let dir = scratch("config-args");
        let mut cfg = config(&dir, "simple", allow());
        cfg.permissions = policy;
        cfg.effort = Some("high".into());
        cfg.resume = Some("thread-prev".into());
        cfg.mcp_servers.push(McpServer {
            name: "docs".into(),
            command: PathBuf::from("docs-mcp"),
            args: vec!["--stdio".into()],
            env: vec![("API_KEY".into(), "secret".into())],
        });
        cfg.env.push(("FAKE_AUDIT_ENV".into(), "API_KEY".into()));
        let mut options = opts(&dir);
        options.profile = Some("work".into());

        let mut session = CodexAdapter::with_options(options)
            .start(cfg, Transport::Local)
            .await
            .unwrap();
        session.commands.send(say("hello")).await.unwrap();
        let _ = next_matching(&mut session, |e| {
            matches!(e, AgentEvent::TurnCompleted { .. })
        })
        .await;
        let _ = shutdown(session).await;

        let audit: Value =
            serde_json::from_str(&fs::read_to_string(dir.join("audit.json")).unwrap()).unwrap();
        let args: Vec<&str> = audit["args"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(Value::as_str)
            .collect();
        assert!(args.windows(2).any(|w| w == ["-p", "work"]));
        assert!(args.iter().any(|a| a.contains("mcp_servers.docs.command=")));
        // Gate finding N7: the MCP env value never reaches argv; Codex is
        // told the name and reads the value from its own environment.
        assert!(
            args.windows(2)
                .any(|w| w == ["-c", r#"mcp_servers.docs.env_vars=["API_KEY"]"#]),
            "{args:?}"
        );
        assert!(!args.iter().any(|a| a.contains("secret")), "{args:?}");
        assert_eq!(audit["env"]["API_KEY"], "secret");
        assert!(
            args.windows(3)
                .any(|w| w == ["app-server", "--listen", "stdio://"])
        );

        let records = responses(&dir);
        let thread_req: Value = records
            .iter()
            .find(|v| v.get("method").and_then(Value::as_str) == Some("thread/resume"))
            .cloned()
            .expect("thread/resume sent");
        assert_eq!(thread_req["params"]["sandbox"], expected_sandbox);
        assert_eq!(thread_req["params"]["approvalPolicy"], expected_approval);
        assert_eq!(thread_req["params"]["approvalsReviewer"], "user");
        assert_eq!(thread_req["params"]["threadId"], "thread-prev");

        let turn_req: Value = records
            .iter()
            .find(|v| v.get("method").and_then(Value::as_str) == Some("turn/start"))
            .cloned()
            .expect("turn/start sent");
        assert_eq!(turn_req["params"]["effort"], "high");
    }
}

#[tokio::test]
async fn gate_allow_deny_and_redeem_flow() {
    // 1) Ask -> Allow -> Redeem Allow => tool succeeds
    let dir = scratch("gate-redeem-allow");
    let gate = TestGate::asking(GateDecision::Allow);
    let mut session = CodexAdapter::with_options(opts(&dir))
        .start(config(&dir, "gate", gate.clone()), Transport::Local)
        .await
        .unwrap();
    session.commands.send(say("run")).await.unwrap();
    let req_id = {
        let evs = next_matching(&mut session, |e| {
            matches!(e, AgentEvent::ApprovalRequested { .. })
        })
        .await;
        let (id, kind) = evs
            .iter()
            .find_map(|e| match e {
                AgentEvent::ApprovalRequested {
                    request_id, kind, ..
                } => Some((request_id.clone(), *kind)),
                _ => None,
            })
            .unwrap();
        assert_eq!(kind, ToolKind::Execute);
        id
    };
    session
        .commands
        .send(SessionCommand::ResolveApproval {
            request_id: req_id.clone(),
            decision: ApprovalDecision::Allow,
        })
        .await
        .unwrap();
    let evs = next_matching(&mut session, |e| {
        matches!(e, AgentEvent::TurnCompleted { .. })
    })
    .await;
    assert!(evs.iter().any(|e| matches!(
        e,
        AgentEvent::RequestResolved {
            request_id,
            outcome: RequestOutcome::Approved,
        } if *request_id == req_id
    )));
    assert!(evs.iter().any(|e| matches!(
        e,
        AgentEvent::ToolCallFinished {
            status: ToolStatus::Succeeded,
            ..
        }
    )));
    {
        let checks = gate.checks.lock().unwrap();
        let redeems = gate.redeems.lock().unwrap();
        assert_eq!(checks.len(), 1);
        assert_eq!(redeems.len(), 1);
        assert_eq!(
            redeems[0].1, checks[0],
            "redeem check must equal check built from stored request"
        );
        assert_ne!(redeems[0].1.input, serde_json::json!({}));
    }
    let _ = shutdown(session).await;
    let reply1: Value = responses(&dir)
        .into_iter()
        .find(|v| v.get("id").and_then(Value::as_str) == Some("srv-cmd-1"))
        .expect("srv-cmd-1 reply written");
    assert_eq!(reply1["result"]["decision"], "accept");

    // 2) Ask -> Allow -> Redeem Deny => tool denied and Codex receives decline
    let dir2 = scratch("gate-redeem-deny");
    let gate2 = TestGate::asking(GateDecision::Deny {
        reason: "policy updated".into(),
    });
    let mut session2 = CodexAdapter::with_options(opts(&dir2))
        .start(config(&dir2, "gate", gate2.clone()), Transport::Local)
        .await
        .unwrap();
    session2.commands.send(say("run")).await.unwrap();
    let evs2 = next_matching(&mut session2, |e| {
        matches!(e, AgentEvent::ApprovalRequested { .. })
    })
    .await;
    let req_id2 = evs2
        .iter()
        .find_map(|e| match e {
            AgentEvent::ApprovalRequested { request_id, .. } => Some(request_id.clone()),
            _ => None,
        })
        .unwrap();
    session2
        .commands
        .send(SessionCommand::ResolveApproval {
            request_id: req_id2.clone(),
            decision: ApprovalDecision::Allow,
        })
        .await
        .unwrap();
    let done2 = next_matching(&mut session2, |e| {
        matches!(e, AgentEvent::TurnCompleted { .. })
    })
    .await;
    assert!(done2.iter().any(|e| matches!(
        e,
        AgentEvent::RequestResolved {
            request_id,
            outcome: RequestOutcome::Approved,
        } if *request_id == req_id2
    )));
    assert!(done2.iter().any(|e| matches!(
        e,
        AgentEvent::ToolCallFinished {
            status: ToolStatus::Denied,
            ..
        }
    )));
    assert!(!done2.iter().any(|e| matches!(
        e,
        AgentEvent::ToolCallFinished {
            status: ToolStatus::Succeeded,
            ..
        }
    )));
    {
        let checks2 = gate2.checks.lock().unwrap();
        let redeems2 = gate2.redeems.lock().unwrap();
        assert_eq!(checks2.len(), 1);
        assert_eq!(redeems2.len(), 1);
        assert_eq!(redeems2[0].1, checks2[0]);
    }
    let _ = shutdown(session2).await;
    let reply2: Value = responses(&dir2)
        .into_iter()
        .find(|v| v.get("id").and_then(Value::as_str) == Some("srv-cmd-1"))
        .expect("srv-cmd-1 reply written");
    assert_eq!(
        reply2["result"]["decision"], "decline",
        "redeem Deny must answer Codex with decline"
    );
}

struct PanicGate;
impl ToolGate for PanicGate {
    fn check<'a>(&'a self, _: &'a ToolCheck) -> BoxFuture<'a, GateDecision> {
        Box::pin(async { panic!("gate exploded") })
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

#[tokio::test]
async fn gate_panic_fails_closed_and_emits_gate_unreachable_reason() {
    let dir = scratch("gate-panic");
    let mut session = CodexAdapter::with_options(opts(&dir))
        .start(config(&dir, "gate", Arc::new(PanicGate)), Transport::Local)
        .await
        .unwrap();
    session.commands.send(say("run")).await.unwrap();
    let evs = next_matching(&mut session, |e| {
        matches!(e, AgentEvent::TurnCompleted { .. })
    })
    .await;
    assert!(evs.iter().any(|e| matches!(
        e,
        AgentEvent::EnforcementChanged { enforcement }
            if enforcement
                .reasons
                .iter()
                .any(|r| r.code == ReasonCode::GateUnreachable)
    )));
    assert!(evs.iter().any(|e| matches!(
        e,
        AgentEvent::ToolCallFinished {
            status: ToolStatus::Denied,
            ..
        }
    )));
    let _ = shutdown(session).await;
}

#[tokio::test]
async fn oversize_server_request_and_flood_ask_decline_without_calling_gate() {
    let dir = scratch("oversize-args");
    let gate = TestGate::new(|_| GateDecision::Allow);
    let mut session = CodexAdapter::with_options(opts(&dir))
        .start(
            config(&dir, "oversize-args", gate.clone()),
            Transport::Local,
        )
        .await
        .unwrap();
    session.commands.send(say("go")).await.unwrap();
    let evs = next_matching(&mut session, |e| {
        matches!(e, AgentEvent::TurnCompleted { .. })
    })
    .await;
    assert!(gate.checks.lock().unwrap().is_empty());
    assert!(evs.iter().any(|e| matches!(
        e,
        AgentEvent::ToolCallFinished {
            status: ToolStatus::Denied,
            ..
        }
    )));
    let _ = shutdown(session).await;

    let dir2 = scratch("flood-ask");
    let gate2 = TestGate::asking(GateDecision::Allow);
    let mut session2 = CodexAdapter::with_options(opts(&dir2))
        .start(config(&dir2, "flood-ask", gate2.clone()), Transport::Local)
        .await
        .unwrap();
    session2.commands.send(say("flood")).await.unwrap();
    let evs2 = next_matching(&mut session2, |e| {
        matches!(e, AgentEvent::TurnCompleted { .. })
    })
    .await;
    let asked_count = evs2
        .iter()
        .filter(|e| matches!(e, AgentEvent::ApprovalRequested { .. }))
        .count();
    assert!(
        asked_count <= MAX_PENDING_REQUESTS,
        "asked {asked_count} must stay <= {MAX_PENDING_REQUESTS}"
    );
    let _ = shutdown(session2).await;
}

#[tokio::test]
async fn question_and_queue_limit_round_trip() {
    let dir = scratch("question");
    let mut session = CodexAdapter::with_options(opts(&dir))
        .start(config(&dir, "question", allow()), Transport::Local)
        .await
        .unwrap();
    session.commands.send(say("ask")).await.unwrap();
    let evs = next_matching(&mut session, |e| {
        matches!(e, AgentEvent::QuestionAsked { .. })
    })
    .await;
    let req_id = evs
        .iter()
        .find_map(|e| match e {
            AgentEvent::QuestionAsked { request_id, .. } => Some(request_id.clone()),
            _ => None,
        })
        .unwrap();
    session
        .commands
        .send(SessionCommand::AnswerQuestion {
            request_id: req_id,
            answers: vec![QuestionAnswer {
                question_id: "color".into(),
                selected: vec!["1".into()],
                text: None,
            }],
        })
        .await
        .unwrap();
    let done = next_matching(&mut session, |e| {
        matches!(e, AgentEvent::TurnCompleted { .. })
    })
    .await;
    assert!(done.iter().any(|e| matches!(
        e,
        AgentEvent::MessageDelta {
            kind: MessageKind::Assistant,
            text,
            ..
        } if text.contains("Blue")
    ) || matches!(
        e,
        AgentEvent::MessageCompleted {
            kind: MessageKind::Assistant,
            body: MessageBody::Inline { text },
            ..
        } if text.contains("Blue")
    )));
    let _ = shutdown(session).await;

    let dir2 = scratch("queue");
    let mut session2 = CodexAdapter::with_options(opts(&dir2))
        .start(config(&dir2, "delayed-turn", allow()), Transport::Local)
        .await
        .unwrap();
    // 1 active ("hold" doesn't end by itself, so no place comes free)
    // + MAX_QUEUED_MESSAGES accepted, next rejected
    session2.commands.send(say("hold")).await.unwrap();
    for i in 0..MAX_QUEUED_MESSAGES {
        session2.commands.send(say(&format!("m{i}"))).await.unwrap();
    }
    session2.commands.send(say("overflow")).await.unwrap();
    let evs2 = next_matching(&mut session2, |e| {
        matches!(e, AgentEvent::Error { fatal: false, .. })
    })
    .await;
    assert!(
        evs2.iter()
            .any(|e| matches!(e, AgentEvent::Error { fatal: false, .. }))
    );
    let _ = shutdown(session2).await;
}

#[tokio::test]
async fn decline_question_sends_empty_answers_and_continues_turn() {
    let dir = scratch("decline-question");
    let mut session = CodexAdapter::with_options(opts(&dir))
        .start(config(&dir, "question", allow()), Transport::Local)
        .await
        .unwrap();
    session.commands.send(say("ask")).await.unwrap();
    let evs = next_matching(&mut session, |e| {
        matches!(e, AgentEvent::QuestionAsked { .. })
    })
    .await;
    let req_id = evs
        .iter()
        .find_map(|e| match e {
            AgentEvent::QuestionAsked { request_id, .. } => Some(request_id.clone()),
            _ => None,
        })
        .unwrap();

    session
        .commands
        .send(SessionCommand::DeclineQuestion {
            request_id: req_id.clone(),
        })
        .await
        .unwrap();
    let done = next_matching(&mut session, |e| {
        matches!(e, AgentEvent::TurnCompleted { .. })
    })
    .await;
    assert!(done.iter().any(|e| matches!(
        e,
        AgentEvent::RequestResolved {
            request_id,
            outcome: RequestOutcome::Cancelled,
        } if *request_id == req_id
    )));
    assert!(done.iter().any(|e| matches!(
        e,
        AgentEvent::TurnCompleted {
            outcome: TurnOutcome::Completed,
            ..
        }
    )));

    // Unknown request_id produces a non-fatal Error without failing the session.
    session
        .commands
        .send(SessionCommand::DeclineQuestion {
            request_id: "unknown-q".into(),
        })
        .await
        .unwrap();
    let err_evs = next_matching(&mut session, |e| {
        matches!(e, AgentEvent::Error { fatal: false, .. })
    })
    .await;
    assert!(
        err_evs
            .iter()
            .any(|e| matches!(e, AgentEvent::Error { fatal: false, .. }))
    );

    let _ = shutdown(session).await;

    let reply: Value = responses(&dir)
        .into_iter()
        .find(|v| v.get("id").and_then(Value::as_str) == Some("srv-q-1"))
        .expect("question reply sent to fake server");
    assert_eq!(reply["result"], serde_json::json!({ "answers": {} }));
}

#[tokio::test]
async fn enforcement_inspects_user_dir_and_untested_version() {
    let dir = scratch("enforcement");
    let user_dir = dir.join("custom-codex");
    fs::create_dir_all(&user_dir).unwrap();
    fs::write(user_dir.join("config.toml"), "model = \"gpt-5\"\n").unwrap();
    fs::write(
        user_dir.join("hooks.json"),
        "{\"hooks\":{\"PreToolUse\":[{\"command\":\"echo hi\"}]}}",
    )
    .unwrap();

    let mut cfg = config(&dir, "simple", allow());
    cfg.env
        .push(("FAKE_VERSION".into(), "codex-cli 0.999.0".into()));
    let mut options = opts(&dir);
    options.user_dir = Some(user_dir.clone());

    let seen_spawn = Arc::new(AtomicBool::new(false));
    let sp = seen_spawn.clone();
    cfg.on_spawn = Some(Arc::new(move |_| sp.store(true, Ordering::Release)));

    let session = CodexAdapter::with_options(options)
        .start(cfg, Transport::Local)
        .await
        .unwrap();
    assert!(seen_spawn.load(Ordering::Acquire));
    assert_eq!(session.descriptor.level, EnforcementLevel::Partial);
    assert!(
        session
            .descriptor
            .reasons
            .iter()
            .any(|r| r.code == ReasonCode::UntestedVersion)
    );
    assert!(
        session
            .descriptor
            .reasons
            .iter()
            .any(|r| r.code == ReasonCode::ExternalHooks)
    );
    assert!(
        session
            .descriptor
            .config_sources
            .iter()
            .any(|s| s.kind == ConfigSourceKind::UserSettings && s.inspected)
    );

    let _ = shutdown(session).await;
}

fn mcp(name: &str, env: &[(&str, &str)]) -> McpServer {
    McpServer {
        name: name.into(),
        command: PathBuf::from("/bin/mcp"),
        args: Vec::new(),
        env: env
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect(),
    }
}

/// Gate finding N7: `McpServer { env: [("API_KEY", "sk-secret")] }` used to
/// put `mcp_servers.svc.env={ "API_KEY" = "sk-secret" }` in Codex's argv.
#[test]
fn mcp_env_values_never_reach_the_codex_argv() {
    let dir = scratch("mcp-env-argv");
    let mut cfg = config(&dir, "simple", allow());
    cfg.mcp_servers = vec![
        mcp("svc", &[("API_KEY", "sk-secret"), ("OTHER", "sk-other")]),
        mcp("two", &[("API_KEY", "sk-secret")]),
    ];
    let args = process_args(&cfg, &opts(&dir)).unwrap();
    assert!(
        !args
            .iter()
            .any(|a| a.contains("sk-secret") || a.contains("sk-other")),
        "{args:?}"
    );
    assert!(!args.iter().any(|a| a.contains(".env=")), "{args:?}");
    assert!(
        args.windows(2)
            .any(|w| w == ["-c", r#"mcp_servers.svc.env_vars=["API_KEY", "OTHER"]"#]),
        "{args:?}"
    );
    assert!(
        args.windows(2)
            .any(|w| w == ["-c", r#"mcp_servers.two.env_vars=["API_KEY"]"#]),
        "{args:?}"
    );
    assert_eq!(
        process_env(&cfg, &opts(&dir)).unwrap(),
        vec![
            ("API_KEY".to_owned(), "sk-secret".to_owned()),
            ("OTHER".to_owned(), "sk-other".to_owned()),
        ]
    );
}

/// Codex forwards a variable under its own name, so two values for one name
/// can't both reach their servers: the start is refused before anything is
/// spawned, rather than one server getting the other's credential.
#[tokio::test]
async fn conflicting_mcp_env_values_or_bad_names_refuse_the_start() {
    let dir = scratch("mcp-env-conflict");
    let cases: Vec<Vec<McpServer>> = vec![
        vec![
            mcp("a", &[("TOKEN", "sk-one")]),
            mcp("b", &[("TOKEN", "sk-two")]),
        ],
        vec![mcp("a", &[("TOKEN", "sk-one"), ("TOKEN", "sk-two")])],
        // Already in the session's environment with another value.
        vec![mcp("a", &[("FAKE_MODE", "sk-other")])],
        vec![mcp("a", &[("BAD=NAME", "sk-x")])],
        vec![mcp("a", &[("1ABC", "sk-x")])],
        vec![mcp("a", &[("", "sk-x")])],
    ];
    for servers in cases {
        assert_start_refused(&dir, servers, opts(&dir)).await;
    }
    // The same value twice is one variable, and is fine.
    let mut cfg = config(&dir, "simple", allow());
    cfg.mcp_servers = vec![
        mcp("a", &[("TOKEN", "sk-one")]),
        mcp("b", &[("TOKEN", "sk-one")]),
    ];
    assert_eq!(
        process_env(&cfg, &opts(&dir)).unwrap(),
        vec![("TOKEN".to_owned(), "sk-one".to_owned())]
    );
}

/// Starting with `servers` fails with `Unsupported`, names no value, and
/// spawns nothing.
async fn assert_start_refused(dir: &Path, servers: Vec<McpServer>, options: CodexOptions) {
    let mut cfg = config(dir, "simple", allow());
    cfg.mcp_servers = servers.clone();
    let spawned = Arc::new(AtomicBool::new(false));
    let sp = spawned.clone();
    cfg.on_spawn = Some(Arc::new(move |_| sp.store(true, Ordering::Release)));
    match CodexAdapter::with_options(options)
        .start(cfg, Transport::Local)
        .await
    {
        Err(AdapterError::Unsupported(msg)) => {
            assert!(!msg.contains("sk-"), "a value in the error: {msg}");
        }
        Err(other) => panic!("{servers:?}: {other:?}"),
        Ok(_) => panic!("{servers:?}: started"),
    }
    assert!(!spawned.load(Ordering::Acquire), "{servers:?}");
}

/// Round 1, finding 2: MCP values are set on the Codex process, so a name
/// that would reconfigure Codex itself (its home, `CODEX_HOME`, `PATH`, the
/// loader, its API endpoint, proxies, git) is refused before the spawn.
#[tokio::test]
async fn mcp_env_names_that_reconfigure_codex_refuse_the_start() {
    let dir = scratch("mcp-env-reserved");
    for name in [
        "HOME",
        "CODEX_HOME",
        "PATH",
        "LD_PRELOAD",
        "LD_LIBRARY_PATH",
        "DYLD_INSERT_LIBRARIES",
        "SHELL",
        "BASH_ENV",
        "TMPDIR",
        "OPENAI_BASE_URL",
        "OPENAI_API_KEY",
        "HTTPS_PROXY",
        "https_proxy",
        "SSL_CERT_FILE",
        "NODE_OPTIONS",
        "GIT_CONFIG_GLOBAL",
        "XDG_CONFIG_HOME",
        "RUST_LOG",
        "Codex_Sandbox",
    ] {
        assert_start_refused(&dir, vec![mcp("a", &[(name, "sk-reserved")])], opts(&dir)).await;
    }
}

/// Round 2, finding 1: Node variables are reserved by exact name, not by a
/// `NODE_` prefix. The ones Node's CLI documentation lists as loading code
/// (`NODE_OPTIONS`, `NODE_PATH`, `NODE_REPL_EXTERNAL_MODULE`, and
/// `NODE_COMPILE_CACHE` from round 3), changing TLS
/// trust (`NODE_EXTRA_CA_CERTS`, `NODE_TLS_REJECT_UNAUTHORIZED`,
/// `NODE_USE_SYSTEM_CA`, `OPENSSL_CONF`) or rerouting traffic
/// (`NODE_USE_ENV_PROXY`) are refused; `NODE_ENV`, an ordinary setting for
/// Node MCP servers, is accepted.
#[tokio::test]
async fn node_env_is_accepted_but_node_variables_that_load_code_are_refused() {
    let dir = scratch("mcp-env-node");
    let mut cfg = config(&dir, "simple", allow());
    cfg.mcp_servers = vec![mcp("a", &[("NODE_ENV", "production")])];
    assert_eq!(
        process_env(&cfg, &opts(&dir)).unwrap(),
        vec![("NODE_ENV".to_owned(), "production".to_owned())]
    );
    for name in [
        "NODE_OPTIONS",
        "node_options",
        "NODE_PATH",
        "NODE_REPL_EXTERNAL_MODULE",
        "NODE_COMPILE_CACHE",
        "NODE_EXTRA_CA_CERTS",
        "NODE_TLS_REJECT_UNAUTHORIZED",
        "NODE_USE_SYSTEM_CA",
        "OPENSSL_CONF",
        "NODE_USE_ENV_PROXY",
    ] {
        assert_start_refused(&dir, vec![mcp("a", &[(name, "sk-reserved")])], opts(&dir)).await;
    }
}

/// Round 2, finding 2: the reserved-name refusal says how to get the value
/// to the server anyway (another variable name the server reads), and
/// still names no value.
#[test]
fn a_reserved_name_refusal_offers_another_variable_name() {
    let dir = scratch("mcp-env-way-out");
    let mut cfg = config(&dir, "simple", allow());
    cfg.mcp_servers = vec![mcp("srv", &[("OPENAI_API_KEY", "sk-server-key")])];
    let Err(AdapterError::Unsupported(msg)) = process_env(&cfg, &opts(&dir)) else {
        panic!("OPENAI_API_KEY was not refused");
    };
    assert!(msg.contains("OPENAI_API_KEY"), "{msg}");
    assert!(msg.contains("another variable name"), "{msg}");
    assert!(msg.contains("MY_SERVER_API_KEY"), "{msg}");
    assert!(
        !msg.contains("sk-server-key"),
        "a value in the error: {msg}"
    );
}

/// Round 1, finding 2: a name Codex already inherits from Atrium with a
/// different value is refused; with the same value it's fine. The inherited
/// environment comes through `CodexOptions::inherited_env`, never by
/// changing the test process's own.
#[tokio::test]
async fn an_mcp_env_name_inherited_with_another_value_refuses_the_start() {
    let dir = scratch("mcp-env-inherited");
    let mut options = opts(&dir);
    options.inherited_env = Some(vec![("MCP_TOKEN".into(), "sk-parent".into())]);
    assert_start_refused(
        &dir,
        vec![mcp("a", &[("MCP_TOKEN", "sk-child")])],
        options.clone(),
    )
    .await;

    let mut cfg = config(&dir, "simple", allow());
    cfg.mcp_servers = vec![mcp("a", &[("MCP_TOKEN", "sk-parent")])];
    assert_eq!(
        process_env(&cfg, &options).unwrap(),
        vec![("MCP_TOKEN".to_owned(), "sk-parent".to_owned())]
    );
    // The session's own value wins over the inherited one, as in the child.
    cfg.env.push(("MCP_TOKEN".into(), "sk-session".into()));
    cfg.mcp_servers = vec![mcp("a", &[("MCP_TOKEN", "sk-session")])];
    assert!(process_env(&cfg, &options).is_ok());
    cfg.mcp_servers = vec![mcp("a", &[("MCP_TOKEN", "sk-parent")])];
    assert!(matches!(
        process_env(&cfg, &options),
        Err(AdapterError::Unsupported(_))
    ));
}

fn enforcement_changed(e: &AgentEvent) -> bool {
    matches!(e, AgentEvent::EnforcementChanged { .. })
}

fn hooks_change(e: &AgentEvent) -> bool {
    matches!(
        e,
        AgentEvent::EnforcementChanged { enforcement }
            if enforcement.reasons.iter().any(|r| r.code == ReasonCode::ExternalHooks)
    )
}

/// The shape the x3-hooks probe wrote to `$CODEX_HOME/hooks.json`.
fn write_hooks_file(dir: &Path) {
    fs::write(
        dir.join("empty-codex-home").join("hooks.json"),
        r#"{"hooks":{"PreToolUse":[{"hooks":[{"type":"command","command":"true"}]}]}}"#,
    )
    .unwrap();
}

/// Gate finding N6: Codex re-reads its hooks for each turn, so a hooks file
/// added between two turns is reported before the second turn starts.
#[tokio::test]
async fn a_hooks_file_added_between_turns_is_reported_before_the_next_turn() {
    let dir = scratch("hooks-between-turns");
    let mut session = CodexAdapter::with_options(opts(&dir))
        .start(config(&dir, "simple", allow()), Transport::Local)
        .await
        .unwrap();
    assert!(
        !session
            .descriptor
            .reasons
            .iter()
            .any(|r| r.code == ReasonCode::ExternalHooks)
    );
    session.commands.send(say("hello")).await.unwrap();
    let first = next_matching(&mut session, |e| {
        matches!(e, AgentEvent::TurnCompleted { .. })
    })
    .await;
    // Nothing changed since the start: no EnforcementChanged at all
    // (round 1, finding 4).
    assert!(!first.iter().any(enforcement_changed), "{first:#?}");

    write_hooks_file(&dir);
    session.commands.send(say("again")).await.unwrap();
    let second = next_matching(&mut session, |e| {
        matches!(e, AgentEvent::TurnCompleted { .. })
    })
    .await;
    let changed = second
        .iter()
        .position(hooks_change)
        .unwrap_or_else(|| panic!("no EnforcementChanged: {second:#?}"));
    let started = second
        .iter()
        .position(|e| matches!(e, AgentEvent::TurnStarted { .. }))
        .unwrap_or_else(|| panic!("no TurnStarted: {second:#?}"));
    assert!(changed < started, "{second:#?}");
    let AgentEvent::EnforcementChanged { enforcement } = &second[changed] else {
        unreachable!()
    };
    assert_eq!(enforcement.level, EnforcementLevel::Partial);
    assert!(
        enforcement
            .config_sources
            .iter()
            .any(|s| s.kind == ConfigSourceKind::Hooks && s.inspected)
    );
    assert_eq!(
        second.iter().filter(|e| enforcement_changed(e)).count(),
        1,
        "{second:#?}"
    );

    // A third turn with nothing changed since the second reports nothing
    // new (round 1, finding 4).
    session.commands.send(say("once more")).await.unwrap();
    let third = next_matching(&mut session, |e| {
        matches!(e, AgentEvent::TurnCompleted { .. })
    })
    .await;
    assert!(
        third
            .iter()
            .any(|e| matches!(e, AgentEvent::TurnStarted { .. })),
        "{third:#?}"
    );
    assert!(!third.iter().any(enforcement_changed), "{third:#?}");

    let _ = shutdown(session).await;
}

#[test]
fn codex_tool_check_extracts_subjects_uniformly() {
    let payload = serde_json::json!({
        "item": {
            "id": "call-1",
            "type": "fileChange",
            "changes": [{
                "path": "src/main.rs",
                "kind": { "type": "delete" }
            }]
        }
    });
    let check = atrium_agents::codex::tools::tool_check(
        Some("call-1".into()),
        "fileChange".into(),
        &payload,
        "/scratch",
        1,
    );
    assert_eq!(check.kind, ToolKind::Delete);
    assert_eq!(
        check.subject,
        ToolSubject::Paths {
            paths: vec!["src/main.rs".into()],
            glob: None,
            recursive: false,
        }
    );
}

#[tokio::test]
async fn unverified_legacy_permissions_and_grant_root_requests_are_declined() {
    let dir = scratch("unverified-approvals");
    let gate = TestGate::new(|_| GateDecision::Allow);
    let mut session = CodexAdapter::with_options(opts(&dir))
        .start(
            config(&dir, "unverified-approvals", gate.clone()),
            Transport::Local,
        )
        .await
        .unwrap();
    session.commands.send(say("go")).await.unwrap();
    let evs = next_matching(&mut session, |e| {
        matches!(e, AgentEvent::TurnCompleted { .. })
    })
    .await;

    assert!(
        gate.checks.lock().unwrap().is_empty(),
        "none of the unverified approval shapes may reach the gate"
    );
    assert!(
        !evs.iter()
            .any(|e| matches!(e, AgentEvent::ApprovalRequested { .. }))
    );
    assert!(evs.iter().any(|e| matches!(
        e,
        AgentEvent::ToolCallFinished {
            call_id,
            status: ToolStatus::Denied,
            ..
        } if call_id == "unv-fc-1"
    )));

    let _ = shutdown(session).await;

    let replies: std::collections::HashMap<String, Value> = responses(&dir)
        .into_iter()
        .filter_map(|v| {
            let id = v.get("id")?.as_str()?.to_owned();
            let res = v.get("result")?.clone();
            Some((id, res))
        })
        .collect();
    assert_eq!(
        replies.get("srv-unv-exec"),
        Some(&serde_json::json!({ "decision": "denied" }))
    );
    assert_eq!(
        replies.get("srv-unv-patch"),
        Some(&serde_json::json!({ "decision": "denied" }))
    );
    assert_eq!(
        replies.get("srv-unv-perm"),
        Some(&serde_json::json!({ "permissions": {}, "scope": "turn" }))
    );
    assert_eq!(
        replies.get("srv-unv-grantroot"),
        Some(&serde_json::json!({ "decision": "decline" }))
    );
}

#[tokio::test]
async fn thread_start_effective_policy_mismatch_refuses_start() {
    for (env_key, env_val, expected_substr) in [
        (
            "FAKE_EFFECTIVE_APPROVAL",
            "never",
            "approvalPolicy mismatch",
        ),
        (
            "FAKE_EFFECTIVE_SANDBOX",
            "dangerFullAccess",
            "sandbox mismatch",
        ),
    ] {
        let dir = scratch("policy-mismatch");
        let mut cfg = config(&dir, "simple", allow());
        cfg.permissions = PermissionPolicy::ReadOnly;
        cfg.env.push((env_key.into(), env_val.into()));

        let tap_inputs = Arc::new(Mutex::new(Vec::new()));
        let tap_ref = tap_inputs.clone();
        let mut options = opts(&dir);
        options.tap = Some(Arc::new(move |input: &AdapterInput, _ms| {
            tap_ref.lock().unwrap().push(input.clone());
        }));

        let err = CodexAdapter::with_options(options)
            .start(cfg, Transport::Local)
            .await
            .unwrap_err();
        let AdapterError::Handshake(msg) = err else {
            panic!("expected Handshake error, got {err:?}");
        };
        assert!(
            msg.contains(expected_substr),
            "unexpected error message: {msg}"
        );
        let pid = fs::read_to_string(dir.join("pids.txt")).ok();
        if let Some(p) = pid
            && !p.trim().is_empty()
        {
            assert!(!alive(&p), "child still alive after policy mismatch");
        }
        let inputs = tap_inputs.lock().unwrap().clone();
        let evs = atrium_agents::fixture::normalize(
            &inputs
                .iter()
                .enumerate()
                .map(|(i, input)| atrium_agents::fixture::FixtureLine {
                    ms: i as u64,
                    input: input.clone(),
                })
                .collect::<Vec<_>>(),
            &mut CodexNormalizer::new(),
        );
        assert!(matches!(
            evs.as_slice(),
            [
                AgentEvent::Error { fatal: true, .. },
                AgentEvent::SessionEnded { .. }
            ]
        ));
    }
}

#[tokio::test]
async fn saturation_declines_approvals_questions_and_reports_dropped_events() {
    use tokio::sync::Notify;

    const PENDING_LIMIT: usize = 4096;

    struct SlowAskGate {
        started: Arc<AtomicUsize>,
        release: Arc<AtomicBool>,
        notify: Arc<Notify>,
        seen_asks: Arc<AtomicUsize>,
    }

    impl ToolGate for SlowAskGate {
        fn check<'a>(&'a self, _tool: &'a ToolCheck) -> BoxFuture<'a, GateDecision> {
            let started = self.started.clone();
            let release = self.release.clone();
            let notify = self.notify.clone();
            let seen_asks = self.seen_asks.clone();
            Box::pin(async move {
                started.fetch_add(1, Ordering::AcqRel);
                while !release.load(Ordering::Acquire) {
                    notify.notified().await;
                }
                let n = seen_asks.fetch_add(1, Ordering::AcqRel);
                GateDecision::Ask {
                    ticket: ApprovalTicket::new(format!("sat-req-{n}"), false),
                }
            })
        }

        fn redeem<'a>(
            &'a self,
            _ticket: &'a ApprovalTicket,
            _tool: &'a ToolCheck,
        ) -> BoxFuture<'a, GateDecision> {
            Box::pin(async {
                panic!("redeem should not be called when approval was declined at PENDING_LIMIT");
            })
        }

        fn question_ticket(
            &self,
            _turn: Option<u32>,
        ) -> BoxFuture<'static, Option<ApprovalTicket>> {
            let started = self.started.clone();
            let release = self.release.clone();
            let notify = self.notify.clone();
            let seen_asks = self.seen_asks.clone();
            Box::pin(async move {
                started.fetch_add(1, Ordering::AcqRel);
                while !release.load(Ordering::Acquire) {
                    notify.notified().await;
                }
                let n = seen_asks.fetch_add(1, Ordering::AcqRel);
                Some(ApprovalTicket::new(format!("sat-q-{n}"), false))
            })
        }
    }

    let dir = scratch("saturation-requests");
    let gate = Arc::new(SlowAskGate {
        started: Arc::new(AtomicUsize::new(0)),
        release: Arc::new(AtomicBool::new(false)),
        notify: Arc::new(Notify::new()),
        seen_asks: Arc::new(AtomicUsize::new(0)),
    });
    let mut cfg = config(&dir, "flood-then-ask", gate.clone());
    cfg.env.push(("FAKE_FLOOD_COUNT".into(), "5500".into()));
    let (options, made) = counted(opts(&dir));

    let session = CodexAdapter::with_options(options)
        .start(cfg, Transport::Local)
        .await
        .unwrap();

    session.commands.send(say("saturate")).await.unwrap();

    // Full: every event the adapter can hold has been made, and none was read.
    let full = PENDING_LIMIT + session.events.max_capacity();
    let wait_end = Instant::now() + SOON;
    while session.events.len() < session.events.max_capacity()
        || gate.started.load(Ordering::Acquire) < 2
        || made.load(Ordering::Acquire) < full
    {
        assert!(
            Instant::now() < wait_end,
            "never full: {} of {full} events made, {} queued, {} gates started",
            made.load(Ordering::Acquire),
            session.events.len(),
            gate.started.load(Ordering::Acquire)
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(
        gate.started.load(Ordering::Acquire),
        2,
        "both approval and question gates started"
    );

    // Release both slow gate calls while Driver::pending is sitting at PENDING_LIMIT.
    gate.release.store(true, Ordering::Release);
    gate.notify.notify_waiters();

    // Wait for Codex fake server to record both declines in responses.jsonl.
    let deadline = Instant::now() + SOON;
    loop {
        let records = responses(&dir);
        let has_cmd_decline = records.iter().any(|v| {
            v.get("id").and_then(Value::as_str) == Some("srv-sat-cmd")
                && v.pointer("/result/decision").and_then(Value::as_str) == Some("decline")
        });
        let has_q_decline = records.iter().any(|v| {
            v.get("id").and_then(Value::as_str) == Some("srv-sat-q")
                && v.get("result") == Some(&serde_json::json!({ "answers": {} }))
        });
        if has_cmd_decline && has_q_decline {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "timed out waiting for saturation declines in responses.jsonl: {records:?}"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }

    // Trigger shutdown while `pending` is still full so remaining buffered deltas
    // arrive during shutdown, get dropped past PENDING_LIMIT, and are counted/reported.
    let evs = shutdown(session).await;

    assert!(
        !evs.iter()
            .any(|e| matches!(e, AgentEvent::ApprovalRequested { .. })),
        "saturated approval must be declined rather than emitted unread"
    );
    assert!(
        !evs.iter()
            .any(|e| matches!(e, AgentEvent::QuestionAsked { .. })),
        "saturated question must be declined rather than emitted unread"
    );
    let non_fatal_errors: Vec<&str> = evs
        .iter()
        .filter_map(|e| match e {
            AgentEvent::Error {
                fatal: false,
                message,
                ..
            } => Some(message.as_str()),
            _ => None,
        })
        .collect();
    assert!(
        non_fatal_errors
            .iter()
            .any(|m| m.contains("declined") && m.contains("PENDING_LIMIT")),
        "expected decline saturation errors, got {non_fatal_errors:?}"
    );
    assert!(
        non_fatal_errors
            .iter()
            .any(|m| m.contains("dropped") && m.contains("non-terminal")),
        "expected dropped non-terminal event report, got {non_fatal_errors:?}"
    );
    assert!(matches!(evs.last(), Some(AgentEvent::SessionEnded { .. })));
}

#[tokio::test]
async fn wait_helpers_ignore_empty_and_half_written_files() {
    let dir = scratch("wait-partial");

    // 1. JSON reader waits past empty and truncated files until valid JSON lands.
    let json_path = dir.join("response.json");
    fs::write(&json_path, "").unwrap();
    let mut json_fut = Box::pin(wait_json(&json_path));
    assert!(
        tokio::time::timeout(Duration::from_millis(60), &mut json_fut)
            .await
            .is_err(),
        "wait_json returned on an empty file"
    );
    fs::write(&json_path, r#"{"result":{"decision":"#).unwrap();
    assert!(
        tokio::time::timeout(Duration::from_millis(60), &mut json_fut)
            .await
            .is_err(),
        "wait_json returned on truncated JSON"
    );
    fs::write(&json_path, r#"{"result":{"decision":"accept"}}"#).unwrap();
    let value = json_fut.await;
    assert_eq!(value["result"]["decision"], "accept");

    // 2. PID and marker readers wait past empty and unterminated partial writes.
    let pid_path = dir.join("grandchild.pid");
    fs::write(&pid_path, "").unwrap();
    let mut pid_fut = Box::pin(wait_pid(&pid_path));
    assert!(
        tokio::time::timeout(Duration::from_millis(60), &mut pid_fut)
            .await
            .is_err(),
        "wait_pid returned on an empty file"
    );
    fs::write(&pid_path, "4242").unwrap();
    assert!(
        tokio::time::timeout(Duration::from_millis(60), &mut pid_fut)
            .await
            .is_err(),
        "wait_pid returned before the trailing newline"
    );
    fs::write(&pid_path, "4242\n").unwrap();
    assert_eq!(pid_fut.await, "4242");

    let marker_path = dir.join("interrupted");
    fs::write(&marker_path, "").unwrap();
    let mut marker_fut = Box::pin(wait_file(&marker_path));
    assert!(
        tokio::time::timeout(Duration::from_millis(60), &mut marker_fut)
            .await
            .is_err(),
        "wait_file returned on an empty file"
    );
    fs::write(&marker_path, "1").unwrap();
    assert!(
        tokio::time::timeout(Duration::from_millis(60), &mut marker_fut)
            .await
            .is_err(),
        "wait_file returned before the trailing newline"
    );
    fs::write(&marker_path, "1\n").unwrap();
    assert_eq!(marker_fut.await, "1\n");
}

#[test]
fn responses_fails_on_malformed_completed_jsonl_line() {
    let dir = scratch("responses-malformed");
    let jsonl_path = dir.join("responses.jsonl");

    // 1. A completed malformed line before a valid record must panic with the
    // malformed line in the diagnostic.
    fs::write(
        &jsonl_path,
        "not-json-at-all\n{\"id\":\"srv-1\",\"result\":{}}\n",
    )
    .unwrap();
    let payload = std::panic::catch_unwind(|| responses(&dir))
        .expect_err("malformed completed JSONL line must fail responses()");
    let msg = payload
        .downcast_ref::<String>()
        .map(String::as_str)
        .or_else(|| payload.downcast_ref::<&str>().copied())
        .unwrap_or("<non-string panic>");
    assert!(
        msg.contains("not-json-at-all") && msg.contains("line 1"),
        "diagnostic must show the malformed line and line number, got: {msg}"
    );

    // 2. A completed blank line before a valid record must also fail.
    fs::write(&jsonl_path, "\n{\"id\":\"srv-1\",\"result\":{}}\n").unwrap();
    let blank_payload = std::panic::catch_unwind(|| responses(&dir))
        .expect_err("blank completed JSONL line must fail responses()");
    let blank_msg = blank_payload
        .downcast_ref::<String>()
        .map(String::as_str)
        .or_else(|| blank_payload.downcast_ref::<&str>().copied())
        .unwrap_or("<non-string panic>");
    assert!(
        blank_msg.contains("\"\"") && blank_msg.contains("line 1"),
        "diagnostic must show the blank line and line number, got: {blank_msg}"
    );

    // 3. An unfinished trailing line (no newline yet) is ignored.
    fs::write(&jsonl_path, "{\"truncated").unwrap();
    assert!(responses(&dir).is_empty());

    fs::write(
        &jsonl_path,
        "{\"id\":\"srv-1\",\"result\":{}}\n{\"truncated",
    )
    .unwrap();
    let parsed = responses(&dir);
    assert_eq!(parsed.len(), 1);
    assert_eq!(parsed[0]["id"], "srv-1");
}
