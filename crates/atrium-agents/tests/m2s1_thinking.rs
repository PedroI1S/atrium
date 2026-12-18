//! M2 stage 1 (contract `docs/contracts/m2-stage1.md` §3.4 and §8, M2S1-17;
//! CR-27): thinking from both adapters.

mod common;

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use atrium_agents::claude::{
    ClaudeAdapter, ClaudeNormalizer, ClaudeOptions, THINKING_DISPLAY_VERSIONS,
    thinking_display_args,
};
use atrium_agents::codex::normalizer::CodexNormalizer;
use atrium_agents::codex::{CodexAdapter, CodexOptions};
use atrium_agents::{
    AdapterInput, AgentAdapter, ApprovalTicket, BoxFuture, GateDecision, Normalizer,
    PermissionPolicy, SessionConfig, ToolCheck, ToolGate, Transport, fixture,
};
use atrium_protocol::agent::{AgentEvent, MessageBody, MessageKind, SessionCommand};
use serde_json::{Value, json};

// ---- helpers ---------------------------------------------------------------

/// One normalizer input with its observation time.
type Timed = (u64, AdapterInput);

fn run(norm: &mut impl Normalizer, inputs: &[Timed]) -> Vec<AgentEvent> {
    inputs
        .iter()
        .flat_map(|(ms, input)| norm.on_input_at(input, Some(*ms)))
        .collect()
}

fn run_untimed(norm: &mut impl Normalizer, inputs: &[Timed]) -> Vec<AgentEvent> {
    inputs
        .iter()
        .flat_map(|(_, input)| norm.on_input(input))
        .collect()
}

/// The reasoning completions: id, body and time, in order.
fn completions(events: &[AgentEvent]) -> Vec<(String, MessageBody, Option<u64>)> {
    events
        .iter()
        .filter_map(|e| match e {
            AgentEvent::MessageCompleted {
                message_id,
                kind: MessageKind::Reasoning,
                body,
                elapsed_ms,
            } => Some((message_id.clone(), body.clone(), *elapsed_ms)),
            _ => None,
        })
        .collect()
}

fn reasoning_deltas(events: &[AgentEvent]) -> Vec<String> {
    events
        .iter()
        .filter_map(|e| match e {
            AgentEvent::MessageDelta {
                kind: MessageKind::Reasoning,
                text,
                ..
            } => Some(text.clone()),
            _ => None,
        })
        .collect()
}

fn inline(text: &str) -> MessageBody {
    MessageBody::Inline { text: text.into() }
}

/// The characters and delta count of a streamed body.
fn streamed(body: &MessageBody) -> (u64, u64) {
    match body {
        MessageBody::Streamed { chars, deltas, .. } => (*chars, *deltas),
        other => panic!("expected a streamed body, got {other:?}"),
    }
}

fn position(events: &[AgentEvent], pred: impl Fn(&AgentEvent) -> bool) -> usize {
    events
        .iter()
        .position(pred)
        .unwrap_or_else(|| panic!("not found in {events:#?}"))
}

fn reasoning_completed(e: &AgentEvent) -> bool {
    matches!(
        e,
        AgentEvent::MessageCompleted {
            kind: MessageKind::Reasoning,
            ..
        }
    )
}

// ---- Claude inputs ----------------------------------------------------------

fn out(v: Value) -> AdapterInput {
    AdapterInput::Stdout {
        line: v.to_string(),
    }
}

fn claude_start(at: u64) -> Vec<Timed> {
    vec![
        (
            at,
            out(
                json!({"type":"system","subtype":"init","session_id":"sess-1","model":"claude-x","tools":[]}),
            ),
        ),
        (
            at,
            AdapterInput::Stdin {
                line: json!({"type":"user","message":{"role":"user","content":"go"}}).to_string(),
            },
        ),
    ]
}

fn stream(mid: &str, event: Value) -> AdapterInput {
    out(json!({"type":"stream_event","event":event,"api_message_id":mid}))
}

fn message_start(mid: &str) -> AdapterInput {
    stream(
        mid,
        json!({"type":"message_start","message":{"model":"claude-x","id":mid}}),
    )
}

fn thinking_start(mid: &str, index: u64) -> AdapterInput {
    stream(
        mid,
        json!({"type":"content_block_start","index":index,"content_block":{"type":"thinking","thinking":""}}),
    )
}

fn thinking_delta(mid: &str, index: u64, text: &str) -> AdapterInput {
    stream(
        mid,
        json!({"type":"content_block_delta","index":index,"delta":{"type":"thinking_delta","thinking":text}}),
    )
}

fn assistant(mid: &str, block: Value) -> AdapterInput {
    out(json!({"type":"assistant","message":{"model":"claude-x","id":mid,"content":[block]}}))
}

fn thinking_record(mid: &str, text: &str) -> AdapterInput {
    assistant(
        mid,
        json!({"type":"thinking","thinking":text,"signature":"sig"}),
    )
}

fn claude_result() -> AdapterInput {
    out(
        json!({"type":"result","subtype":"success","is_error":false,"terminal_reason":"completed","total_cost_usd":0.5,"usage":{"input_tokens":10,"output_tokens":5}}),
    )
}

// ---- Codex inputs -----------------------------------------------------------

fn notify(method: &str, params: Value) -> AdapterInput {
    out(json!({"method":method,"params":params}))
}

fn codex_start(at: u64) -> Vec<Timed> {
    vec![
        (
            at,
            out(json!({"id":"atrium-init","result":{"userAgent":"codex/0.163.0"}})),
        ),
        (
            at,
            out(
                json!({"id":"atrium-thread","result":{"thread":{"id":"thread-1","cliVersion":"0.163.0"},"model":"gpt-5"}}),
            ),
        ),
        (
            at,
            AdapterInput::Command {
                command: SessionCommand::SendUserMessage { text: "go".into() },
            },
        ),
        (at, notify("turn/started", json!({"turn":{"id":"t1"}}))),
    ]
}

fn reasoning_item(id: &str, summary: &[&str]) -> Value {
    json!({"turnId":"t1","item":{"type":"reasoning","id":id,"summary":summary,"content":[]}})
}

fn item_started(id: &str) -> AdapterInput {
    notify("item/started", reasoning_item(id, &[]))
}

fn item_completed(id: &str, summary: &[&str]) -> AdapterInput {
    notify("item/completed", reasoning_item(id, summary))
}

fn summary_delta(id: &str, text: &str) -> AdapterInput {
    notify(
        "item/reasoning/summaryTextDelta",
        json!({"turnId":"t1","itemId":id,"delta":text}),
    )
}

fn part_added(id: &str) -> AdapterInput {
    notify(
        "item/reasoning/summaryPartAdded",
        json!({"turnId":"t1","itemId":id,"summaryIndex":0}),
    )
}

fn turn_completed(status: &str) -> AdapterInput {
    notify(
        "turn/completed",
        json!({"turn":{"id":"t1","status":status}}),
    )
}

// ---- requirement 1 ----------------------------------------------------------

/// M2S1-17 requirement 1: an unknown or older CLI starts without `--thinking-display`.
#[test]
fn claude_flag_only_for_a_cli_that_accepts_it() {
    let none: Vec<String> = Vec::new();
    for version in [
        None,
        Some(""),
        Some("1.0.0"),
        Some("99.0.0"),
        Some("garbage"),
    ] {
        assert_eq!(
            thinking_display_args(version, THINKING_DISPLAY_VERSIONS),
            none,
            "{version:?}"
        );
    }
    let accepted = ["7.0.1"];
    assert_eq!(
        thinking_display_args(Some("7.0.1"), &accepted),
        ["--thinking-display", "summarized"]
    );
    // Only the exact version: neither an older nor a newer one.
    for version in [None, Some("7.0.0"), Some("7.0.2"), Some("7.0.10")] {
        assert_eq!(
            thinking_display_args(version, &accepted),
            none,
            "{version:?}"
        );
    }
}

/// The launch arguments of one session against the fake CLI.
async fn claude_argv(name: &str, version: &str, extra_args: &[&str]) -> String {
    let scratch = Scratch::new(name);
    let dir = scratch.0.join("work");
    let env = |k: &str, v: &str| (k.to_owned(), v.to_owned());
    let config = SessionConfig {
        cwd: dir.clone(),
        model: None,
        effort: None,
        permissions: PermissionPolicy::Ask,
        gate: Arc::new(Allow),
        mcp_servers: vec![],
        resume: None,
        env: vec![
            env("FAKE_MODE", "echo"),
            env("FAKE_VERSION", version),
            env("FAKE_DIR", &dir.display().to_string()),
            env("CLAUDE_CONFIG_DIR", &dir.join("user").display().to_string()),
        ],
        program: Some(common::fake_bin("claude-fake")),
        on_spawn: None,
    };
    let options = ClaudeOptions {
        managed_settings: Some(vec![]),
        extra_args: extra_args.iter().map(|x| (*x).to_owned()).collect(),
        ..ClaudeOptions::default()
    };
    let mut session = ClaudeAdapter::new(options)
        .start(config, Transport::Local)
        .await
        .unwrap();
    let argv = fs::read_to_string(dir.join("argv.txt")).unwrap();
    session
        .commands
        .send(SessionCommand::Shutdown)
        .await
        .unwrap();
    tokio::time::timeout(Duration::from_secs(10), async {
        while session.events.recv().await.is_some() {}
    })
    .await
    .unwrap();
    argv
}

/// M2S1-17 requirement 1, through the adapter: the flag for the recorded CLI, none for one that
/// is not listed, and the caller's own is passed once.
#[tokio::test]
async fn claude_launch_keeps_the_display_the_caller_chose() {
    let argv = claude_argv("claude-unlisted", "9.9.9", &[]).await;
    assert!(argv.contains("--output-format stream-json"), "{argv}");
    assert!(!argv.contains("--thinking-display"), "{argv}");
    let argv = claude_argv("claude-listed", "2.1.308", &[]).await;
    assert_eq!(argv.matches("--thinking-display").count(), 1, "{argv}");
    assert!(argv.contains("--thinking-display summarized"), "{argv}");
    let own = ["--thinking-display", "omitted"];
    for (name, version) in [
        ("claude-chosen", "9.9.9"),
        ("claude-chosen-listed", "2.1.308"),
    ] {
        let argv = claude_argv(name, version, &own).await;
        assert_eq!(argv.matches("--thinking-display").count(), 1, "{argv}");
        assert!(argv.contains("--thinking-display omitted"), "{argv}");
    }
}

// ---- requirements 1 and 3, Claude --------------------------------------------

/// M2S1-17 requirement 1, 3: summarized thinking streams as `Reasoning` with `elapsed_ms`.
#[test]
fn claude_thinking_text_and_time() {
    let mut inputs = claude_start(10);
    inputs.extend([
        (100, message_start("m1")),
        (150, thinking_start("m1", 0)),
        (200, thinking_delta("m1", 0, "Let me ")),
        (300, thinking_delta("m1", 0, "think.")),
        (950, thinking_record("m1", "Let me think.")),
    ]);
    let events = run(&mut ClaudeNormalizer::new(), &inputs);
    assert_eq!(reasoning_deltas(&events), ["Let me ", "think."]);
    let done = completions(&events);
    assert_eq!(done.len(), 1, "{events:#?}");
    assert_eq!(done[0].0, "m1:0");
    assert_eq!(streamed(&done[0].1), (13, 2));
    assert_eq!(
        done[0].2,
        Some(800),
        "first naming record to the completing one"
    );

    // Without `content_block_start` the first delta names the block.
    let mut inputs = claude_start(10);
    inputs.extend([
        (100, message_start("m1")),
        (200, thinking_delta("m1", 0, "hm")),
        (260, thinking_record("m1", "hm")),
    ]);
    let events = run(&mut ClaudeNormalizer::new(), &inputs);
    assert_eq!(completions(&events)[0].2, Some(60));
}

/// M2S1-17 requirement 3: one empty `Inline` completion, no delta.
#[test]
fn claude_thinking_without_text_is_time_only() {
    for block in [
        json!({"type":"thinking","thinking":"","signature":"sig"}),
        json!({"type":"redacted_thinking","data":"opaque"}),
    ] {
        let block_start = json!({"type":"content_block_start","index":0,"content_block":block});
        let mut inputs = claude_start(10);
        inputs.extend([
            (100, message_start("m1")),
            (1000, stream("m1", block_start)),
            (1100, thinking_delta("m1", 0, "")),
            (1764, assistant("m1", block.clone())),
            (1800, claude_result()),
        ]);
        let events = run(&mut ClaudeNormalizer::new(), &inputs);
        assert!(reasoning_deltas(&events).is_empty());
        assert_eq!(
            completions(&events),
            [("m1:0".to_owned(), inline(""), Some(764))],
            "{events:#?}"
        );
    }
}

// ---- requirements 2 and 3, Codex ----------------------------------------------

struct Allow;

impl ToolGate for Allow {
    fn check<'a>(&'a self, _check: &'a ToolCheck) -> BoxFuture<'a, GateDecision> {
        Box::pin(async { GateDecision::Allow })
    }

    fn redeem<'a>(
        &'a self,
        _ticket: &'a ApprovalTicket,
        _check: &'a ToolCheck,
    ) -> BoxFuture<'a, GateDecision> {
        Box::pin(async { GateDecision::Allow })
    }

    fn question_ticket(&self, _turn: Option<u32>) -> BoxFuture<'_, Option<ApprovalTicket>> {
        Box::pin(async { None })
    }
}

struct Scratch(PathBuf);

impl Scratch {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!(
            "atrium-m2s1-thinking-{}-{name}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("codex-home")).unwrap();
        fs::create_dir_all(dir.join("work")).unwrap();
        Self(dir)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn write(path: &Path, text: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

/// Starts a session against the fake Codex with a temporary Codex home, sends
/// one message and returns the `params` of its `turn/start`.
async fn turn_start_params(scratch: &Scratch, options: CodexOptions) -> Value {
    let dir = scratch.0.clone();
    let config = SessionConfig {
        cwd: dir.join("work"),
        model: Some("gpt-5".into()),
        effort: None,
        permissions: PermissionPolicy::Ask,
        resume: None,
        mcp_servers: Vec::new(),
        gate: Arc::new(Allow),
        env: vec![
            ("FAKE_MODE".into(), "simple".into()),
            ("FAKE_DIR".into(), dir.display().to_string()),
            (
                "CODEX_HOME".into(),
                dir.join("codex-home").display().to_string(),
            ),
        ],
        program: Some(common::fake_bin("codex-fake")),
        on_spawn: None,
    };
    let options = CodexOptions {
        user_dir: Some(dir.join("codex-home")),
        system_dir: Some(dir.join("codex-system")),
        inherited_env: Some(Vec::new()),
        ..options
    };
    let mut session = CodexAdapter::with_options(options)
        .start(config, Transport::Local)
        .await
        .unwrap();
    session
        .commands
        .send(SessionCommand::SendUserMessage { text: "hi".into() })
        .await
        .unwrap();
    let wait = async {
        while let Some(envelope) = session.events.recv().await {
            if matches!(envelope.event, AgentEvent::TurnCompleted { .. }) {
                break;
            }
        }
        session
            .commands
            .send(SessionCommand::Shutdown)
            .await
            .unwrap();
        while session.events.recv().await.is_some() {}
    };
    tokio::time::timeout(Duration::from_secs(20), wait)
        .await
        .expect("the fake session ends");
    let wire = fs::read_to_string(dir.join("responses.jsonl")).unwrap();
    wire.lines()
        .filter_map(|l| serde_json::from_str::<Value>(l).ok())
        .find(|v| v["method"] == "turn/start")
        .expect("turn/start sent")["params"]
        .clone()
}

/// M2S1-17 requirement 2.
#[tokio::test]
async fn codex_sends_summary_auto_unless_the_user_set_one() {
    let args = |a: &[&str]| CodexOptions {
        extra_args: a.iter().map(|s| (*s).to_owned()).collect(),
        ..CodexOptions::default()
    };
    let work = || CodexOptions {
        profile: Some("work".into()),
        ..CodexOptions::default()
    };
    let plain = CodexOptions::default;
    let profile = "[profiles.work]\nmodel_reasoning_summary = \"concise\"\n";
    let detailed = "model_reasoning_summary = \"detailed\"\n";
    let none = "model_reasoning_summary = \"none\"\n";
    // (name, user config, project config, options, expected `summary`)
    let cases: Vec<(&str, &str, &str, CodexOptions, Option<&str>)> = vec![
        ("plain", "", "", plain(), Some("auto")),
        (
            "other-keys",
            "model = \"gpt-5\"\n",
            "",
            plain(),
            Some("auto"),
        ),
        ("user", detailed, "", plain(), None),
        ("user-none", none, "", plain(), None),
        ("project", "", detailed, plain(), None),
        ("active-profile", profile, "", work(), None),
        ("inactive-profile", profile, "", plain(), Some("auto")),
        (
            "argument",
            "",
            "",
            args(&["-c", "model_reasoning_summary=none"]),
            None,
        ),
        (
            "long-argument",
            "",
            "",
            args(&["--config=model_reasoning_summary=\"detailed\""]),
            None,
        ),
    ];
    for (name, user, project, options, expected) in cases {
        let scratch = Scratch::new(name);
        if !user.is_empty() {
            write(&scratch.0.join("codex-home/config.toml"), user);
        }
        if !project.is_empty() {
            write(&scratch.0.join("work/.codex/config.toml"), project);
        }
        let params = turn_start_params(&scratch, options).await;
        assert_eq!(
            params.get("summary").and_then(Value::as_str),
            expected,
            "{name}: {params}"
        );
    }
}

/// M2S1-17 requirement 2, 3.
#[test]
fn codex_reasoning_text_and_time() {
    let mut inputs = codex_start(10);
    inputs.extend([
        (1000, item_started("r1")),
        (1200, summary_delta("r1", "Plan")),
        (1300, part_added("r1")),
        (1400, summary_delta("r1", " it")),
        (2500, item_completed("r1", &["Plan", " it"])),
    ]);
    let events = run(&mut CodexNormalizer::new(), &inputs);
    assert_eq!(reasoning_deltas(&events), ["Plan", " it"]);
    let done = completions(&events);
    assert_eq!(done.len(), 1, "{events:#?}");
    assert_eq!(streamed(&done[0].1), (7, 2));
    assert_eq!(done[0].2, Some(1500));

    // A summary that only comes with the completion.
    let mut inputs = codex_start(10);
    inputs.extend([
        (1000, item_started("r2")),
        (1900, item_completed("r2", &["Short summary"])),
    ]);
    let events = run(&mut CodexNormalizer::new(), &inputs);
    assert_eq!(
        completions(&events),
        [("r2".to_owned(), inline("Short summary"), Some(900))]
    );

    // A part that is added before any text also names the block.
    let mut inputs = codex_start(10);
    inputs.extend([
        (400, part_added("r3")),
        (1000, item_completed("r3", &["x"])),
    ]);
    let events = run(&mut CodexNormalizer::new(), &inputs);
    assert_eq!(completions(&events)[0].2, Some(600));
}

/// M2S1-17 requirement 3.
#[test]
fn codex_reasoning_without_text_is_time_only() {
    let mut inputs = codex_start(10);
    inputs.extend([(100, item_started("r1")), (125, item_completed("r1", &[]))]);
    let events = run(&mut CodexNormalizer::new(), &inputs);
    assert!(reasoning_deltas(&events).is_empty());
    assert_eq!(
        completions(&events),
        [("r1".to_owned(), inline(""), Some(25))],
        "{events:#?}"
    );

    // Zero is a measured time, not an unknown one.
    let mut inputs = codex_start(10);
    inputs.extend([(100, item_started("r2")), (100, item_completed("r2", &[]))]);
    let events = run(&mut CodexNormalizer::new(), &inputs);
    assert_eq!(completions(&events)[0].2, Some(0));
}

// ---- requirement 3: how a block ends ------------------------------------------

/// M2S1-17 requirement 3.
#[test]
fn a_stopped_turn_completes_open_reasoning_with_its_time() {
    let turn_over = |e: &AgentEvent| matches!(e, AgentEvent::TurnCompleted { .. });
    let interrupt = || AdapterInput::Command {
        command: SessionCommand::Interrupt,
    };

    // Claude, one block with text and one without.
    let mut inputs = claude_start(10);
    inputs.extend([
        (100, message_start("m1")),
        (200, thinking_start("m1", 0)),
        (300, thinking_delta("m1", 0, "half")),
        (400, thinking_start("m1", 1)),
        (500, interrupt()),
        (900, claude_result()),
    ]);
    let events = run(&mut ClaudeNormalizer::new(), &inputs);
    let done = completions(&events);
    assert_eq!(done.len(), 2, "{events:#?}");
    assert_eq!((done[0].0.as_str(), done[0].2), ("m1:0", Some(700)));
    assert_eq!(streamed(&done[0].1), (4, 1));
    assert_eq!(done[1], ("m1:1".to_owned(), inline(""), Some(500)));
    assert!(position(&events, reasoning_completed) < position(&events, turn_over));

    // Codex.
    let mut inputs = codex_start(10);
    inputs.extend([
        (100, item_started("r1")),
        (150, summary_delta("r1", "half")),
        (200, item_started("r2")),
        (300, interrupt()),
        (700, turn_completed("interrupted")),
    ]);
    let events = run(&mut CodexNormalizer::new(), &inputs);
    let done = completions(&events);
    assert_eq!(done.len(), 2, "{events:#?}");
    assert_eq!((done[0].0.as_str(), done[0].2), ("r1", Some(600)));
    assert_eq!(done[1], ("r2".to_owned(), inline(""), Some(500)));
    assert!(position(&events, reasoning_completed) < position(&events, turn_over));
}

/// M2S1-17 (contract §3.4).
#[test]
fn reasoning_with_neither_text_nor_time_is_never_emitted() {
    // Claude: a textless record that nothing named before.
    let mut inputs = claude_start(10);
    inputs.extend([(900, thinking_record("m1", "")), (950, claude_result())]);
    let events = run(&mut ClaudeNormalizer::new(), &inputs);
    assert!(completions(&events).is_empty(), "{events:#?}");

    // Claude: named, but the input times are unknown.
    let mut inputs = claude_start(10);
    inputs.extend([
        (100, message_start("m1")),
        (200, thinking_start("m1", 0)),
        (900, thinking_record("m1", "")),
        (950, claude_result()),
    ]);
    let events = run_untimed(&mut ClaudeNormalizer::new(), &inputs);
    assert!(completions(&events).is_empty(), "{events:#?}");

    // Codex: a textless completion that nothing named before.
    let mut inputs = codex_start(10);
    inputs.extend([
        (100, item_completed("r1", &[])),
        (200, turn_completed("completed")),
    ]);
    let events = run(&mut CodexNormalizer::new(), &inputs);
    assert!(completions(&events).is_empty(), "{events:#?}");

    // Codex: named, but the input times are unknown.
    let mut inputs = codex_start(10);
    inputs.extend([(100, item_started("r1")), (200, item_completed("r1", &[]))]);
    let events = run_untimed(&mut CodexNormalizer::new(), &inputs);
    assert!(completions(&events).is_empty(), "{events:#?}");
}

/// M2S1-17 requirement 3.
#[test]
fn interleaved_blocks_are_timed_separately() {
    let times = |events: &[AgentEvent]| -> Vec<(String, Option<u64>)> {
        completions(events)
            .into_iter()
            .map(|(id, _, ms)| (id, ms))
            .collect()
    };

    let mut inputs = claude_start(1);
    inputs.extend([
        (2, message_start("m1")),
        (10, thinking_start("m1", 0)),
        (15, message_start("m2")),
        (20, thinking_start("m2", 0)),
        (30, thinking_delta("m1", 0, "a")),
        (50, thinking_record("m2", "")),
        (100, thinking_record("m1", "a")),
    ]);
    let events = run(&mut ClaudeNormalizer::new(), &inputs);
    assert_eq!(
        times(&events),
        [("m2:0".to_owned(), Some(30)), ("m1:0".to_owned(), Some(90))]
    );

    let mut inputs = codex_start(1);
    inputs.extend([
        (10, item_started("r1")),
        (20, item_started("r2")),
        (30, summary_delta("r1", "a")),
        (50, item_completed("r2", &[])),
        (100, item_completed("r1", &["a"])),
    ]);
    let events = run(&mut CodexNormalizer::new(), &inputs);
    assert_eq!(
        times(&events),
        [("r2".to_owned(), Some(30)), ("r1".to_owned(), Some(90))]
    );
}

/// M2S1-17 requirement 3: `None`, never 0.
#[test]
fn a_completion_without_a_start_has_no_time() {
    let mut inputs = claude_start(10);
    inputs.push((900, thinking_record("m1", "All at once")));
    let events = run(&mut ClaudeNormalizer::new(), &inputs);
    assert_eq!(
        completions(&events),
        [("m1:0".to_owned(), inline("All at once"), None)]
    );

    let mut inputs = codex_start(10);
    inputs.push((900, item_completed("r1", &["All at once"])));
    let events = run(&mut CodexNormalizer::new(), &inputs);
    assert_eq!(
        completions(&events),
        [("r1".to_owned(), inline("All at once"), None)]
    );
}

/// Contract §3.4: only a reasoning completion carries `elapsed_ms`, even when output reuses the id
/// of a thought that is being timed. Each id still completes once.
#[test]
fn only_reasoning_completions_carry_a_time() {
    let completed = |events: &[AgentEvent]| {
        events
            .iter()
            .filter_map(|e| match e {
                AgentEvent::MessageCompleted {
                    message_id,
                    kind,
                    elapsed_ms,
                    ..
                } if *kind != MessageKind::User => Some((message_id.clone(), *kind, *elapsed_ms)),
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    let exit = || AdapterInput::Exit { code: Some(1) };
    let text_delta = || {
        stream(
            "m1",
            json!({"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"hi"}}),
        )
    };
    let claude: [(&str, Vec<AdapterInput>); 3] = [
        (
            "a text record",
            vec![assistant("m1", json!({"type":"text","text":"hi"}))],
        ),
        ("streamed text cut off", vec![text_delta(), exit()]),
        (
            "streamed text ended by a thinking record",
            vec![text_delta(), thinking_record("m1", "hi")],
        ),
    ];
    for (case, rest) in claude {
        let mut inputs = claude_start(10);
        inputs.extend([(50, message_start("m1")), (100, thinking_start("m1", 0))]);
        inputs.extend(rest.into_iter().map(|i| (600, i)));
        inputs.push((700, exit()));
        assert_eq!(
            completed(&run(&mut ClaudeNormalizer::new(), &inputs)),
            [("m1:0".to_owned(), MessageKind::Assistant, None)],
            "{case}"
        );
    }

    let agent_delta = || {
        notify(
            "item/agentMessage/delta",
            json!({"turnId":"t1","itemId":"r1","delta":"hi"}),
        )
    };
    let agent_message = || {
        notify(
            "item/completed",
            json!({"turnId":"t1","item":{"type":"agentMessage","id":"r1","text":"hi"}}),
        )
    };
    let codex = [
        ("an agent message item", vec![agent_message()]),
        (
            "streamed text ended by an agent message item",
            vec![agent_delta(), agent_message()],
        ),
        ("streamed text cut off", vec![agent_delta()]),
        (
            "streamed text ended by a reasoning item",
            vec![agent_delta(), item_completed("r1", &["hi"])],
        ),
    ];
    for (case, rest) in codex {
        let mut inputs = codex_start(10);
        inputs.push((100, item_started("r1")));
        inputs.extend(rest.into_iter().map(|i| (600, i)));
        inputs.push((700, exit()));
        assert_eq!(
            completed(&run(&mut CodexNormalizer::new(), &inputs)),
            [("r1".to_owned(), MessageKind::Assistant, None)],
            "{case}"
        );
    }
}

/// M2S1-17 requirement 3.
#[test]
fn a_session_that_ends_mid_block_closes_it_with_its_time() {
    let ended = |e: &AgentEvent| matches!(e, AgentEvent::SessionEnded { .. });
    let exit = || AdapterInput::Exit { code: Some(1) };

    let mut inputs = claude_start(10);
    inputs.extend([
        (50, message_start("m1")),
        (100, thinking_start("m1", 0)),
        (600, exit()),
    ]);
    let events = run(&mut ClaudeNormalizer::new(), &inputs);
    assert_eq!(
        completions(&events),
        [("m1:0".to_owned(), inline(""), Some(500))],
        "{events:#?}"
    );
    assert!(position(&events, reasoning_completed) < position(&events, ended));

    let mut inputs = codex_start(10);
    inputs.extend([(100, item_started("r1")), (600, exit())]);
    let events = run(&mut CodexNormalizer::new(), &inputs);
    assert_eq!(
        completions(&events),
        [("r1".to_owned(), inline(""), Some(500))],
        "{events:#?}"
    );
    assert!(position(&events, reasoning_completed) < position(&events, ended));
}

/// M2S1-17 requirement 3.
#[test]
fn a_new_incarnation_starts_with_no_open_block() {
    let exit = || AdapterInput::Exit { code: Some(0) };

    let mut first = claude_start(10);
    first.extend([(50, message_start("m1")), (100, thinking_start("m1", 0))]);
    assert!(completions(&run(&mut ClaudeNormalizer::new(), &first)).is_empty());
    // The resumed session's clock starts again; it knows no earlier block.
    let mut second = claude_start(1);
    second.extend([(5, thinking_record("m1", "")), (9, exit())]);
    let events = run(&mut ClaudeNormalizer::new(), &second);
    assert!(completions(&events).is_empty(), "{events:#?}");

    let mut first = codex_start(10);
    first.push((100, item_started("r1")));
    assert!(completions(&run(&mut CodexNormalizer::new(), &first)).is_empty());
    let mut second = codex_start(1);
    second.extend([(5, item_completed("r1", &[])), (9, exit())]);
    let events = run(&mut CodexNormalizer::new(), &second);
    assert!(completions(&events).is_empty(), "{events:#?}");
}

// ---- fixtures ---------------------------------------------------------------

fn fixtures(provider: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/agents")
        .join(provider)
}

fn replay<N: Normalizer + Default>(path: &Path) -> Vec<AgentEvent> {
    let lines = fixture::read(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    fixture::normalize(&lines, &mut N::default())
}

/// M2S1-17 requirement 3: times come from the recording, not a clock.
#[test]
fn two_replays_of_a_recording_give_identical_events() {
    let times = |events: &[AgentEvent]| -> Vec<Option<u64>> {
        completions(events).into_iter().map(|c| c.2).collect()
    };

    let claude = fixtures("claude").join("gate-deny.jsonl");
    let first = replay::<ClaudeNormalizer>(&claude);
    // Longer than a millisecond, so a clock read would show.
    std::thread::sleep(Duration::from_millis(5));
    assert_eq!(first, replay::<ClaudeNormalizer>(&claude));
    assert_eq!(
        times(&first),
        [Some(89)],
        "2608 ms to 2697 ms in the recording"
    );

    let codex = fixtures("codex").join("approval-allow.jsonl");
    let first = replay::<CodexNormalizer>(&codex);
    std::thread::sleep(Duration::from_millis(5));
    assert_eq!(first, replay::<CodexNormalizer>(&codex));
    assert_eq!(
        times(&first),
        [Some(2)],
        "2853 ms to 2855 ms in the recording"
    );
}

/// The live recording of `name` when there is one, else the synthetic one.
fn recording(dir: &Path, name: &str) -> PathBuf {
    let live = dir.join(format!("{name}.jsonl"));
    if live.exists() {
        live
    } else {
        dir.join(format!("synthetic-{name}.jsonl"))
    }
}

/// An e-mail address: `name@host.tld`. A package version (`x@1.2`) or a plugin
/// reference (`x@host`) is none.
fn has_email(text: &str) -> bool {
    let name = |c: char| c.is_ascii_alphanumeric() || "._%+-".contains(c);
    let host = |c: char| c.is_ascii_alphanumeric() || ".-".contains(c);
    text.match_indices('@').any(|(at, _)| {
        let after = &text[at + 1..];
        let end = after.find(|c| !host(c)).unwrap_or(after.len());
        // A sentence may end right after the address.
        let domain = after[..end].trim_end_matches(['.', '-']);
        text[..at].ends_with(name)
            && domain.rsplit_once('.').is_some_and(|(host, tld)| {
                !host.is_empty() && tld.len() > 1 && tld.chars().all(|c| c.is_ascii_alphabetic())
            })
    })
}

/// The privacy checks of M1's fixtures (`claude_golden` and `codex_golden`,
/// `fixtures_are_sanitized`) on a recording, its expected events and its note,
/// and two more: any e-mail address, and a home path as Claude Code writes it
/// in a folder name (`-Users-name-project`).
fn check_scrubbed(path: &Path) {
    let var = |name: &str| std::env::var(name).unwrap_or_default();
    let (home, user) = (var("HOME"), var("USER"));
    let sanitizer = fixture::Sanitizer::new(&home, &user, &[]);
    for file in [
        path.to_path_buf(),
        path.with_extension("events.json"),
        path.with_extension("md"),
    ] {
        let text = fs::read_to_string(&file).unwrap();
        let shown = file.display();
        for bad in [
            "/Users/",
            "/home/",
            "/private/tmp/",
            "-Users-",
            "-home-",
            "@icloud.com",
            "ATRIUM-7Q2X-CANARY",
            "America/",
        ] {
            assert!(!text.contains(bad), "{shown} contains {bad}");
        }
        assert!(!has_email(&text), "{shown} has an e-mail address");
        assert!(sanitizer.is_clean(&text), "{shown} is not clean");
    }
    // Machine paths Claude Code reports about itself are redacted.
    for line in fixture::read(path).unwrap() {
        if let AdapterInput::Stdout { line } = &line.input
            && let Ok(v) = serde_json::from_str::<Value>(line)
            && v["subtype"] == "init"
        {
            for (key, redacted) in [
                ("memory_paths", json!({})),
                ("scratchpad_path", json!("<redacted>")),
            ] {
                assert!(
                    v.get(key).is_none_or(|x| *x == redacted),
                    "{}: {key} is not redacted",
                    path.display()
                );
            }
        }
    }
}

fn check_fixture<N: Normalizer + Default>(dir: &Path, name: &str, with_text: bool) {
    let path = recording(dir, name);
    assert!(path.with_extension("md").exists(), "{}", path.display());
    check_scrubbed(&path);
    fixture::assert_golden(&path, &mut N::default());
    let events = replay::<N>(&path);
    let done = completions(&events);
    assert!(!done.is_empty(), "{}: no reasoning", path.display());
    if with_text {
        assert!(
            done.iter().any(|(_, body, ms)| ms.is_some()
                && match body {
                    MessageBody::Inline { text } => !text.is_empty(),
                    MessageBody::Streamed { chars, .. } => *chars > 0,
                }),
            "{}: {done:?}",
            path.display()
        );
    } else {
        assert!(reasoning_deltas(&events).is_empty(), "{}", path.display());
        assert!(
            done.iter()
                .all(|(_, body, ms)| *body == inline("") && ms.is_some()),
            "{}: {done:?}",
            path.display()
        );
    }
}

/// M2S1-17 requirement 5: scrubbed as M1's; a synthetic one is named as such.
#[test]
fn live_fixtures_with_and_without_text_for_both_agents() {
    check_fixture::<ClaudeNormalizer>(&fixtures("claude"), "thinking-text", true);
    check_fixture::<ClaudeNormalizer>(&fixtures("claude"), "thinking-time-only", false);
    check_fixture::<CodexNormalizer>(&fixtures("codex"), "thinking-text", true);
    check_fixture::<CodexNormalizer>(&fixtures("codex"), "thinking-time-only", false);
}

/// M2S1-17 requirement 5: the check of the thinking fixtures refuses what M1's refuses.
#[test]
fn a_fixture_with_private_data_is_refused() {
    let line = |text: &str| {
        let line = json!({"type":"system","subtype":"note","text":text}).to_string();
        json!({"ms":1,"dir":"stdout","line":line}).to_string() + "\n"
    };
    let init = |key: &str, value: Value| {
        let line = json!({"type":"system","subtype":"init", key: value}).to_string();
        json!({"ms":1,"dir":"stdout","line":line}).to_string() + "\n"
    };
    let home = concat!("/Us", "ers/someone/notes");
    let folder = concat!("projects/-Us", "ers-someone-notes");
    let email = "Write to someone@mail.example.org.";
    let none = || "[]".to_owned();
    let mut cases = vec![
        (line(home), none(), "", "contains"),
        (line("someone@icloud.com"), none(), "", "contains"),
        (line(email), none(), "", "an e-mail address"),
        (line(folder), none(), "", "contains"),
        (line("ok"), format!("[\"{home}\"]"), "", "contains"),
        (line("ok"), none(), home, "contains"),
        (line("ok"), none(), email, "an e-mail address"),
        (
            init("scratchpad_path", json!("scratch")),
            none(),
            "",
            "not redacted",
        ),
    ];
    if let Some(user) = std::env::var("USER").ok().filter(|u| !u.is_empty()) {
        cases.push((line(&format!("by {user}")), none(), "", "not clean"));
    }
    for (i, (recorded, events, note, why)) in cases.into_iter().enumerate() {
        let scratch = Scratch::new(&format!("private-{i}"));
        let file = |ext: &str| scratch.0.join(format!("thinking-text.{ext}"));
        write(&file("jsonl"), &recorded);
        write(&file("events.json"), &events);
        write(&file("md"), note);
        let refused = std::panic::catch_unwind(|| {
            check_fixture::<ClaudeNormalizer>(&scratch.0, "thinking-text", true);
        })
        .unwrap_err();
        let message = refused
            .downcast_ref::<String>()
            .cloned()
            .unwrap_or_default();
        assert!(message.contains(why), "case {i}: {message}");
    }
    for fine in [
        "@@ -1,2 +1,2 @@",
        "x@1.2.3",
        "browser@bundled",
        "@types/a.ts",
    ] {
        assert!(!has_email(fine), "{fine}");
    }
}
