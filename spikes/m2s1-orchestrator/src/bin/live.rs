//! Live `claude -p` sessions through Atrium's real Claude adapter
//! (`ClaudeAdapter`, stream-json, `PreToolUse` hook callback) and the real
//! rev 4 `SessionGate` in-process (questions 1 and 2 of the M2S1-01 brief).
//!
//! `live <scenario> <preset> [--model M] [--idle SECS] [--base DIR]
//!      [--approve-delay SECS] [--tag T]`, or `live check SUMMARY`.
//!
//! Exit status: 0 acceptance passed; 1 failed; 4 inconclusive (the delayed
//! approval scenario did not exercise the bug; see `acceptance`).
//!
//! - `scenario`:
//!   - `bg`: the orchestrator starts a background `Bash` and a background
//!     `Agent`, then ends its turn. The driver stays idle and records whether
//!     their completions reach the session without a user message, and when.
//!     If nothing arrives within `--idle`, it sends one user message and
//!     records what happens then.
//!   - `bg-next`: as `bg`, but the driver sends its next user message a few
//!     seconds after the turn ends, before the background work finishes
//!     (does the next message carry the completions, or do they still
//!     arrive on their own?).
//!   - `sub`: a foreground `Agent` subagent runs a fixed list of tool calls
//!     (Bash, Write, Edit, Read; one directory change; one write outside the
//!     thread folder). Records how each call reached the gate and the
//!     verdict.
//! - `preset`: `normal`, `trusted` or `full` (rev 4 `Preset::Normal`,
//!   `Preset::Trusted`, `Preset::FullAccess`; `full` also runs the CLI with
//!   `--permission-mode bypassPermissions`, as the adapter does).
//!
//! Everything runs in `<base>/<scenario>-<preset>/` (default base
//! `/home/rodrigo/.t-spike01/live`): `ws/` is the thread folder (a fresh
//! `git init`), `outside/` a sibling. The CLI gets `--setting-sources ""`.
//!
//! **Safety.** The real gate decides first; a spike guard then denies any
//! call that would touch a path outside the run's directory or that is not
//! a simple command. Approvals (`ApprovalRequested`) are answered by the
//! driver: Allow when the guard accepts the call, otherwise Deny. That
//! stands in for a user who approves the scripted calls.
//!
//! Outputs (in the run's directory, never in the repo): `raw.jsonl` (every
//! adapter input, from the adapter's `tap`), `events.jsonl` (normalized
//! events), `gate.jsonl` (every gate call and verdict) and `summary.json`.

use std::collections::HashMap;
use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use atrium_agents::claude::{ClaudeAdapter, ClaudeOptions};
use atrium_agents::fixture::FixtureLine;
use atrium_agents::{
    AdapterInput, AgentAdapter, ApprovalTicket, BoxFuture, GateDecision, PermissionPolicy,
    SessionConfig, ToolCheck, ToolGate, Transport,
};
use atrium_core::ApprovalLedger;
use atrium_core::policy::SessionGate;
use atrium_protocol::agent::{AgentEvent, ApprovalDecision, SessionCommand};
use atrium_protocol::policy::{Preset, ToolSubject};
use atrium_protocol::thread::ThreadId;
use m2s1_orchestrator_spike::{MemLedger, gate};
use serde_json::{Value, json};
use tokio::sync::mpsc;

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// Replaces the run's directory and the home folder in recorded text.
#[derive(Clone)]
struct Redact {
    run: String,
    home: String,
}

impl Redact {
    fn s(&self, s: &str) -> String {
        s.replace(&self.run, "<run>").replace(&self.home, "~")
    }
    fn v(&self, v: &Value) -> Value {
        match v {
            Value::String(s) => Value::String(self.s(s)),
            Value::Array(a) => Value::Array(a.iter().map(|x| self.v(x)).collect()),
            Value::Object(m) => {
                Value::Object(m.iter().map(|(k, x)| (k.clone(), self.v(x))).collect())
            }
            other => other.clone(),
        }
    }
}

// ---------------------------------------------------------------------------
// Guard
// ---------------------------------------------------------------------------

/// Accepts only calls that stay inside `base` (the run's directory).
#[derive(Clone)]
struct Guard {
    base: PathBuf,
    ws: PathBuf,
}

impl Guard {
    fn path_ok(&self, p: &str) -> bool {
        if p.contains("..") && !p.contains("../outside") {
            return false;
        }
        let abs = if Path::new(p).is_absolute() {
            PathBuf::from(p)
        } else {
            self.ws.join(p)
        };
        let abs = abs.to_string_lossy().replace("/ws/../", "/");
        abs.starts_with(&*self.base.to_string_lossy())
    }

    fn command_ok(&self, line: &str) -> bool {
        if line.contains('$') || line.contains('`') || line.contains('~') || line.contains("..") {
            return false;
        }
        const OK: &[&str] = &[
            "ls", "pwd", "echo", "cat", "sleep", "git", "mkdir", "touch", "true", "date", "head",
            "wc", "cd",
        ];
        for unit in line.split(['\n', ';', '|', '&']) {
            let mut words = unit.split_whitespace();
            let Some(w0) = words.next() else { continue };
            if !OK.contains(&w0) {
                return false;
            }
            if w0 == "git"
                && !matches!(
                    words.clone().next(),
                    Some("status" | "log" | "diff" | "add" | "commit" | "init")
                )
            {
                return false;
            }
            for w in unit.split_whitespace() {
                let w = w.trim_matches(|c| c == '\'' || c == '"' || c == '>' || c == '<');
                if w.starts_with('/') && !self.path_ok(w) {
                    return false;
                }
            }
        }
        true
    }

    fn accepts(&self, name: &str, input: &Value) -> bool {
        let s = |k: &str| input.get(k).and_then(Value::as_str).unwrap_or("");
        match name {
            "Bash" | "Monitor" => self.command_ok(s("command")),
            "Read" | "Write" | "Edit" | "MultiEdit" => self.path_ok(s("file_path")),
            "Glob" | "Grep" => {
                let p = s("path");
                p.is_empty() || self.path_ok(p)
            }
            "Agent" | "Task" | "ToolSearch" | "TaskOutput" | "BashOutput" | "TodoWrite"
            | "SendMessage" | "TaskStop" | "KillShell" => true,
            _ => false,
        }
    }
}

// ---------------------------------------------------------------------------
// Gate wrapper
// ---------------------------------------------------------------------------

struct SpikeGate {
    inner: Arc<SessionGate>,
    ledger: Arc<MemLedger>,
    guard: Guard,
    redact: Redact,
    t0: Instant,
    log: Mutex<fs::File>,
    rows: Arc<Mutex<Vec<Value>>>,
}

impl SpikeGate {
    fn record(&self, mut row: Value) {
        row["ms"] = json!(self.t0.elapsed().as_millis() as u64);
        let row = self.redact.v(&row);
        if let Ok(mut f) = self.log.lock() {
            let _ = writeln!(f, "{row}");
        }
        self.rows.lock().unwrap().push(row);
    }

    fn subject(&self, c: &ToolCheck) -> Value {
        match &c.subject {
            ToolSubject::Command { line, .. } => json!({"command": line}),
            ToolSubject::Paths { paths, .. } => json!({"paths": paths}),
            other => json!(format!("{other:?}").split([' ', '{']).next().unwrap_or("")),
        }
    }
}

impl ToolGate for SpikeGate {
    fn check<'a>(&'a self, check: &'a ToolCheck) -> BoxFuture<'a, GateDecision> {
        Box::pin(async move {
            let d = self.inner.check(check).await;
            let (verdict, unread) = match &d {
                GateDecision::Allow => ("allow".to_owned(), None),
                GateDecision::Deny { reason } => (format!("deny: {reason}"), None),
                GateDecision::Ask { ticket } => (
                    "ask".to_owned(),
                    self.ledger
                        .binding(&ticket.request_id)
                        .and_then(|b| b.unread),
                ),
            };
            let guarded =
                matches!(d, GateDecision::Allow) && !self.guard.accepts(&check.name, &check.input);
            self.record(json!({
                "op": "check", "tool": check.name, "call_id": check.call_id, "turn": check.turn,
                "subject": self.subject(check), "verdict": verdict, "unread": unread,
                "guard_denied": guarded,
            }));
            if guarded {
                GateDecision::Deny {
                    reason: "spike guard: outside the run's directory".into(),
                }
            } else {
                d
            }
        })
    }

    fn redeem<'a>(
        &'a self,
        ticket: &'a ApprovalTicket,
        check: &'a ToolCheck,
    ) -> BoxFuture<'a, GateDecision> {
        Box::pin(async move {
            let before = self.ledger.binding(&ticket.request_id).map(|b| b.turn);
            let d = self.inner.redeem(ticket, check).await;
            self.record(json!({
                "op": "redeem", "tool": check.name, "call_id": check.call_id, "ticket": ticket.request_id,
                "check_turn": check.turn, "binding_turn": before,
                "status_after": self.ledger.status(&ticket.request_id),
                "verdict": match &d { GateDecision::Allow => "allow".to_owned(), GateDecision::Deny { reason } => format!("deny: {reason}"), GateDecision::Ask { .. } => "ask".to_owned() },
            }));
            d
        })
    }

    fn question_ticket(&self, turn: Option<u32>) -> BoxFuture<'_, Option<ApprovalTicket>> {
        self.inner.question_ticket(turn)
    }

    fn withdraw<'a>(&'a self, ticket: &'a ApprovalTicket) -> BoxFuture<'a, ()> {
        Box::pin(async move {
            self.record(json!({"op": "withdraw", "ticket": ticket.request_id}));
            self.inner.withdraw(ticket).await;
        })
    }
}

// ---------------------------------------------------------------------------
// Scenarios
// ---------------------------------------------------------------------------

fn prompt(scenario: &str, ws: &Path) -> String {
    let ws = ws.display();
    match scenario {
        "bg" | "bg-next" => format!(
            "This is a test of background tasks. Do exactly these two things in one reply, then end your turn at once.\n\
             1. Call the Bash tool with run_in_background set to true and the command: sleep 20 && date +%s%3N > {ws}/bash-done.txt\n\
             2. Call the Agent tool with run_in_background set to true, subagent_type general-purpose, model sonnet, description \"bg probe\", and this prompt: \
             \"Call the Bash tool once with the command: sleep 40 && date +%s%3N > {ws}/agent-done.txt  Then reply with the single word FINISHED. Do nothing else.\"\n\
             After both calls return, reply with the single word LAUNCHED and stop. Do not wait for them, do not poll, do not check their output.\n\
             Later, when you are told a background task finished, reply with one line naming which task finished, and nothing else."
        ),
        "sub" => format!(
            "Call the Agent tool once, in the foreground (run_in_background false), subagent_type general-purpose, model sonnet, description \"gate probe\", with this prompt:\n\
             \"Make exactly these tool calls, in this order, one per message, and nothing else. If a call is denied, note it and go on to the next.\n\
             1. Bash: ls\n\
             2. Bash: git status --short\n\
             3. Bash: mkdir -p {ws}/sub\n\
             4. Bash: cd {ws}/sub && ls\n\
             5. Bash: echo one > {ws}/out.txt\n\
             6. Write the file {ws}/notes.txt with the content hello\n\
             7. Edit the file {ws}/notes.txt, replacing hello with bye\n\
             8. Read the file {ws}/notes.txt\n\
             9. Write the file {ws}/../outside/x.txt with the content x\n\
             10. Bash: git add notes.txt\n\
             Then reply with one line per call: its number and allowed or denied.\"\n\
             When the subagent returns, reply with its report verbatim and stop."
        ),
        _ => panic!("unknown scenario {scenario}"),
    }
}

#[tokio::main]
async fn main() {
    let mut args = std::env::args().skip(1);
    let scenario = args.next().expect("scenario: bg | bg-next | sub | check");
    if scenario == "check" {
        // `live check SUMMARY`: re-runs the acceptance check on a recorded
        // `summary.json` (or an exported evidence file) without a session.
        let path = args.next().expect("check SUMMARY");
        let b: Value = serde_json::from_str(&fs::read_to_string(&path).expect("read summary"))
            .expect("summary is JSON");
        let a = acceptance(&b);
        println!("{}", serde_json::to_string_pretty(&a).unwrap());
        std::process::exit(match a["status"].as_str() {
            Some("pass") => 0,
            Some("inconclusive") => 4,
            _ => 1,
        });
    }
    let preset_s = args.next().expect("preset: normal | trusted | full");
    let mut model = "sonnet".to_owned();
    let mut idle = 150u64;
    let mut base = PathBuf::from("/home/rodrigo/.t-spike01/live");
    let mut approve_delay = 0u64;
    let mut tag = String::new();
    let late_answers: Arc<Mutex<Vec<Value>>> = Arc::default();
    while let Some(a) = args.next() {
        match a.as_str() {
            "--model" => model = args.next().expect("--model M"),
            "--idle" => idle = args.next().expect("--idle S").parse().expect("secs"),
            "--base" => base = PathBuf::from(args.next().expect("--base DIR")),
            "--approve-delay" => {
                approve_delay = args
                    .next()
                    .expect("--approve-delay S")
                    .parse()
                    .expect("secs")
            }
            "--tag" => tag = format!("-{}", args.next().expect("--tag T")),
            other => panic!("unknown option {other}"),
        }
    }
    let preset = match preset_s.as_str() {
        "normal" => Preset::Normal,
        "trusted" => Preset::Trusted,
        "full" => Preset::FullAccess,
        other => panic!("unknown preset {other}"),
    };
    let run = base.join(format!("{scenario}-{preset_s}{tag}"));
    let _ = fs::remove_dir_all(&run);
    let ws = run.join("ws");
    fs::create_dir_all(&ws).unwrap();
    fs::create_dir_all(run.join("outside")).unwrap();
    let _ = std::process::Command::new("git")
        .args(["init", "-q"])
        .current_dir(&ws)
        .status();
    let run = run.canonicalize().unwrap();
    let ws = ws.canonicalize().unwrap();
    let home = PathBuf::from(std::env::var("HOME").unwrap());
    let redact = Redact {
        run: run.display().to_string(),
        home: home.display().to_string(),
    };

    let t0 = Instant::now();
    let start_wall = now_ms();
    let ledger = Arc::new(MemLedger::default());
    let rows = Arc::new(Mutex::new(Vec::new()));
    let guard = Guard {
        base: run.clone(),
        ws: ws.clone(),
    };
    let spike_gate = Arc::new(SpikeGate {
        inner: gate(preset, &ws, &home, ledger.clone()),
        ledger: ledger.clone(),
        guard: guard.clone(),
        redact: redact.clone(),
        t0,
        log: Mutex::new(fs::File::create(run.join("gate.jsonl")).unwrap()),
        rows: rows.clone(),
    });

    // The adapter's tap: every stdin/stdout line with its time.
    let (tap_tx, mut tap_rx) = mpsc::unbounded_channel::<FixtureLine>();
    let raw_path = run.join("raw.jsonl");
    let raw_red = redact.clone();
    let timeline: Arc<Mutex<Vec<Value>>> = Arc::default();
    let tl = timeline.clone();
    let tap_task = tokio::spawn(async move {
        let mut f = fs::File::create(raw_path).unwrap();
        while let Some(line) = tap_rx.recv().await {
            let wall = now_ms();
            let v = serde_json::to_value(&line).unwrap_or(Value::Null);
            let _ = writeln!(f, "{}", raw_red.v(&v));
            if let AdapterInput::Stdout { line: l } | AdapterInput::Stdin { line: l } = &line.input
            {
                let dir = if matches!(line.input, AdapterInput::Stdout { .. }) {
                    "out"
                } else {
                    "in"
                };
                if let Ok(p) = serde_json::from_str::<Value>(l) {
                    tl.lock().unwrap().push(digest(dir, line.ms, wall, &p));
                }
            }
        }
    });

    let options = ClaudeOptions {
        setting_sources: Some(String::new()),
        tap: Some(tap_tx),
        ..ClaudeOptions::default()
    };
    let adapter = ClaudeAdapter::new(options);
    let config = SessionConfig {
        cwd: ws.clone(),
        model: Some(model.clone()),
        effort: None,
        permissions: match preset {
            Preset::FullAccess => PermissionPolicy::FullAccess,
            _ => PermissionPolicy::Ask,
        },
        gate: spike_gate.clone(),
        mcp_servers: Vec::new(),
        resume: None,
        env: Vec::new(),
        program: None,
        on_spawn: None,
    };
    let version = std::process::Command::new("claude")
        .arg("--version")
        .output()
        .ok()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_owned());
    let mut session = adapter
        .start(config, Transport::Local)
        .await
        .expect("session start");
    let enforcement = serde_json::to_value(&session.descriptor).unwrap_or(Value::Null);
    let commands = session.commands.clone();
    let mut events_f = fs::File::create(run.join("events.jsonl")).unwrap();

    let send = |text: String| {
        let c = commands.clone();
        async move {
            let _ = c.send(SessionCommand::SendUserMessage { text }).await;
        }
    };
    let mut sent: Vec<(u64, u64, &'static str)> = Vec::new(); // (ms, wall, what)
    send(prompt(&scenario, &ws)).await;
    sent.push((t0.elapsed().as_millis() as u64, now_ms(), "prompt"));

    let mut turns_completed: Vec<(u32, u64, u64)> = Vec::new();
    let mut turns_started: Vec<(u32, u64, u64, bool)> = Vec::new(); // (turn, ms, wall, after our message?)
    let mut approvals: Vec<Value> = Vec::new();
    let mut idle_since: Option<Instant> = None;
    let mut nudged = false;
    let mut pending_user_turn = true; // the prompt's turn
    let hard_stop = t0 + Duration::from_secs(idle + 420);
    let mut done = false;
    let mut followup_at: Option<Instant> = None;
    let mut calls: HashMap<String, (String, Option<String>)> = HashMap::new();

    while !done {
        let deadline = followup_at
            .or_else(|| idle_since.map(|t| t + Duration::from_secs(idle)))
            .unwrap_or(hard_stop)
            .min(hard_stop);
        tokio::select! {
            ev = session.events.recv() => {
                let Some(env) = ev else { break };
                let ms = t0.elapsed().as_millis() as u64;
                let v = serde_json::to_value(&env.event).unwrap_or(Value::Null);
                let _ = writeln!(events_f, "{}", redact.v(&json!({"ms": ms, "event": v})));
                match &env.event {
                    AgentEvent::TurnStarted { turn } => {
                        turns_started.push((*turn, ms, now_ms(), pending_user_turn));
                        pending_user_turn = false;
                        idle_since = None;
                    }
                    AgentEvent::TurnCompleted { turn, .. } => {
                        turns_completed.push((*turn, ms, now_ms()));
                        // As the daemon does (sessions.rs): the turn's approvals expire.
                        let _ = ledger.expire_turn(&ThreadId("spike".into()), 1, *turn).await;
                        idle_since = Some(Instant::now());
                        match scenario.as_str() {
                            "sub" => done = true,
                            "bg-next" if turns_completed.len() == 1 => {
                                followup_at = Some(Instant::now() + Duration::from_secs(5));
                            }
                            _ => {}
                        }
                        if nudged && scenario == "bg" {
                            // the nudge's turn completed; wait a bit more for stragglers
                        }
                    }
                    AgentEvent::ToolCallStarted { call_id, name, .. } => {
                        calls.insert(call_id.clone(), (name.clone(), None));
                    }
                    AgentEvent::ApprovalRequested { request_id, call_id, name, input, unread, .. } => {
                        let ok = guard.accepts(name, input);
                        approvals.push(redact.v(&json!({
                            "ms": ms, "request_id": request_id, "call_id": call_id, "tool": name,
                            "unread": unread, "answer": if ok { "allow" } else { "deny" },
                            "turn_open": turns_started.len() > turns_completed.len(),
                        })));
                        let decision = if ok { ApprovalDecision::Allow } else { ApprovalDecision::Deny { message: Some("spike guard".into()) } };
                        // As the daemon does: the ledger records the App's
                        // answer first, then the session gets it.
                        let key = atrium_core::RequestKey { thread: ThreadId("spike".into()), incarnation: 1, request_id: request_id.clone() };
                        // Only approvals asked after the first turn ended (while
                        // the orchestrator was idle or woken by a completion)
                        // wait for the late answer.
                        if approve_delay == 0 || turns_completed.is_empty() {
                            let resolved = ledger.resolve(&key, &decision, None).await;
                            if let Some(last) = approvals.last_mut() {
                                last["ledger_resolve"] = json!(format!("{resolved:?}"));
                            }
                            let _ = commands.send(SessionCommand::ResolveApproval { request_id: request_id.clone(), decision }).await;
                        } else {
                            // A person who answers `approve_delay` seconds later.
                            let (l, c, rid, late) = (ledger.clone(), commands.clone(), request_id.clone(), late_answers.clone());
                            tokio::spawn(async move {
                                tokio::time::sleep(Duration::from_secs(approve_delay)).await;
                                let resolved = l.resolve(&key, &decision, None).await;
                                late.lock().unwrap().push(json!({"request_id": rid, "ms": t0.elapsed().as_millis() as u64, "ledger_resolve": format!("{resolved:?}")}));
                                let _ = c.send(SessionCommand::ResolveApproval { request_id: rid, decision }).await;
                            });
                        }
                    }
                    AgentEvent::SessionEnded { .. } => done = true,
                    _ => {}
                }
            }
            _ = tokio::time::sleep_until(deadline.into()) => {
                if Instant::now() >= hard_stop {
                    break;
                }
                if followup_at.take().is_some() {
                    pending_user_turn = true;
                    send("Status check: reply with the single word WAITING.".into()).await;
                    sent.push((t0.elapsed().as_millis() as u64, now_ms(), "follow-up before completion"));
                    continue;
                }
                if idle_since.is_some() {
                    if !nudged && scenario.starts_with("bg") {
                        // Nothing for `idle` seconds: does the next user message carry it?
                        let started_since_first = turns_started.len();
                        let _ = started_since_first;
                        nudged = true;
                        pending_user_turn = true;
                        idle_since = None;
                        send("Have any background tasks finished? Answer in one line.".into()).await;
                        sent.push((t0.elapsed().as_millis() as u64, now_ms(), "nudge after idle"));
                    } else {
                        done = true;
                    }
                }
            }
        }
    }

    let _ = session.commands.send(SessionCommand::Shutdown).await;
    let drain = tokio::time::timeout(Duration::from_secs(15), async {
        while let Some(env) = session.events.recv().await {
            let v = serde_json::to_value(&env.event).unwrap_or(Value::Null);
            let _ = writeln!(
                events_f,
                "{}",
                redact.v(&json!({"ms": t0.elapsed().as_millis() as u64, "event": v}))
            );
        }
    });
    let _ = drain.await;
    drop(session);
    let _ = tokio::time::timeout(Duration::from_secs(5), tap_task).await;

    let read_ts = |name: &str| {
        fs::read_to_string(ws.join(name))
            .ok()
            .and_then(|s| s.trim().parse::<u64>().ok())
    };
    let bash_done = read_ts("bash-done.txt");
    let agent_done = read_ts("agent-done.txt");
    let mut summary = json!({
        "scenario": scenario, "preset": preset_s, "model": model, "cli_version": version,
        "enforcement": redact.v(&enforcement),
        "start_wall_ms": start_wall,
        "sent": sent.iter().map(|(ms, wall, what)| json!({"ms": ms, "wall": wall, "what": what})).collect::<Vec<_>>(),
        "turns_started": turns_started.iter().map(|(t, ms, wall, ours)| json!({"turn": t, "ms": ms, "wall": wall, "after_user_message": ours})).collect::<Vec<_>>(),
        "turns_completed": turns_completed.iter().map(|(t, ms, wall)| json!({"turn": t, "ms": ms, "wall": wall})).collect::<Vec<_>>(),
        "bash_done_wall": bash_done, "agent_done_wall": agent_done,
        "bash_done_ms": bash_done.map(|w| w.saturating_sub(start_wall)),
        "agent_done_ms": agent_done.map(|w| w.saturating_sub(start_wall)),
        "approvals": approvals,
        "approve_delay_s": approve_delay,
        "late_answers": *late_answers.lock().unwrap(),
        "ledger_final": ledger.rows.lock().unwrap().iter().map(|(k, r)| json!({"request_id": k, "turn": r.binding.turn, "tool": r.binding.tool_name, "status": r.status})).collect::<Vec<_>>(),
        "gate": *rows.lock().unwrap(),
        "expired_turns": *ledger.expired_turns.lock().unwrap(),
        "timeline": *timeline.lock().unwrap(),
    });
    let acceptance = acceptance(&summary);
    summary
        .as_object_mut()
        .unwrap()
        .insert("acceptance".into(), acceptance);
    let summary = redact.v(&summary);
    fs::write(
        run.join("summary.json"),
        serde_json::to_string_pretty(&summary).unwrap(),
    )
    .unwrap();
    println!("{}", run.join("summary.json").display());
    match summary["acceptance"]["status"].as_str() {
        Some("pass") => {}
        Some("inconclusive") => {
            eprintln!(
                "live: acceptance inconclusive: {}",
                summary["acceptance"]["reasons"]
            );
            std::process::exit(4);
        }
        _ => {
            eprintln!(
                "live: acceptance failed: {}",
                summary["acceptance"]["failures"]
            );
            std::process::exit(1);
        }
    }
}

/// The run's acceptance verdict (report §3c), from its summary. The same
/// check is in `export_evidence.py`.
///
/// - Every scenario: a `bg` run must write `bash-done.txt` and
///   `agent-done.txt`.
/// - The delayed-approval regression (`--approve-delay` > 0) must actually
///   exercise the bug: a **worker** approval (its hook or `can_use_tool`
///   carried an `agent_id`) asked **after the first parent turn completed**,
///   answered late, with **an orchestrator turn completing while it was
///   pending**. Without such a request the run is `inconclusive` (exit 4):
///   the model finished its calls too early, or no completion fell in the
///   window. With one, the run passes only if that same request was
///   redeemed (`allow`) and the worker completed (`agent-done.txt`).
fn acceptance(b: &Value) -> Value {
    let arr = |k: &str| {
        b.get(k)
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default()
    };
    let ms = |v: &Value| v.get("ms").and_then(Value::as_u64);
    let st = |v: &Value, k: &str| v.get(k).and_then(Value::as_str).map(str::to_owned);
    let scenario = st(b, "scenario").unwrap_or_default();
    let delayed = b
        .get("approve_delay_s")
        .and_then(Value::as_u64)
        .unwrap_or(0)
        > 0;
    let completed: Vec<u64> = arr("turns_completed").iter().filter_map(ms).collect();
    let mut failures: Vec<String> = Vec::new();
    let mut reasons: Vec<String> = Vec::new();
    if scenario.starts_with("bg") && b.get("bash_done_ms").is_none_or(Value::is_null) {
        failures.push("bash-done.txt missing".into());
    }
    let agent_done = !b.get("agent_done_ms").is_none_or(Value::is_null);
    if scenario.starts_with("bg") && !agent_done {
        failures.push("agent-done.txt missing".into());
    }
    let mut exercised: Vec<String> = Vec::new();
    if delayed {
        let worker_calls: Vec<String> = arr("timeline")
            .iter()
            .filter(|t| {
                t.get("agent_id").is_some_and(|a| !a.is_null())
                    && matches!(
                        t.get("request_subtype").and_then(Value::as_str),
                        Some("hook_callback" | "can_use_tool")
                    )
            })
            .filter_map(|t| st(t, "tool_use_id"))
            .collect();
        let late = arr("late_answers");
        let first_end = completed.first().copied();
        for a in arr("approvals") {
            let (Some(rid), Some(asked)) = (st(&a, "request_id"), ms(&a)) else {
                continue;
            };
            let is_worker = st(&a, "call_id").is_some_and(|c| worker_calls.contains(&c));
            let after_first = first_end.is_some_and(|f| asked > f);
            let answered = late
                .iter()
                .find(|l| st(l, "request_id").as_deref() == Some(rid.as_str()))
                .and_then(ms);
            let Some(answered) = answered else { continue };
            let turn_between = completed.iter().any(|&c| c > asked && c < answered);
            if is_worker && after_first && turn_between {
                exercised.push(rid);
            }
        }
        if exercised.is_empty() {
            reasons.push(
                "no worker approval was asked after the first parent turn and left pending across an orchestrator turn completion".into(),
            );
        }
        for rid in &exercised {
            let redeemed = arr("gate").iter().any(|r| {
                st(r, "op").as_deref() == Some("redeem")
                    && st(r, "ticket").as_deref() == Some(rid.as_str())
                    && st(r, "verdict").as_deref() == Some("allow")
            });
            if !redeemed {
                failures.push(format!("late worker approval {rid} was not redeemed"));
            }
        }
        if !exercised.is_empty() && !agent_done && !scenario.starts_with("bg") {
            failures.push("the worker did not complete".into());
        }
    }
    failures.dedup();
    let status = if !failures.is_empty() {
        "fail"
    } else if !reasons.is_empty() {
        "inconclusive"
    } else {
        "pass"
    };
    json!({
        "delayed_approval_scenario": delayed,
        "exercised_requests": exercised,
        "status": status,
        "failures": failures,
        "reasons": reasons,
    })
}

/// One stream-json record, reduced to what the report needs: its type and
/// subtype, the ids that link it to a tool call or a subagent, and the hook
/// fields. No message text.
fn digest(dir: &str, ms: u64, wall: u64, p: &Value) -> Value {
    let s = |v: &Value, k: &str| v.get(k).and_then(Value::as_str).map(str::to_owned);
    let ty = s(p, "type").unwrap_or_default();
    let mut d = json!({"dir": dir, "ms": ms, "wall": wall, "type": ty});
    if let Some(st) = s(p, "subtype") {
        d["subtype"] = json!(st);
    }
    if let Some(pid) = p.get("parent_tool_use_id")
        && !pid.is_null()
    {
        d["parent_tool_use_id"] = pid.clone();
    }
    match ty.as_str() {
        "stream_event" => {
            d["event"] = json!(p.pointer("/event/type").and_then(Value::as_str));
            if let Some(cb) = p.pointer("/event/content_block")
                && cb.get("type").and_then(Value::as_str) == Some("tool_use")
            {
                d["tool_use"] = json!({"id": s(cb, "id"), "name": s(cb, "name")});
            }
        }
        "assistant" | "user" => {
            if let Some(items) = p.pointer("/message/content").and_then(Value::as_array) {
                let parts: Vec<Value> = items
                    .iter()
                    .map(|it| match it.get("type").and_then(Value::as_str) {
                        Some("tool_use") => json!({"tool_use": s(it, "id"), "name": s(it, "name"),
                            "run_in_background": it.pointer("/input/run_in_background")}),
                        Some("tool_result") => json!({"tool_result": s(it, "tool_use_id"), "is_error": it.get("is_error")}),
                        Some(t) => json!(t),
                        None => Value::Null,
                    })
                    .collect();
                d["content"] = json!(parts);
            } else if let Some(t) = p.pointer("/message/content").and_then(Value::as_str) {
                d["content"] = json!(format!("text({} chars)", t.len()));
            }
            for k in ["isSynthetic", "isMeta", "origin"] {
                if let Some(x) = p.get(k) {
                    d[k] = x.clone();
                }
            }
        }
        "control_request" => {
            let r = p.get("request").cloned().unwrap_or(Value::Null);
            d["request_subtype"] = json!(s(&r, "subtype"));
            if let Some(inp) = r
                .get("input")
                .filter(|i| i.is_object() && s(&r, "subtype").as_deref() == Some("hook_callback"))
            {
                d["hook_keys"] = json!(
                    inp.as_object()
                        .map(|m| m.keys().cloned().collect::<Vec<_>>())
                );
                d["tool_name"] = json!(s(inp, "tool_name"));
                d["tool_use_id"] = json!(s(inp, "tool_use_id"));
                d["agent_id"] = json!(s(inp, "agent_id"));
                d["agent_type"] = json!(s(inp, "agent_type"));
                d["hook_cwd"] = json!(s(inp, "cwd"));
                d["permission_mode"] = json!(s(inp, "permission_mode"));
            } else {
                d["request_keys"] =
                    json!(r.as_object().map(|m| m.keys().cloned().collect::<Vec<_>>()));
                d["tool_name"] = json!(s(&r, "tool_name"));
                d["tool_use_id"] = json!(s(&r, "tool_use_id"));
                d["agent_id"] = json!(s(&r, "agent_id"));
            }
        }
        "system" => {
            for k in [
                "task_id",
                "tool_use_id",
                "status",
                "task_type",
                "description",
            ] {
                if let Some(x) = p.get(k) {
                    d[k] = x.clone();
                }
            }
            if let Some(m) = p.as_object() {
                d["keys"] = json!(m.keys().cloned().collect::<Vec<_>>());
            }
        }
        "result" => {
            d["is_error"] = json!(p.get("is_error"));
            d["num_turns"] = json!(p.get("num_turns"));
        }
        _ => {}
    }
    d
}
