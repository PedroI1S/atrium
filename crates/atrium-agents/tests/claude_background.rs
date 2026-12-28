//! M2S1-16: Claude Code's background subagents inside Atrium, after the spike
//! M2S1-01 (`docs/spikes/M2S1-01-orchestrator.md`, changes 1, 2, 3a and 4).
//!
//! The provider is `examples/claude-fake.rs` in its `wire` mode: the test
//! writes the records itself, in the shape and order of the spike's evidence
//! (`spikes/m2s1-orchestrator/evidence/live`), and reads what the adapter
//! answers, line by line. Nothing here waits for a time to pass. The gate is the
//! real one, with the real ledger, and [`Run::next`] does what the daemon does
//! with the events (`sessions.rs`): a turn that ends expires its requests.

mod common;

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use atrium_agents::claude::{ClaudeAdapter, ClaudeNormalizer, ClaudeOptions};
use atrium_agents::fixture::{self, FixtureLine};
use atrium_agents::{
    AgentAdapter, ApprovalTicket, BoxFuture, GateDecision, PermissionPolicy, Session,
    SessionConfig, ToolCheck, ToolGate, Transport,
};
use atrium_core::policy::{Ledger, SessionGate, SessionGateConfig, StoreRules};
use atrium_core::store::{SqliteStore, StoreOptions};
use atrium_core::{ApprovalLedger, NewThread, RequestKey, Signal, Store};
use atrium_protocol::agent::{
    AgentEvent, ApprovalDecision, Provider, QuestionAnswer, RequestOutcome, SessionCommand,
    ToolStatus, TurnOutcome,
};
use atrium_protocol::policy::{Preset, ToolSubject};
use atrium_protocol::thread::{Location, ThreadId};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader, Lines};
use tokio::net::TcpListener;
use tokio::net::tcp::{OwnedReadHalf, OwnedWriteHalf};
use tokio::sync::mpsc;
use tokio::time::timeout;

/// How long a test waits for something that is bound to happen.
const SOON: Duration = Duration::from_secs(60);

struct Scratch(PathBuf);

impl Scratch {
    fn new(name: &str) -> Self {
        static SEQ: AtomicUsize = AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!(
            "atrium-claude-background-{}-{name}-{}",
            std::process::id(),
            SEQ.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("home/work/sub")).unwrap();
        Self(dir)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// The real gate; remembers what it was asked. `hang` makes `check` never
/// answer.
struct Gate {
    inner: SessionGate,
    hang: bool,
    checks: Mutex<Vec<ToolCheck>>,
    redeems: Mutex<Vec<ToolCheck>>,
    questions: Mutex<Vec<Option<u32>>>,
    entered: tokio::sync::Notify,
}

impl ToolGate for Gate {
    fn check<'a>(&'a self, check: &'a ToolCheck) -> BoxFuture<'a, GateDecision> {
        self.checks.lock().unwrap().push(check.clone());
        self.entered.notify_one();
        if self.hang {
            return Box::pin(std::future::pending());
        }
        self.inner.check(check)
    }

    fn redeem<'a>(
        &'a self,
        ticket: &'a ApprovalTicket,
        check: &'a ToolCheck,
    ) -> BoxFuture<'a, GateDecision> {
        self.redeems.lock().unwrap().push(check.clone());
        self.inner.redeem(ticket, check)
    }

    fn question_ticket(&self, turn: Option<u32>) -> BoxFuture<'_, Option<ApprovalTicket>> {
        self.questions.lock().unwrap().push(turn);
        self.inner.question_ticket(turn)
    }

    fn withdraw<'a>(&'a self, ticket: &'a ApprovalTicket) -> BoxFuture<'a, ()> {
        Box::pin(async move {
            let _ = self.inner.withdraw(ticket).await;
        })
    }
}

/// A session, the provider's side of its pipes, and the daemon's part.
struct Run {
    session: Session,
    from_adapter: Lines<BufReader<OwnedReadHalf>>,
    to_adapter: OwnedWriteHalf,
    gate: Arc<Gate>,
    ledger: Arc<Ledger>,
    store: Arc<SqliteStore>,
    thread: ThreadId,
    incarnation: u32,
    /// Everything the session showed.
    seen: Vec<AgentEvent>,
    tap: mpsc::UnboundedReceiver<FixtureLine>,
    cwd: PathBuf,
    _dir: Scratch,
}

impl Run {
    async fn new(name: &str) -> Self {
        Self::with(name, false).await
    }

    async fn with(name: &str, hang: bool) -> Self {
        let dir = Scratch::new(name);
        let home = fs::canonicalize(dir.0.join("home")).unwrap();
        let cwd = home.join("work");
        let store = Arc::new(
            SqliteStore::open(&dir.0.join("atrium.db"), StoreOptions::default())
                .await
                .unwrap(),
        );
        let ledger = Arc::new(Ledger::new(store.requests()));
        let thread = store
            .create_thread(NewThread {
                provider: Provider::Claude,
                model: None,
                effort: None,
                preset: Preset::Careful,
                location: Location::Home,
                title: name.into(),
            })
            .await
            .unwrap()
            .thread_id;
        let incarnation = store.begin_incarnation(&thread).await.unwrap();
        store.signal(&thread, Signal::Starting).await.unwrap();
        let gate = Arc::new(Gate {
            inner: SessionGate::new(
                SessionGateConfig {
                    thread: thread.clone(),
                    incarnation,
                    cwd: cwd.clone(),
                    home: home.clone(),
                    atrium_data_paths: vec![home.join(".local/share/atrium")],
                    atrium_protected_paths: vec![home.join(".config/atrium")],
                    preset: Preset::Careful,
                    provider: Provider::Claude,
                    folder: None,
                    git_dirs: Vec::new(),
                    workspace_id: None,
                },
                ledger.clone(),
                Arc::new(StoreRules(store.clone())),
            ),
            hang,
            checks: Mutex::default(),
            redeems: Mutex::default(),
            questions: Mutex::default(),
            entered: tokio::sync::Notify::new(),
        });
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let (tap_tx, tap) = mpsc::unbounded_channel();
        let config = SessionConfig {
            cwd: cwd.clone(),
            model: None,
            effort: None,
            permissions: PermissionPolicy::Ask,
            gate: gate.clone(),
            mcp_servers: vec![],
            resume: None,
            env: vec![
                ("HOME".into(), home.display().to_string()),
                ("FAKE_MODE".into(), "wire".into()),
                ("FAKE_DIR".into(), dir.0.display().to_string()),
                (
                    "FAKE_WIRE".into(),
                    listener.local_addr().unwrap().to_string(),
                ),
                (
                    "CLAUDE_CONFIG_DIR".into(),
                    dir.0.join("user").display().to_string(),
                ),
            ],
            program: Some(common::fake_bin("claude-fake")),
            on_spawn: None,
        };
        let session = ClaudeAdapter::new(ClaudeOptions {
            managed_settings: Some(vec![]),
            gate_deadline: SOON,
            tap: Some(tap_tx),
            ..ClaudeOptions::default()
        })
        .start(config, Transport::Local)
        .await
        .unwrap();
        let (stream, _) = timeout(SOON, listener.accept()).await.unwrap().unwrap();
        let (read, to_adapter) = stream.into_split();
        Self {
            session,
            from_adapter: BufReader::new(read).lines(),
            to_adapter,
            gate,
            ledger,
            store,
            thread,
            incarnation,
            seen: Vec::new(),
            tap,
            cwd,
            _dir: dir,
        }
    }

    // ---- the provider ----

    /// Claude Code writes these records, in one go.
    async fn emit(&mut self, records: Vec<Value>) {
        let text: String = records.iter().map(|r| format!("{r}\n")).collect();
        self.to_adapter.write_all(text.as_bytes()).await.unwrap();
    }

    /// The next line Claude Code reads, or `None` once its stdin is closed.
    async fn read(&mut self) -> Option<Value> {
        let line = timeout(SOON, self.from_adapter.next_line())
            .await
            .expect("the adapter wrote nothing");
        line.ok()
            .flatten()
            .map(|l| serde_json::from_str(&l).unwrap())
    }

    /// The next line Claude Code reads is the answer to `id`: what it says.
    async fn answer(&mut self, id: &str) -> Value {
        let v = self.read().await.expect("stdin is open");
        assert_eq!(v["response"]["request_id"], id, "{v}");
        v["response"]["response"].clone()
    }

    /// The hook's answer to `id` is `decision`.
    async fn hook_says(&mut self, id: &str, decision: &str) {
        let v = self.answer(id).await;
        assert_eq!(
            v["hookSpecificOutput"]["permissionDecision"], decision,
            "{v}"
        );
    }

    /// The answer to the `can_use_tool` request `id` is `behavior`.
    async fn can_use_says(&mut self, id: &str, behavior: &str) {
        let v = self.answer(id).await;
        assert_eq!(v["behavior"], behavior, "{v}");
    }

    /// The adapter has handled all that was emitted and answered nothing: the
    /// next line it writes is the refusal of a request it doesn't know.
    async fn nothing_was_answered(&mut self) {
        self.emit(vec![
            json!({"type":"control_request","request_id":"probe","request":{"subtype":"probe"}}),
        ])
        .await;
        let v = self.read().await.expect("stdin is open");
        assert_eq!(v["response"]["request_id"], "probe", "{v}");
    }

    /// A subagent's (or, without `agent`, the main thread's) command, from its
    /// record to the approval the client sees; returns the approval's id.
    async fn asks(&mut self, agent: Option<&Sub>, call: &str, line: &str) -> String {
        self.emit(vec![
            bash(agent, call, line),
            hook(agent, call, line, Some(&self.cwd.clone())),
        ])
        .await;
        self.hook_says(&format!("h-{call}"), "ask").await;
        self.emit(vec![can_use(agent, call, line)]).await;
        let shown = self
            .next(|e| matches!(e, AgentEvent::ApprovalRequested { .. }))
            .await;
        let AgentEvent::ApprovalRequested {
            request_id,
            call_id,
            ..
        } = shown
        else {
            unreachable!()
        };
        assert_eq!(call_id.as_deref(), Some(call));
        request_id
    }

    // ---- the client and the daemon ----

    async fn send(&self, command: SessionCommand) {
        self.session.commands.send(command).await.unwrap();
    }

    /// The user writes, and Claude Code reads it at once.
    async fn say(&mut self, text: &str) {
        self.send(SessionCommand::SendUserMessage { text: text.into() })
            .await;
        let v = self.read().await.expect("stdin is open");
        assert_eq!(v["message"]["content"], text, "{v}");
    }

    fn key(&self, request_id: &str) -> RequestKey {
        RequestKey {
            thread: self.thread.clone(),
            incarnation: self.incarnation,
            request_id: request_id.into(),
        }
    }

    /// The user decides, as the daemon passes it on: the ledger first.
    async fn decide(&self, request_id: &str, allow: bool) {
        let decision = if allow {
            ApprovalDecision::Allow
        } else {
            ApprovalDecision::Deny { message: None }
        };
        self.ledger
            .resolve(&self.key(request_id), &decision, None)
            .await
            .expect("the ledger takes the decision");
        self.pass_on(request_id, decision).await;
    }

    async fn pass_on(&self, request_id: &str, decision: ApprovalDecision) {
        self.send(SessionCommand::ResolveApproval {
            request_id: request_id.into(),
            decision,
        })
        .await;
    }

    /// Requests the ledger still has open.
    async fn open(&self) -> u64 {
        self.store
            .requests()
            .open_count(&self.thread, self.incarnation)
            .await
            .unwrap()
    }

    /// The first event from here on that `wanted` picks. On the way, the ledger
    /// follows the events as in the daemon.
    async fn next(&mut self, wanted: impl Fn(&AgentEvent) -> bool) -> AgentEvent {
        loop {
            let event = timeout(SOON, self.session.events.recv())
                .await
                .unwrap_or_else(|_| panic!("timed out; saw {:#?}", self.seen))
                .unwrap_or_else(|| panic!("no more events; saw {:#?}", self.seen))
                .event;
            match &event {
                AgentEvent::RequestResolved {
                    request_id,
                    outcome: RequestOutcome::Cancelled,
                } => {
                    let _ = self.ledger.withdraw(&self.key(request_id)).await;
                }
                AgentEvent::TurnCompleted { turn, .. } => {
                    self.ledger
                        .expire_turn(&self.thread, self.incarnation, *turn)
                        .await;
                }
                _ => {}
            }
            self.seen.push(event.clone());
            if wanted(&event) {
                return event;
            }
        }
    }

    async fn turn_ends(&mut self) -> (u32, TurnOutcome) {
        match self
            .next(|e| matches!(e, AgentEvent::TurnCompleted { .. }))
            .await
        {
            AgentEvent::TurnCompleted { turn, outcome, .. } => (turn, outcome),
            _ => unreachable!(),
        }
    }

    async fn resolved(&mut self, request_id: &str) -> RequestOutcome {
        match self
            .next(
                |e| matches!(e, AgentEvent::RequestResolved { request_id: id, .. } if id == request_id),
            )
            .await
        {
            AgentEvent::RequestResolved { outcome, .. } => outcome,
            _ => unreachable!(),
        }
    }

    async fn call_finishes(&mut self, call: &str) -> ToolStatus {
        match self
            .next(|e| matches!(e, AgentEvent::ToolCallFinished { call_id, .. } if call_id == call))
            .await
        {
            AgentEvent::ToolCallFinished { status, .. } => status,
            _ => unreachable!(),
        }
    }

    async fn is_refused_as_unknown(&mut self) {
        let e = self
            .next(|e| matches!(e, AgentEvent::Error { fatal: false, .. }))
            .await;
        assert!(
            matches!(&e, AgentEvent::Error { message, .. } if message.contains("already resolved")),
            "{e:?}"
        );
    }

    fn turns_started(&self) -> usize {
        self.seen
            .iter()
            .filter(|e| matches!(e, AgentEvent::TurnStarted { .. }))
            .count()
    }

    /// Turn 1 launches `subs` in the background and ends, as in the spike.
    async fn launch(&mut self, subs: &[Sub]) {
        self.say("go").await;
        let mut records = wake("m1");
        for s in subs {
            records.extend(s.launch(true));
        }
        records.push(result());
        self.emit(records).await;
        assert_eq!(self.turn_ends().await, (1, TurnOutcome::Completed));
    }

    /// Ends the session, and checks what holds for every run: the recorded
    /// inputs give the same events again, and each call and request was closed
    /// once.
    async fn close(mut self) -> Vec<AgentEvent> {
        self.send(SessionCommand::Shutdown).await;
        while self.read().await.is_some() {}
        self.next(|e| matches!(e, AgentEvent::SessionEnded { .. }))
            .await;
        assert_eq!(self.open().await, 0, "the ledger has requests open");
        let mut lines = Vec::new();
        while let Ok(line) = self.tap.try_recv() {
            lines.push(line);
        }
        let again = fixture::normalize(&lines, &mut ClaudeNormalizer::new());
        assert_eq!(again, self.seen, "a replay shows something else");
        closed_once(&self.seen);
        self.seen
    }
}

/// Every call and request is closed exactly once, and turns don't overlap.
fn closed_once(events: &[AgentEvent]) {
    let mut open: Vec<String> = Vec::new();
    let mut turn = None;
    for e in events {
        match e {
            AgentEvent::ToolCallStarted { call_id: id, .. }
            | AgentEvent::ApprovalRequested { request_id: id, .. }
            | AgentEvent::QuestionAsked { request_id: id, .. } => {
                assert!(!open.contains(id), "{id} opened twice: {events:#?}");
                open.push(id.clone());
            }
            AgentEvent::ToolCallFinished { call_id: id, .. }
            | AgentEvent::RequestResolved { request_id: id, .. } => {
                let at = open.iter().position(|o| o == id);
                open.remove(at.unwrap_or_else(|| panic!("{id} was not open: {events:#?}")));
            }
            AgentEvent::TurnStarted { turn: n } => assert_eq!(turn.replace(*n), None),
            AgentEvent::TurnCompleted { turn: n, .. } => assert_eq!(turn.take(), Some(*n)),
            AgentEvent::Usage { .. } => assert!(turn.is_some(), "usage outside a turn"),
            _ => {}
        }
    }
    assert!(open.is_empty(), "left open: {open:?}");
    assert_eq!(turn, None);
}

// ---- the records ----

/// A subagent: its id, and the `Agent` call that launched it.
struct Sub {
    id: &'static str,
    call: &'static str,
}

const ONE: Sub = Sub {
    id: "agent-1",
    call: "toolu_agent1",
};
const TWO: Sub = Sub {
    id: "agent-2",
    call: "toolu_agent2",
};

impl Sub {
    /// The `Agent` call, the subagent's start and, in the background, the
    /// call's result, which comes while it runs.
    fn launch(&self, background: bool) -> Vec<Value> {
        let mut out = vec![
            assistant(
                None,
                json!({"type":"tool_use","id":self.call,"name":"Agent","input":{"description":"probe","prompt":"p","run_in_background":background}}),
            ),
            self.started(background),
        ];
        if background {
            out.push(returned(None, self.call));
        }
        out
    }

    fn started(&self, background: bool) -> Value {
        json!({"type":"system","subtype":"task_started","task_id":self.id,"tool_use_id":self.call,"task_type":"local_agent","description":"probe","is_backgrounded":background,"session_id":"s1"})
    }

    /// `status`: `completed`, `failed` or `stopped`.
    fn ends(&self, status: &str) -> Vec<Value> {
        vec![
            json!({"type":"system","subtype":"task_updated","task_id":self.id,"patch":{"status":status,"end_time":1},"session_id":"s1"}),
            json!({"type":"system","subtype":"task_notification","task_id":self.id,"tool_use_id":self.call,"status":status,"summary":"probe","session_id":"s1"}),
        ]
    }
}

fn assistant(parent: Option<&str>, block: Value) -> Value {
    static SEQ: AtomicUsize = AtomicUsize::new(0);
    let id = format!("msg_{}", SEQ.fetch_add(1, Ordering::Relaxed));
    json!({"type":"assistant","message":{"model":"claude-x","id":id,"content":[block]},"parent_tool_use_id":parent,"session_id":"s1"})
}

/// The records a turn of the main thread begins with, whoever woke it.
fn wake(message: &str) -> Vec<Value> {
    vec![
        json!({"type":"system","subtype":"init","session_id":"s1","model":"claude-x","tools":["Bash","Agent"]}),
        json!({"type":"system","subtype":"status","status":"requesting","session_id":"s1"}),
        json!({"type":"stream_event","event":{"type":"message_start","message":{"model":"claude-x","id":message}},"parent_tool_use_id":null,"api_message_id":message,"session_id":"s1"}),
    ]
}

/// A background command of the main thread completes, wakes it, and the turn
/// ends.
fn a_completion_wakes_the_parent() -> Vec<Value> {
    let mut out = vec![
        json!({"type":"system","subtype":"task_notification","task_id":"shell-1","tool_use_id":"toolu_shell","status":"completed","summary":"sleep","session_id":"s1"}),
    ];
    out.extend(wake("m-wake"));
    out.push(assistant(None, json!({"type":"text","text":"noted"})));
    out.push(result());
    out
}

fn result() -> Value {
    json!({"type":"result","subtype":"success","is_error":false,"terminal_reason":"completed","session_id":"s1","total_cost_usd":0.0,"usage":{"input_tokens":1,"output_tokens":1}})
}

fn interrupted() -> Value {
    json!({"type":"result","subtype":"error_during_execution","is_error":true,"terminal_reason":"aborted_tools","session_id":"s1","total_cost_usd":0.0,"usage":{"input_tokens":1,"output_tokens":1}})
}

fn returned(parent: Option<&str>, call: &str) -> Value {
    json!({"type":"user","message":{"role":"user","content":[{"type":"tool_result","tool_use_id":call,"content":"ok"}]},"parent_tool_use_id":parent,"session_id":"s1"})
}

fn failed(parent: Option<&str>, call: &str) -> Value {
    json!({"type":"user","message":{"role":"user","content":[{"type":"tool_result","tool_use_id":call,"content":"denied","is_error":true}]},"parent_tool_use_id":parent,"session_id":"s1"})
}

fn bash(agent: Option<&Sub>, call: &str, line: &str) -> Value {
    assistant(
        agent.map(|a| a.call),
        json!({"type":"tool_use","id":call,"name":"Bash","input":{"command":line}}),
    )
}

/// The `PreToolUse` hook call `h-<call>`.
fn hook(agent: Option<&Sub>, call: &str, line: &str, cwd: Option<&Path>) -> Value {
    let mut input = json!({"hook_event_name":"PreToolUse","session_id":"s1","tool_name":"Bash","tool_input":{"command":line},"tool_use_id":call});
    if let Some(a) = agent {
        input["agent_id"] = json!(a.id);
        input["agent_type"] = json!("general-purpose");
    }
    if let Some(cwd) = cwd {
        input["cwd"] = json!(cwd);
    }
    json!({"type":"control_request","request_id":format!("h-{call}"),"request":{"subtype":"hook_callback","callback_id":"atrium-pre-tool-use","tool_use_id":call,"input":input}})
}

/// The `can_use_tool` request `c-<call>`.
fn can_use(agent: Option<&Sub>, call: &str, line: &str) -> Value {
    let mut request = json!({"subtype":"can_use_tool","tool_name":"Bash","input":{"command":line},"tool_use_id":call});
    if let Some(a) = agent {
        request["agent_id"] = json!(a.id);
    }
    json!({"type":"control_request","request_id":format!("c-{call}"),"request":request})
}

fn turn_event(e: &AgentEvent) -> bool {
    matches!(
        e,
        AgentEvent::TurnStarted { .. } | AgentEvent::TurnCompleted { .. }
    )
}

// ---- point 2: a request outlives the turn of the parent ----

/// The spike's hang: the subagent asks while the parent is idle, another
/// completion opens and ends a turn of the parent, and only then the user
/// decides. The answer reaches the subagent, which goes on.
#[tokio::test]
async fn an_answer_after_a_turn_of_the_parent_reaches_the_subagent() {
    for allow in [true, false] {
        let mut run = Run::new("hang").await;
        run.launch(&[ONE]).await;
        let request = run.asks(Some(&ONE), "toolu_1", "touch a").await;
        run.emit(a_completion_wakes_the_parent()).await;
        assert_eq!(run.turn_ends().await, (2, TurnOutcome::Completed));
        run.nothing_was_answered().await;
        assert_eq!(run.open().await, 1, "the request is still open");

        run.decide(&request, allow).await;
        let v = run.answer("c-toolu_1").await;
        if allow {
            assert_eq!(v["behavior"], "allow");
            assert_eq!(v["updatedInput"], json!({"command":"touch a"}));
            run.emit(vec![returned(Some(ONE.call), "toolu_1")]).await;
            assert_eq!(run.call_finishes("toolu_1").await, ToolStatus::Succeeded);
        } else {
            assert_eq!(v["behavior"], "deny");
            run.emit(vec![failed(Some(ONE.call), "toolu_1")]).await;
            assert_eq!(run.call_finishes("toolu_1").await, ToolStatus::Denied);
        }
        assert_eq!(run.gate.redeems.lock().unwrap().len(), usize::from(allow));

        // It ends, and wakes the parent as it always did.
        let mut records = ONE.ends("completed");
        records.extend(wake("m3"));
        records.push(result());
        run.emit(records).await;
        assert_eq!(run.turn_ends().await, (3, TurnOutcome::Completed));
        run.nothing_was_answered().await;
        let events = run.close().await;
        assert_eq!(
            events.iter().filter(|e| turn_event(e)).count(),
            6,
            "only the parent has turns"
        );
    }
}

/// Two subagents with one request each. When one ends, its request is denied;
/// the other's stays open, and is the only one an Allow lets through.
#[tokio::test]
async fn the_end_of_a_subagent_gives_up_its_requests_only() {
    for status in ["completed", "failed", "stopped"] {
        let mut run = Run::new("two").await;
        run.launch(&[ONE, TWO]).await;
        // The same command: only the call tells them apart.
        let first = run.asks(Some(&ONE), "toolu_1", "touch a").await;
        let second = run.asks(Some(&TWO), "toolu_2", "touch a").await;
        assert_ne!(first, second);

        run.emit(ONE.ends(status)).await;
        run.can_use_says("c-toolu_1", "deny").await;
        assert_eq!(run.call_finishes("toolu_1").await, ToolStatus::Cancelled);
        assert_eq!(run.resolved(&first).await, RequestOutcome::Cancelled);
        assert_eq!(run.open().await, 1);

        // Too late for the first: nothing is redeemed, nothing is sent.
        run.pass_on(&first, ApprovalDecision::Allow).await;
        run.is_refused_as_unknown().await;
        run.nothing_was_answered().await;
        assert!(run.gate.redeems.lock().unwrap().is_empty());

        run.decide(&second, true).await;
        run.can_use_says("c-toolu_2", "allow").await;
        // Once.
        run.pass_on(&second, ApprovalDecision::Allow).await;
        run.is_refused_as_unknown().await;
        run.nothing_was_answered().await;
        assert_eq!(run.gate.redeems.lock().unwrap().len(), 1);
        run.close().await;
    }
}

/// A subagent that a background one waits for is in the background too, and ends
/// with it.
#[tokio::test]
async fn a_subagent_of_a_background_one_is_in_the_background() {
    let mut run = Run::new("nested").await;
    run.launch(&[ONE]).await;
    let mut launch = TWO.launch(false);
    launch[0]["parent_tool_use_id"] = json!(ONE.call);
    run.emit(launch).await;
    let request = run.asks(Some(&TWO), "toolu_2", "touch a").await;
    run.emit(a_completion_wakes_the_parent()).await;
    assert_eq!(run.turn_ends().await, (2, TurnOutcome::Completed));
    run.nothing_was_answered().await;
    assert_eq!(run.open().await, 1);
    run.emit(ONE.ends("stopped")).await;
    run.can_use_says("c-toolu_2", "deny").await;
    assert_eq!(run.resolved(&request).await, RequestOutcome::Cancelled);
    run.close().await;
}

/// A subagent's question is bound to no turn, and is answered after one ended.
#[tokio::test]
async fn a_question_of_a_subagent_outlives_the_turn() {
    let mut run = Run::new("question").await;
    run.launch(&[ONE]).await;
    let ask = json!({"type":"control_request","request_id":"q1","request":{"subtype":"can_use_tool","tool_name":"AskUserQuestion","tool_use_id":"toolu_q","agent_id":ONE.id,"input":{"questions":[{"question":"Q?","options":[{"label":"A"},{"label":"B"}]}]}}});
    run.emit(vec![ask]).await;
    let shown = run
        .next(|e| matches!(e, AgentEvent::QuestionAsked { .. }))
        .await;
    let AgentEvent::QuestionAsked { request_id, .. } = shown else {
        unreachable!()
    };
    run.emit(a_completion_wakes_the_parent()).await;
    run.turn_ends().await;
    run.nothing_was_answered().await;
    assert_eq!(*run.gate.questions.lock().unwrap(), [None]);
    run.ledger.answer(&run.key(&request_id)).await.unwrap();
    run.send(SessionCommand::AnswerQuestion {
        request_id: request_id.clone(),
        answers: vec![QuestionAnswer {
            question_id: "q0".into(),
            selected: vec!["o1".into()],
            text: None,
        }],
    })
    .await;
    let v = run.answer("q1").await;
    assert_eq!(v["updatedInput"]["answers"]["Q?"], "B");
    run.close().await;
}

/// A request and the `result` of the parent's turn come together, in either
/// order: a background subagent's stays open, the turn's own is denied.
#[tokio::test]
async fn a_request_that_arrives_right_at_the_result() {
    for before in [true, false] {
        let mut run = Run::new("at-result").await;
        run.launch(&[ONE]).await;
        run.say("more").await;
        let cwd = run.cwd.clone();
        let mut records = wake("m2");
        records.push(bash(None, "toolu_m", "touch m"));
        // No hook came for either: the gate is asked now.
        records.push(can_use(None, "toolu_m", "touch m"));
        let hook = hook(Some(&ONE), "toolu_1", "touch a", Some(&cwd));
        if before {
            records.extend([hook, result()]);
        } else {
            records.extend([result(), hook]);
        }
        run.emit(records).await;
        // The gate's answer for the subagent can come before or after the
        // denial of the main thread's.
        let mut answers = [run.read().await.unwrap(), run.read().await.unwrap()];
        answers.sort_by_key(|v| v["response"]["request_id"].to_string());
        assert_eq!(answers[0]["response"]["request_id"], "c-toolu_m");
        assert_eq!(answers[0]["response"]["response"]["behavior"], "deny");
        assert_eq!(answers[1]["response"]["request_id"], "h-toolu_1");
        assert_eq!(
            answers[1]["response"]["response"]["hookSpecificOutput"]["permissionDecision"],
            "ask"
        );
        assert_eq!(run.turn_ends().await.0, 2, "before: {before}");
        run.emit(vec![can_use(Some(&ONE), "toolu_1", "touch a")])
            .await;
        let shown = run
            .next(|e| matches!(e, AgentEvent::ApprovalRequested { call_id, .. } if call_id.as_deref() == Some("toolu_1")))
            .await;
        let AgentEvent::ApprovalRequested { request_id, .. } = shown else {
            unreachable!()
        };
        run.decide(&request_id, true).await;
        run.can_use_says("c-toolu_1", "allow").await;
        run.close().await;
    }
}

/// `fixtures/agents/claude/synthetic-background-subagent`: hand-made, see its
/// `.md`.
#[test]
fn the_synthetic_recording_matches_its_golden_file() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/agents/claude/synthetic-background-subagent.jsonl");
    fixture::assert_golden(&path, &mut ClaudeNormalizer::new());
    let events = fixture::normalize(&fixture::read(&path).unwrap(), &mut ClaudeNormalizer::new());
    closed_once(&events);
    let turns = events
        .iter()
        .filter(|e| matches!(e, AgentEvent::TurnCompleted { .. }));
    assert_eq!(turns.count(), 3);
}

// ---- point 1: a request that is given up is answered ----

/// An interrupt ends the turn: its request is denied. The background
/// subagent's stays, and is answered later.
#[tokio::test]
async fn an_interrupt_denies_the_turns_request_and_keeps_the_subagents() {
    let mut run = Run::new("interrupt").await;
    run.launch(&[ONE]).await;
    let kept = run.asks(Some(&ONE), "toolu_1", "touch a").await;
    run.say("more").await;
    run.emit(wake("m2")).await;
    let gone = run.asks(None, "toolu_2", "touch b").await;
    run.send(SessionCommand::Interrupt).await;
    let v = run.read().await.unwrap();
    assert_eq!(v["request"]["subtype"], "interrupt", "{v}");
    // The interrupt isn't why the subagent's command failed.
    run.emit(vec![
        bash(Some(&ONE), "toolu_3", "false"),
        failed(Some(ONE.call), "toolu_3"),
        interrupted(),
    ])
    .await;
    run.can_use_says("c-toolu_2", "deny").await;
    assert_eq!(run.call_finishes("toolu_3").await, ToolStatus::Failed);
    assert_eq!(run.resolved(&gone).await, RequestOutcome::Cancelled);
    assert_eq!(run.turn_ends().await, (2, TurnOutcome::Interrupted));
    run.decide(&kept, true).await;
    run.can_use_says("c-toolu_1", "allow").await;
    run.close().await;
}

/// The session closes with requests open: each is denied before stdin closes.
#[tokio::test]
async fn a_close_denies_what_is_open_before_stdin_closes() {
    let mut run = Run::new("close").await;
    run.launch(&[ONE, TWO]).await;
    let first = run.asks(Some(&ONE), "toolu_1", "touch a").await;
    let second = run.asks(Some(&TWO), "toolu_2", "touch b").await;
    run.send(SessionCommand::Shutdown).await;
    run.can_use_says("c-toolu_1", "deny").await;
    run.can_use_says("c-toolu_2", "deny").await;
    assert_eq!(run.read().await, None, "stdin is closed");
    let events = run.close_after_shutdown().await;
    for id in [first, second] {
        assert!(events.iter().any(|e| matches!(
            e,
            AgentEvent::RequestResolved { request_id, outcome: RequestOutcome::Cancelled } if *request_id == id
        )));
    }
}

/// The same for a hook call the gate hasn't answered.
#[tokio::test]
async fn a_close_denies_a_hook_call_the_gate_still_decides() {
    let mut run = Run::with("close-hook", true).await;
    run.launch(&[ONE]).await;
    let cwd = run.cwd.clone();
    run.emit(vec![
        bash(Some(&ONE), "toolu_1", "touch a"),
        hook(Some(&ONE), "toolu_1", "touch a", Some(&cwd)),
    ])
    .await;
    timeout(SOON, run.gate.entered.notified()).await.unwrap();
    run.send(SessionCommand::Shutdown).await;
    run.hook_says("h-toolu_1", "deny").await;
    assert_eq!(run.read().await, None, "stdin is closed");
    run.close_after_shutdown().await;
}

/// Claude Code withdraws a subagent's request: it is denied, and an Allow
/// given later changes nothing.
#[tokio::test]
async fn a_withdrawn_request_is_denied_and_stays_so() {
    let mut run = Run::new("cancel").await;
    run.launch(&[ONE]).await;
    let request = run.asks(Some(&ONE), "toolu_1", "touch a").await;
    run.emit(vec![
        json!({"type":"control_cancel_request","request_id":"c-toolu_1"}),
    ])
    .await;
    run.can_use_says("c-toolu_1", "deny").await;
    assert_eq!(run.resolved(&request).await, RequestOutcome::Cancelled);
    run.pass_on(&request, ApprovalDecision::Allow).await;
    run.is_refused_as_unknown().await;
    run.nothing_was_answered().await;
    assert!(run.gate.redeems.lock().unwrap().is_empty());
    run.close().await;
}

// ---- point 3: the background doesn't hold the user back ----

/// A subagent works, streams, and has a request open: a message of the user
/// goes out at once, and an interrupt with no turn open stops nothing.
#[tokio::test]
async fn a_message_goes_out_while_a_subagent_works() {
    let mut run = Run::new("message").await;
    run.launch(&[ONE]).await;
    run.emit(vec![
        json!({"type":"stream_event","event":{"type":"message_start","message":{"model":"claude-x","id":"sub1"}},"parent_tool_use_id":ONE.call,"api_message_id":"sub1","session_id":"s1"}),
        json!({"type":"stream_event","event":{"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"wo"}},"parent_tool_use_id":ONE.call,"api_message_id":"sub1","session_id":"s1"}),
        json!({"type":"stream_event","event":{"type":"message_delta","usage":{"output_tokens":3}},"parent_tool_use_id":ONE.call,"api_message_id":"sub1","session_id":"s1"}),
        assistant(Some(ONE.call), json!({"type":"text","text":"working"})),
        json!({"type":"rate_limit_event","rate_limit_info":{"status":"rejected","resetsAt":1,"rateLimitType":"five_hour"},"session_id":"s1"}),
    ])
    .await;
    let request = run.asks(Some(&ONE), "toolu_1", "touch a").await;
    assert_eq!(run.turns_started(), 1, "{:#?}", run.seen);

    // Nothing to interrupt: no `interrupt` goes out, so no deadline runs that
    // would end the session with the subagent in it.
    run.send(SessionCommand::Interrupt).await;
    run.say("are you there?").await;
    let mut records = wake("m2");
    records.push(assistant(None, json!({"type":"text","text":"yes"})));
    records.push(result());
    run.emit(records).await;
    assert_eq!(run.turn_ends().await, (2, TurnOutcome::Completed));

    run.decide(&request, true).await;
    run.can_use_says("c-toolu_1", "allow").await;
    let events = run.close().await;
    assert!(
        !events
            .iter()
            .any(|e| matches!(e, AgentEvent::RateLimited { .. })),
        "a subagent's limit paused the thread"
    );
}

// ---- point 4: nothing gets weaker at the gate ----

/// Who isn't running can't ask: a subagent that ended, one that names no call,
/// and one of a turn that is over. One that is resumed can.
#[tokio::test]
async fn a_request_of_no_running_subagent_is_refused_without_asking() {
    let mut run = Run::new("refused").await;
    run.launch(&[ONE]).await;
    let cwd = run.cwd.clone();
    let mut nameless = can_use(Some(&ONE), "toolu_0", "touch a");
    nameless["request"]
        .as_object_mut()
        .unwrap()
        .remove("tool_use_id");
    run.emit(vec![nameless]).await;
    run.can_use_says("c-toolu_0", "deny").await;

    run.emit(ONE.ends("completed")).await;
    run.emit(vec![
        hook(Some(&ONE), "toolu_1", "touch a", Some(&cwd)),
        can_use(Some(&ONE), "toolu_1", "touch a"),
    ])
    .await;
    run.hook_says("h-toolu_1", "deny").await;
    run.can_use_says("c-toolu_1", "deny").await;

    // A foreground subagent whose turn ended without its own end.
    run.say("more").await;
    let mut records = wake("m2");
    records.extend(TWO.launch(false));
    records.push(result());
    records.push(can_use(Some(&TWO), "toolu_2", "touch a"));
    run.emit(records).await;
    run.can_use_says("c-toolu_2", "deny").await;
    assert!(run.gate.checks.lock().unwrap().is_empty());

    run.emit(vec![ONE.started(true)]).await;
    let request = run.asks(Some(&ONE), "toolu_3", "touch a").await;
    run.decide(&request, true).await;
    run.can_use_says("c-toolu_3", "allow").await;
    run.close().await;
}

/// A foreground subagent's request is the turn's: it goes with it.
#[tokio::test]
async fn a_foreground_subagents_request_ends_with_the_turn() {
    let mut run = Run::new("foreground").await;
    run.say("go").await;
    let mut records = wake("m1");
    records.extend(ONE.launch(false));
    run.emit(records).await;
    let request = run.asks(Some(&ONE), "toolu_1", "touch a").await;
    assert_eq!(run.gate.checks.lock().unwrap()[0].turn, 1);
    run.emit(vec![result()]).await;
    run.can_use_says("c-toolu_1", "deny").await;
    assert_eq!(run.resolved(&request).await, RequestOutcome::Cancelled);
    run.turn_ends().await;
    run.close().await;
}

/// A subagent goes to the background between the hook's `ask` and the request
/// that follows: the ticket of the turn isn't used for it, the gate is asked
/// again, and the user's answer counts after the turn.
#[tokio::test]
async fn a_ticket_of_the_turn_is_not_used_once_the_subagent_is_in_the_background() {
    let mut run = Run::new("moved").await;
    run.say("go").await;
    let cwd = run.cwd.clone();
    let mut records = wake("m1");
    records.extend(ONE.launch(false));
    records.push(bash(Some(&ONE), "toolu_1", "touch a"));
    records.push(hook(Some(&ONE), "toolu_1", "touch a", Some(&cwd)));
    run.emit(records).await;
    run.hook_says("h-toolu_1", "ask").await;
    run.emit(vec![
        returned(None, ONE.call),
        can_use(Some(&ONE), "toolu_1", "touch a"),
    ])
    .await;
    let AgentEvent::ApprovalRequested { request_id, .. } = run
        .next(|e| matches!(e, AgentEvent::ApprovalRequested { .. }))
        .await
    else {
        unreachable!()
    };
    let turns: Vec<u32> = run
        .gate
        .checks
        .lock()
        .unwrap()
        .iter()
        .map(|c| c.turn)
        .collect();
    assert_eq!(turns, [1, 0]);
    run.emit(vec![result()]).await;
    run.turn_ends().await;
    run.nothing_was_answered().await;
    run.decide(&request_id, true).await;
    run.can_use_says("c-toolu_1", "allow").await;
    run.close().await;
}

// ---- point 6: the folder a command runs in ----

/// The hook's folder reaches the gate at the check and at the redeem: nothing
/// for the session's own, the folder for another, the empty path for one that
/// isn't known.
#[tokio::test]
async fn the_gate_gets_the_folder_the_hook_names() {
    let mut run = Run::new("cwd").await;
    let cwd = run.cwd.clone();
    let sub = cwd.join("sub");
    let sub_text = sub.display().to_string();
    let cases = [
        ("toolu_1", Some(cwd.as_path()), None),
        ("toolu_2", Some(sub.as_path()), Some(sub_text.as_str())),
        ("toolu_3", Some(Path::new("sub")), Some("")),
        ("toolu_4", Some(Path::new("")), Some("")),
        ("toolu_5", None, Some("")),
    ];
    run.launch(&[ONE]).await;
    for (call, dir, expected) in cases {
        let line = "touch a";
        run.emit(vec![
            bash(Some(&ONE), call, line),
            hook(Some(&ONE), call, line, dir),
        ])
        .await;
        run.hook_says(&format!("h-{call}"), "ask").await;
        run.emit(vec![can_use(Some(&ONE), call, line)]).await;
        let AgentEvent::ApprovalRequested { request_id, .. } = run
            .next(|e| matches!(e, AgentEvent::ApprovalRequested { .. }))
            .await
        else {
            unreachable!()
        };
        run.decide(&request_id, true).await;
        run.can_use_says(&format!("c-{call}"), "allow").await;
        let subject = ToolSubject::Command {
            line: line.into(),
            cwd: expected.map(str::to_owned),
        };
        assert_eq!(
            run.gate.checks.lock().unwrap().last().unwrap().subject,
            subject
        );
        assert_eq!(
            run.gate.redeems.lock().unwrap().last().unwrap().subject,
            subject
        );
    }
    // No hook spoke of this call.
    run.emit(vec![can_use(Some(&ONE), "toolu_6", "touch a")])
        .await;
    run.next(|e| matches!(e, AgentEvent::ApprovalRequested { .. }))
        .await;
    assert_eq!(
        run.gate.checks.lock().unwrap().last().unwrap().subject,
        ToolSubject::Command {
            line: "touch a".into(),
            cwd: Some(String::new())
        }
    );
    run.close().await;
}

impl Run {
    /// [`Run::close`] for a session that was told to end already.
    async fn close_after_shutdown(mut self) -> Vec<AgentEvent> {
        self.next(|e| matches!(e, AgentEvent::SessionEnded { .. }))
            .await;
        assert_eq!(self.open().await, 0, "the ledger has requests open");
        closed_once(&self.seen);
        self.seen
    }
}
