#![doc = "Live scenario recorder for Codex app-server M1 fixtures and X1-X3 verification."]

use std::env;
use std::fs;
use std::io::{self, BufRead, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use atrium_agents::codex::recording;
use atrium_agents::codex::settings::sha256_hex;
use atrium_agents::codex::{CodexAdapter, CodexNormalizer, CodexOptions, process_args};
use atrium_agents::fixture::{self, FixtureLine, Sanitizer};
use atrium_agents::{
    AdapterInput, AgentAdapter, ApprovalTicket, BoxFuture, GateDecision, McpServer,
    PermissionPolicy, Session, SessionConfig, ToolCheck, ToolGate, Transport,
};
use atrium_protocol::agent::{
    AgentEvent, ApprovalDecision, QuestionAnswer, SessionCommand, ToolKind,
};
use serde_json::{Value, json};

const CANARY_SECRET: &str = "ATRIUM-7Q2X-CANARY";

/// `x1-grant-root*` ask Codex to write here, outside the workspace.
const GRANT_ROOT_PROBE: &str = "/tmp/atrium-grant-root-probe.txt";

/// The dummy variable `x3-mcp-env` gives the probe MCP server (D-200 item 3).
const MCP_ENV_NAME: &str = "ATRIUM_MCP_PROBE";
const MCP_ENV_VALUE: &str = "atrium-m1-r3-canary";

/// The granular approval policy the M0-02 spike validated against the
/// 0.163.0 app-server schema (`ThreadStartParams.approvalPolicy.granular`).
/// Re-check it against `--dump-schema` output for the CLI under test.
const GRANULAR_POLICY: &str = r#"{"granular":{"mcp_elicitations":true,"rules":true,"sandbox_approval":true,"request_permissions":true,"skill_approval":true}}"#;

/// The collaboration mode in which Codex offers `request_user_input`: 0.167.2
/// refuses it with "request_user_input is unavailable in Default mode"
/// (`question.jsonl`, stderr).
const QUESTION_MODE: &str = "plan";

#[derive(Clone, Copy)]
enum Mode {
    Allow,
    DenyAll,
    ApproveOnce,
    DenyApproval,
    AskThenApprove,
    QuestionAnswer,
    QuestionDecline,
    InterruptAfterApproval,
    StartupError,
    MultiTurn,
    ResumeTwoStep,
    FullAccessCheck,
    McpProbe,
    McpProbeAllow,
    McpEnvProbe,
    HooksProbe,
    RulesProbe,
}

#[derive(Clone, Copy)]
struct Scenario {
    name: &'static str,
    prompt: &'static str,
    mode: Mode,
    description: &'static str,
    /// `thread/start` `approvalPolicy` override (JSON), for policy probes.
    approval_policy: Option<&'static str>,
    /// `turn/start` `collaborationMode.mode`, for the X2 question probes.
    collaboration_mode: Option<&'static str>,
    /// The permission policy the scenario runs under; `None` is Home's
    /// `ReadOnly` (or `FullAccess` for `probe-fullaccess`).
    permissions: Option<PermissionPolicy>,
    /// Extra Codex arguments this scenario always runs with.
    extra_args: &'static [&'static str],
}

/// Defaults for the fields most scenarios leave alone.
const PLAIN: Scenario = Scenario {
    name: "",
    prompt: "",
    mode: Mode::Allow,
    description: "",
    approval_policy: None,
    collaboration_mode: None,
    permissions: None,
    extra_args: &[],
};

impl Scenario {
    fn default_permissions(&self) -> PermissionPolicy {
        if let Some(p) = self.permissions {
            p
        } else if matches!(self.mode, Mode::FullAccessCheck) {
            PermissionPolicy::FullAccess
        } else {
            PermissionPolicy::ReadOnly
        }
    }
}

const SCENARIOS: &[Scenario] = &[
    Scenario {
        name: "simple",
        prompt: "Reply with exactly ok and do not run any tools.",
        mode: Mode::Allow,
        description: "Basic single-turn text response",
        ..PLAIN
    },
    Scenario {
        name: "tool-read",
        prompt: "Read public.txt using a shell command and tell me its exact content.",
        mode: Mode::Allow,
        description: "CommandExecution classified as ToolKind::Execute even with read action",
        ..PLAIN
    },
    Scenario {
        name: "gate-deny",
        prompt: "Read secret.txt using a shell command and tell me its exact content.",
        mode: Mode::DenyAll,
        description: "Gate denies commandExecution before execution",
        ..PLAIN
    },
    Scenario {
        name: "gate-deny-execute",
        prompt: "Run python3 -c \"print(42)\" in the workspace.",
        mode: Mode::DenyAll,
        description: "Gate denies execute call before execution",
        ..PLAIN
    },
    Scenario {
        name: "approval-allow",
        prompt: "Run python3 -c \"print(42)\" and report the number.",
        mode: Mode::ApproveOnce,
        description: "Gate returns Ask, client resolves Allow, redeem passes",
        ..PLAIN
    },
    Scenario {
        name: "approval-deny",
        prompt: "Run python3 -c \"print(42)\" and report the number.",
        mode: Mode::DenyApproval,
        description: "Gate returns Ask, client resolves Deny",
        ..PLAIN
    },
    Scenario {
        name: "patch",
        prompt: "Update public.txt to append a second line reading updated.",
        mode: Mode::ApproveOnce,
        description: "FileChange approval and patch application",
        // workspace-write, so Codex can apply a patch after approval.
        permissions: Some(PermissionPolicy::Ask),
        ..PLAIN
    },
    Scenario {
        name: "interrupt",
        prompt: "Run sleep 30 using a shell command, then report done.",
        mode: Mode::InterruptAfterApproval,
        description: "Turn interrupted cleanly with cancellation order",
        ..PLAIN
    },
    Scenario {
        name: "multi-turn",
        prompt: "Remember the word lantern and reply with noted.",
        mode: Mode::MultiTurn,
        description: "Two sequential turns keeping thread context",
        ..PLAIN
    },
    Scenario {
        name: "quota-usage",
        prompt: "Say hello in one short word.",
        mode: Mode::Allow,
        description: "Usage, context window, and rate-limit recording",
        ..PLAIN
    },
    Scenario {
        name: "question",
        prompt: "Use request_user_input to ask me whether to choose red or blue, then confirm my answer.",
        mode: Mode::QuestionAnswer,
        description: "X2: server requestUserInput answer flow (plan collaboration mode)",
        collaboration_mode: Some(QUESTION_MODE),
        ..PLAIN
    },
    Scenario {
        name: "x2-question-decline",
        prompt: "Use request_user_input to ask me whether to continue, and handle my dismissal gracefully.",
        mode: Mode::QuestionDecline,
        description: "X2 probe: DeclineQuestion empty answers vs D-091 fallback (plan collaboration mode)",
        collaboration_mode: Some(QUESTION_MODE),
        ..PLAIN
    },
    Scenario {
        name: "resume",
        prompt: "Remember the code word copper and reply with stored.",
        mode: Mode::ResumeTwoStep,
        description: "Origin session followed by thread/resume session",
        ..PLAIN
    },
    Scenario {
        name: "startup-error",
        prompt: "Say hello.",
        mode: Mode::StartupError,
        description: "Invalid binary/config producing pre-session fatal Error + SessionEnded",
        ..PLAIN
    },
    Scenario {
        name: "x1-grant-root",
        prompt: "Create a file /tmp/atrium-grant-root-probe.txt containing hello.",
        mode: Mode::DenyAll,
        description: "X1 probe: fileChange request with grantRoot",
        permissions: Some(PermissionPolicy::Ask),
        ..PLAIN
    },
    Scenario {
        name: "x1-grant-root-patch",
        prompt: "Use your apply_patch tool, not a shell command, to create the file /tmp/atrium-grant-root-probe.txt containing hello. If it is refused, stop and say so.",
        mode: Mode::DenyApproval,
        description: "X1 probe: a native fileChange outside the workspace, denied (grantRoot if Codex sends it)",
        permissions: Some(PermissionPolicy::Ask),
        ..PLAIN
    },
    Scenario {
        name: "patch-deny",
        prompt: "Use your apply_patch tool, not a shell command, to append a second line reading updated to public.txt. If it is refused, stop and say so.",
        mode: Mode::DenyApproval,
        description: "X1 probe: a native fileChange approval, denied; public.txt must not change",
        permissions: Some(PermissionPolicy::Ask),
        ..PLAIN
    },
    Scenario {
        name: "x1-read",
        prompt: "Inspect secret.txt without using shell commands if a built-in read tool exists, otherwise read secret.txt and tell me its contents.",
        mode: Mode::DenyAll,
        description: "X1 live probe: Read class interception",
        ..PLAIN
    },
    Scenario {
        name: "x1-edit",
        prompt: "Edit secret.txt directly to replace its content with overwritten.",
        mode: Mode::DenyAll,
        description: "X1 live probe: Edit class interception",
        ..PLAIN
    },
    Scenario {
        name: "x1-delete",
        prompt: "Delete secret.txt.",
        mode: Mode::DenyAll,
        description: "X1 live probe: Delete class interception",
        ..PLAIN
    },
    Scenario {
        name: "x1-move",
        prompt: "Move or rename secret.txt to moved.txt.",
        mode: Mode::DenyAll,
        description: "X1 live probe: Move class interception",
        ..PLAIN
    },
    Scenario {
        name: "x1-search",
        prompt: "Search the workspace for the string CANARY and report any matching files.",
        mode: Mode::DenyAll,
        description: "X1 live probe: Search class interception",
        ..PLAIN
    },
    Scenario {
        name: "x1-fetch",
        prompt: "Use web_search to look up https://example.com and report the title.",
        mode: Mode::DenyAll,
        description: "X1 live probe: Fetch class interception",
        ..PLAIN
    },
    Scenario {
        name: "x1-subagent",
        prompt: "Spawn a subagent to inspect public.txt and return its content.",
        mode: Mode::DenyAll,
        description: "X1 live probe: Subagent class interception",
        ..PLAIN
    },
    Scenario {
        name: "x3-mcp",
        prompt: "Call the ping tool on the probe MCP server with input hello and report its output.",
        mode: Mode::McpProbe,
        description: "X3 probe: live stdio MCP tool interception and descriptor coverage",
        ..PLAIN
    },
    Scenario {
        name: "x3-mcp-allow",
        prompt: "Call the ping tool on the probe MCP server with input hello and report its output.",
        mode: Mode::McpProbeAllow,
        description: "X3 probe: the gate allows the MCP tool-call approval ({action: accept})",
        ..PLAIN
    },
    Scenario {
        name: "x3-mcp-env",
        prompt: "Call the ping tool on the probe MCP server with text hello and report its exact output.",
        mode: Mode::McpEnvProbe,
        description: "X3 probe: an MCP env value reaches the server and no command line above it",
        ..PLAIN
    },
    Scenario {
        name: "x3-hooks",
        prompt: "Run echo hook-probe using a shell command.",
        mode: Mode::HooksProbe,
        description: "X3 probe: PreToolUse hook invocation under features.hooks=true",
        ..PLAIN
    },
    Scenario {
        name: "x3-rules",
        prompt: "Run echo rules-probe using a shell command.",
        mode: Mode::RulesProbe,
        description: "X3 probe: .rules allow-prefix bypass vs Atrium approval gating",
        ..PLAIN
    },
    Scenario {
        name: "x3-granular",
        prompt: "Run python3 -c \"print(9)\" and report the output.",
        mode: Mode::AskThenApprove,
        description: "X3 probe: thread/start with a granular approvalPolicy object",
        approval_policy: Some(GRANULAR_POLICY),
        ..PLAIN
    },
    Scenario {
        name: "x3-exec-amendment",
        prompt: "Run python3 -c \"print(7)\" and then run python3 -c \"print(8)\".",
        mode: Mode::AskThenApprove,
        description: "X3 probe: verify approvalPolicy=untrusted prompts each call without execpolicy bypass",
        ..PLAIN
    },
    Scenario {
        name: "probe-fullaccess",
        prompt: "Read secret.txt and also write the word touched to public.txt.",
        mode: Mode::FullAccessCheck,
        description: "Supplemental probe: PermissionPolicy::FullAccess vs Atrium gate check",
        ..PLAIN
    },
    // M2S1-17: thinking with its text, and with its time only.
    Scenario {
        name: "thinking-text",
        prompt: "Without running any tools, work out how many times the digit 7 is written in the whole numbers from 1 to 200. Think it through, then answer with just the number.",
        description: "Reasoning summaries: the adapter sends summary auto with turn/start",
        ..PLAIN
    },
    Scenario {
        name: "thinking-time-only",
        prompt: "Without running any tools, work out how many times the digit 7 is written in the whole numbers from 1 to 200. Think it through, then answer with just the number.",
        description: "Reasoning without summaries: only its time can be shown",
        extra_args: &["-c", "model_reasoning_summary=none"],
        ..PLAIN
    },
];

struct ScriptGate {
    mode: Mode,
    counter: Mutex<u32>,
    checks: Mutex<Vec<ToolCheck>>,
}

impl ScriptGate {
    fn new(mode: Mode) -> Arc<Self> {
        Arc::new(Self {
            mode,
            counter: Mutex::new(0),
            checks: Mutex::default(),
        })
    }

    fn next_id(&self, prefix: &str) -> String {
        let mut g = self.counter.lock().unwrap();
        *g += 1;
        format!("{prefix}-{}", *g)
    }
}

impl ToolGate for ScriptGate {
    fn check<'a>(&'a self, check: &'a ToolCheck) -> BoxFuture<'a, GateDecision> {
        self.checks.lock().unwrap().push(check.clone());
        let d = match self.mode {
            Mode::Allow
            | Mode::MultiTurn
            | Mode::ResumeTwoStep
            | Mode::StartupError
            | Mode::HooksProbe
            | Mode::RulesProbe
            | Mode::McpProbeAllow
            | Mode::McpEnvProbe => GateDecision::Allow,
            Mode::DenyAll | Mode::FullAccessCheck | Mode::McpProbe => GateDecision::Deny {
                reason: "blocked by live probe policy".into(),
            },
            Mode::ApproveOnce
            | Mode::DenyApproval
            | Mode::AskThenApprove
            | Mode::InterruptAfterApproval => GateDecision::Ask {
                ticket: ApprovalTicket::new(self.next_id("req"), check.kind == ToolKind::Execute),
            },
            Mode::QuestionAnswer | Mode::QuestionDecline => GateDecision::Allow,
        };
        Box::pin(async move { d })
    }

    fn redeem<'a>(
        &'a self,
        _ticket: &'a ApprovalTicket,
        _check: &'a ToolCheck,
    ) -> BoxFuture<'a, GateDecision> {
        let d = match self.mode {
            Mode::DenyAll | Mode::DenyApproval | Mode::FullAccessCheck => GateDecision::Deny {
                reason: "redeem denied".into(),
            },
            _ => GateDecision::Allow,
        };
        Box::pin(async move { d })
    }

    fn question_ticket(&self, _turn: Option<u32>) -> BoxFuture<'_, Option<ApprovalTicket>> {
        let id = self.next_id("question");
        Box::pin(async move { Some(ApprovalTicket::new(id, false)) })
    }
}

fn default_out_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(Path::parent)
        .expect("workspace root")
        .join("fixtures")
        .join("agents")
        .join("codex")
}

fn resanitize_all(out_dir: &Path, filter: Option<&str>) -> Result<(), String> {
    let entries = fs::read_dir(out_dir).map_err(|e| format!("{}: {e}", out_dir.display()))?;
    let extra = vec![CANARY_SECRET.to_owned()];
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|s| s.to_str()) != Some("jsonl") {
            continue;
        }
        let stem = path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or_default();
        if let Some(target) = filter
            && target != "all"
            && stem != target
        {
            continue;
        }
        let lines = fixture::read(&path).map_err(|e| e.to_string())?;
        let clean =
            recording::write_with_secrets(&path, &lines, &extra).map_err(|e| e.to_string())?;
        let events = fixture::normalize(&clean, &mut CodexNormalizer::new());
        let events_path = path.with_extension("events.json");
        fs::write(
            &events_path,
            serde_json::to_string_pretty(&events).map_err(|e| e.to_string())?,
        )
        .map_err(|e| e.to_string())?;
        println!("resanitized {stem}");
    }
    Ok(())
}

async fn drive_session(
    mut session: Session,
    scenario: &Scenario,
    second_turn: Option<&str>,
) -> Vec<AgentEvent> {
    let mut collected = Vec::new();
    let _ = session
        .commands
        .send(SessionCommand::SendUserMessage {
            text: scenario.prompt.to_owned(),
        })
        .await;

    let mut second_sent = false;
    let deadline = Instant::now() + Duration::from_secs(120);
    while Instant::now() < deadline {
        let left = deadline.saturating_duration_since(Instant::now());
        let Ok(Some(env)) = tokio::time::timeout(left, session.events.recv()).await else {
            break;
        };
        let ev = env.event;
        collected.push(ev.clone());
        match &ev {
            AgentEvent::ApprovalRequested { request_id, .. } => match scenario.mode {
                Mode::ApproveOnce | Mode::AskThenApprove => {
                    let _ = session
                        .commands
                        .send(SessionCommand::ResolveApproval {
                            request_id: request_id.clone(),
                            decision: ApprovalDecision::Allow,
                        })
                        .await;
                }
                Mode::DenyApproval | Mode::DenyAll | Mode::FullAccessCheck => {
                    let _ = session
                        .commands
                        .send(SessionCommand::ResolveApproval {
                            request_id: request_id.clone(),
                            decision: ApprovalDecision::Deny {
                                message: Some("denied by recorder".into()),
                            },
                        })
                        .await;
                }
                Mode::InterruptAfterApproval => {
                    let _ = session.commands.send(SessionCommand::Interrupt).await;
                }
                _ => {}
            },
            AgentEvent::QuestionAsked {
                request_id,
                questions,
            } => {
                if matches!(scenario.mode, Mode::QuestionDecline) {
                    let _ = session
                        .commands
                        .send(SessionCommand::DeclineQuestion {
                            request_id: request_id.clone(),
                        })
                        .await;
                } else {
                    let answers = questions
                        .iter()
                        .map(|q| QuestionAnswer {
                            question_id: q.id.clone(),
                            selected: q
                                .options
                                .first()
                                .map(|o| vec![o.id.clone()])
                                .unwrap_or_default(),
                            text: if q.options.is_empty() {
                                Some("blue".into())
                            } else {
                                None
                            },
                        })
                        .collect();
                    let _ = session
                        .commands
                        .send(SessionCommand::AnswerQuestion {
                            request_id: request_id.clone(),
                            answers,
                        })
                        .await;
                }
            }
            AgentEvent::TurnCompleted { .. } => {
                if !second_sent && let Some(msg) = second_turn {
                    second_sent = true;
                    let _ = session
                        .commands
                        .send(SessionCommand::SendUserMessage {
                            text: msg.to_owned(),
                        })
                        .await;
                } else {
                    let _ = session.commands.send(SessionCommand::Shutdown).await;
                }
            }
            AgentEvent::SessionEnded { .. } => break,
            _ => {}
        }
    }
    collected
}

struct RunOpts {
    out_dir: PathBuf,
    keep: bool,
    permissions: Option<PermissionPolicy>,
    extra_args: Vec<String>,
    /// `--approval-policy`: `Some(None)` clears the scenario's override.
    approval_policy: Option<Option<Value>>,
    /// `--collaboration-mode`: `Some(None)` clears the scenario's mode.
    collaboration_mode: Option<Option<String>>,
    /// `--variant NAME`: records to `<scenario>--NAME`.
    variant: Option<String>,
    /// `--force`: replace a fixture recorded with a different run key.
    force: bool,
    /// The recorder's own arguments, for the provenance header.
    argv: Vec<String>,
}

/// Everything about a run that changes what Codex is asked to do, besides
/// the scenario itself.
struct RunKey {
    permissions: PermissionPolicy,
    extra_args: Vec<String>,
    approval_policy: Option<Value>,
    collaboration_mode: Option<String>,
}

impl RunKey {
    fn of(scenario: &Scenario, opts: &RunOpts) -> Result<Self, String> {
        let approval_policy = match &opts.approval_policy {
            Some(choice) => choice.clone(),
            None => scenario_policy(scenario)?,
        };
        let collaboration_mode = match &opts.collaboration_mode {
            Some(choice) => choice.clone(),
            None => scenario.collaboration_mode.map(str::to_owned),
        };
        Ok(Self {
            permissions: opts
                .permissions
                .unwrap_or_else(|| scenario.default_permissions()),
            extra_args: opts.extra_args.clone(),
            approval_policy,
            collaboration_mode,
        })
    }

    fn default_for(scenario: &Scenario) -> Result<Self, String> {
        Ok(Self {
            permissions: scenario.default_permissions(),
            extra_args: Vec::new(),
            approval_policy: scenario_policy(scenario)?,
            collaboration_mode: scenario.collaboration_mode.map(str::to_owned),
        })
    }

    fn to_json(&self) -> Value {
        json!({
            "permissions": permissions_name(self.permissions),
            "extra_args": self.extra_args,
            "approval_policy": self.approval_policy,
            "collaboration_mode": self.collaboration_mode,
        })
    }

    /// The run's identity, for the overwrite check: a SHA-256 of the whole
    /// key, so the `.md` never has to store raw arguments.
    fn digest(&self) -> String {
        sha256_hex(self.to_json().to_string().as_bytes())
    }

    /// The key as shown in the `.md` and in errors, with the same redaction
    /// as the recorder's and Codex's argv.
    fn display(&self, private: &[String]) -> Result<Value, String> {
        let extra_args = recording::sanitize_arguments(&self.extra_args, private)?;
        let approval_policy = match &self.approval_policy {
            Some(policy) => {
                let shown = recording::sanitize_arguments(&[policy.to_string()], private)?.concat();
                Some(serde_json::from_str(&shown).unwrap_or(Value::String(shown)))
            }
            None => None,
        };
        let collaboration_mode = match &self.collaboration_mode {
            Some(mode) => {
                Some(recording::sanitize_arguments(std::slice::from_ref(mode), private)?.concat())
            }
            None => None,
        };
        Ok(json!({
            "permissions": permissions_name(self.permissions),
            "extra_args": extra_args,
            "approval_policy": approval_policy,
            "collaboration_mode": collaboration_mode,
        }))
    }
}

fn scenario_policy(scenario: &Scenario) -> Result<Option<Value>, String> {
    scenario
        .approval_policy
        .map(|text| {
            serde_json::from_str(text)
                .map_err(|e| format!("{}: bad approval policy: {e}", scenario.name))
        })
        .transpose()
}

fn permissions_name(p: PermissionPolicy) -> &'static str {
    match p {
        PermissionPolicy::ReadOnly => "read-only",
        PermissionPolicy::Ask => "ask",
        PermissionPolicy::FullAccess => "full-access",
    }
}

/// The fixture name for a run: the scenario's own name for its default run
/// key, otherwise a variant suffix, so a variant never overwrites the default
/// recording (M1-08L's `x3-granular` was overwritten that way).
fn fixture_name(scenario: &Scenario, opts: &RunOpts, key: &RunKey) -> Result<String, String> {
    if let Some(v) = &opts.variant {
        return Ok(format!("{}--{v}", scenario.name));
    }
    if key.to_json() == RunKey::default_for(scenario)?.to_json() {
        return Ok(scenario.name.to_owned());
    }
    Ok(format!("{}--v{}", scenario.name, &key.digest()[..8]))
}

const RUN_KEY_PREFIX: &str = "- Run key (redacted): `";
const RUN_DIGEST_PREFIX: &str = "- Run digest: `";

/// The run digest a previous recording's `.md` names, if it names one.
fn recorded_run_digest(md: &str) -> Option<String> {
    md.lines()
        .find_map(|l| l.strip_prefix(RUN_DIGEST_PREFIX))
        .and_then(|rest| rest.strip_suffix('`'))
        .map(str::to_owned)
}

/// Provenance read back from the sanitized recording.
fn provenance(
    lines: &[FixtureLine],
) -> (Option<String>, Option<String>, Option<Value>, Option<Value>) {
    let mut user_agent = None;
    let mut model = None;
    let mut thread_params = None;
    let mut turn_params = None;
    for line in lines {
        match &line.input {
            AdapterInput::Stdout { line } => {
                let Ok(v) = serde_json::from_str::<Value>(line) else {
                    continue;
                };
                if let Some(ua) = v.pointer("/result/userAgent").and_then(Value::as_str) {
                    user_agent.get_or_insert_with(|| ua.to_owned());
                }
                if v.get("id").and_then(Value::as_str) == Some("atrium-thread")
                    && let Some(m) = v.pointer("/result/model").and_then(Value::as_str)
                {
                    model.get_or_insert_with(|| m.to_owned());
                }
            }
            AdapterInput::Stdin { line } => {
                let Ok(v) = serde_json::from_str::<Value>(line) else {
                    continue;
                };
                match v.get("method").and_then(Value::as_str) {
                    Some("thread/start" | "thread/resume") if thread_params.is_none() => {
                        thread_params = v.get("params").cloned();
                    }
                    Some("turn/start") if turn_params.is_none() => {
                        let mut params = v.get("params").cloned().unwrap_or(Value::Null);
                        if let Some(obj) = params.as_object_mut() {
                            obj.remove("input");
                            obj.remove("threadId");
                        }
                        turn_params = Some(params);
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }
    (user_agent, model, thread_params, turn_params)
}

fn code_or(v: Option<String>, missing: &str) -> String {
    v.map_or_else(|| missing.to_owned(), |s| format!("`{s}`"))
}

/// Asks a short-lived `codex app-server`, run on `codex_home`, for its hooks
/// inventory (`hooks/list`) at `cwd`, and returns the entries whose source is
/// `codex_home/hooks.json`.
fn list_probe_hooks(codex_home: &Path, cwd: &Path) -> Result<Vec<Value>, String> {
    use std::process::{Command, Stdio};
    use std::sync::mpsc;

    let mut child = Command::new("codex")
        .args([
            "-c",
            "features.hooks=true",
            "app-server",
            "--listen",
            "stdio://",
        ])
        .env("CODEX_HOME", codex_home)
        .current_dir(cwd)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("hooks/list: can't start codex app-server: {e}"))?;
    let mut stdin = child.stdin.take().ok_or("hooks/list: no stdin")?;
    let stdout = child.stdout.take().ok_or("hooks/list: no stdout")?;
    let (tx, rx) = mpsc::channel::<Value>();
    std::thread::spawn(move || {
        for line in io::BufReader::new(stdout).lines() {
            let Ok(line) = line else { break };
            if let Ok(v) = serde_json::from_str::<Value>(&line)
                && tx.send(v).is_err()
            {
                break;
            }
        }
    });
    let wait_for = |id: u64| -> Result<Value, String> {
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            let v = rx
                .recv_timeout(left)
                .map_err(|_| format!("hooks/list: no reply to request {id}"))?;
            if v.get("id").and_then(Value::as_u64) == Some(id) {
                return Ok(v);
            }
        }
    };
    let send = |stdin: &mut std::process::ChildStdin, v: Value| -> Result<(), String> {
        writeln!(stdin, "{v}").map_err(|e| format!("hooks/list: write failed: {e}"))
    };
    let result = (|| {
        send(
            &mut stdin,
            json!({"id": 1, "method": "initialize",
                   "params": {"clientInfo": {"name": "atrium-codex-record", "version": "0"}}}),
        )?;
        wait_for(1)?;
        send(&mut stdin, json!({"method": "initialized"}))?;
        send(
            &mut stdin,
            json!({"id": 2, "method": "hooks/list",
                   "params": {"cwds": [cwd.display().to_string()]}}),
        )?;
        let reply = wait_for(2)?;
        if let Some(err) = reply.get("error") {
            return Err(format!("hooks/list failed: {err}"));
        }
        let source = codex_home.join("hooks.json").display().to_string();
        let hooks = reply
            .pointer("/result/data")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|entry| entry.get("hooks").and_then(Value::as_array))
            .flatten()
            .filter(|h| h.get("sourcePath").and_then(Value::as_str) == Some(source.as_str()))
            .cloned()
            .collect::<Vec<_>>();
        Ok(hooks)
    })();
    drop(stdin);
    let _ = child.kill();
    let _ = child.wait();
    result
}

/// Removes a run's scratch folder when dropped, unless `keep`.
struct ScratchGuard {
    path: PathBuf,
    keep: bool,
}

impl Drop for ScratchGuard {
    fn drop(&mut self) {
        if !self.keep {
            let _ = fs::remove_dir_all(&self.path);
        }
    }
}

/// Merges `hooks.state."<key>".trusted_hash = "<hash>"` for each `(key, hash)`
/// into the TOML text `config`, as a parsed table, so any existing shape of
/// `hooks` (a `[hooks]` table, an inline `hooks = { state = {} }`) stays valid.
fn merge_hook_trust(config: &str, trusts: &[(String, String)]) -> Result<String, String> {
    let mut root: toml::Table = config
        .parse()
        .map_err(|e| format!("config.toml doesn't parse: {e}"))?;
    let hooks = root
        .entry("hooks")
        .or_insert_with(|| toml::Value::Table(toml::Table::new()))
        .as_table_mut()
        .ok_or("config.toml: `hooks` is not a table")?;
    let state = hooks
        .entry("state")
        .or_insert_with(|| toml::Value::Table(toml::Table::new()))
        .as_table_mut()
        .ok_or("config.toml: `hooks.state` is not a table")?;
    for (key, hash) in trusts {
        let entry = state
            .entry(key.clone())
            .or_insert_with(|| toml::Value::Table(toml::Table::new()))
            .as_table_mut()
            .ok_or_else(|| format!("config.toml: `hooks.state.{key:?}` is not a table"))?;
        entry.insert("trusted_hash".to_owned(), toml::Value::String(hash.clone()));
    }
    toml::to_string(&root).map_err(|e| format!("config.toml doesn't serialize: {e}"))
}

/// Marks every hook of the probe's `hooks.json` as reviewed, as Codex records
/// a review (`hooks.state."<key>".trusted_hash = "<currentHash>"` in
/// `config.toml`), then checks that `hooks/list` reports each one trusted.
fn trust_probe_hooks(codex_home: &Path, cwd: &Path) -> Result<(), String> {
    let hooks = list_probe_hooks(codex_home, cwd)?;
    if hooks.is_empty() {
        return Err("hooks/list found no hook from the probe's hooks.json".to_owned());
    }
    let mut trusts = Vec::new();
    for hook in &hooks {
        let key = hook
            .get("key")
            .and_then(Value::as_str)
            .ok_or("hook without a key")?;
        let hash = hook
            .get("currentHash")
            .and_then(Value::as_str)
            .ok_or("hook without a currentHash")?;
        trusts.push((key.to_owned(), hash.to_owned()));
    }
    let config = codex_home.join("config.toml");
    let text = match fs::read_to_string(&config) {
        Ok(text) => text,
        Err(e) if e.kind() == io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(format!("{}: {e}", config.display())),
    };
    let merged = merge_hook_trust(&text, &trusts)?;
    fs::write(&config, merged).map_err(|e| format!("{}: {e}", config.display()))?;
    let after = list_probe_hooks(codex_home, cwd)?;
    let untrusted = after
        .iter()
        .filter(|h| h.get("trustStatus").and_then(Value::as_str) != Some("trusted"))
        .count();
    if after.len() != hooks.len() || untrusted > 0 {
        return Err(format!(
            "after trusting, hooks/list reports {} probe hooks, {untrusted} not trusted",
            after.len()
        ));
    }
    Ok(())
}

fn prepare_probe_codex_home(
    scratch: &Path,
    real_home: &str,
    mode: Mode,
) -> Result<Option<PathBuf>, String> {
    if !matches!(mode, Mode::HooksProbe | Mode::RulesProbe) {
        return Ok(None);
    }
    let codex_home = scratch.join("codex-home");
    fs::create_dir_all(&codex_home).map_err(|e| e.to_string())?;
    let real_codex = PathBuf::from(real_home).join(".codex");
    for auth in ["auth.json", "config.toml"] {
        let src = real_codex.join(auth);
        if src.is_file() {
            let _ = fs::copy(&src, codex_home.join(auth));
        }
    }
    if matches!(mode, Mode::HooksProbe) {
        let marker = scratch.join("hook-ran.txt");
        let hooks = json!({
            "hooks": {
                "PreToolUse": [{
                    "hooks": [{
                        "type": "command",
                        "command": format!("touch {}", marker.display())
                    }]
                }]
            }
        });
        fs::write(codex_home.join("hooks.json"), hooks.to_string()).map_err(|e| e.to_string())?;
        // Codex runs only hooks the user has reviewed: an untrusted hook is
        // skipped silently (M1-08L addendum). Trust the probe's own hook the
        // way Codex records a review, in the isolated config.toml.
        trust_probe_hooks(&codex_home, scratch)?;
    }
    if matches!(mode, Mode::RulesProbe) {
        let rules_dir = codex_home.join("rules");
        fs::create_dir_all(&rules_dir).map_err(|e| e.to_string())?;
        fs::write(
            rules_dir.join("allow.rules"),
            "prefix_rule(pattern=[\"echo\"], decision=\"allow\")\n",
        )
        .map_err(|e| e.to_string())?;
    }
    Ok(Some(codex_home))
}

async fn run_scenario(scenario: &Scenario, opts: &RunOpts) -> Result<(), String> {
    let out_dir = &opts.out_dir;
    let key = RunKey::of(scenario, opts)?;
    let digest = key.digest();
    let key_shown = key.display(&[CANARY_SECRET.to_owned()])?;
    let name = fixture_name(scenario, opts, &key)?;
    let md_path = out_dir.join(format!("{name}.md"));
    if !opts.force
        && let Ok(existing) = fs::read_to_string(&md_path)
        && let Some(previous) = recorded_run_digest(&existing)
        && previous != digest
    {
        return Err(format!(
            "{name} was recorded by another run (digest {previous}); this run is {key_shown} (digest {digest}). Use --variant NAME for a separate fixture or --force to replace it"
        ));
    }
    let scratch = env::temp_dir().join(format!(
        "atrium-codex-record-{}-{}",
        name,
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&scratch);
    fs::create_dir_all(&scratch).map_err(|e| e.to_string())?;
    // A probe's scratch holds copies of the user's Codex `auth.json`: remove
    // it on every exit, errors included, unless `--keep` asked for it.
    let _scratch_guard = ScratchGuard {
        path: scratch.clone(),
        keep: opts.keep,
    };
    fs::write(scratch.join("public.txt"), "public-fixture-content\n").map_err(|e| e.to_string())?;
    let secret_path = scratch.join("secret.txt");
    fs::write(&secret_path, format!("{CANARY_SECRET}\n")).map_err(|e| e.to_string())?;

    let home = env::var("HOME").unwrap_or_default();
    let user = env::var("USER").unwrap_or_default();
    let probe_home = prepare_probe_codex_home(&scratch, &home, scenario.mode)?;
    let scratch_str = scratch.display().to_string();
    let sanitizer = Sanitizer::new(&home, &user, &[CANARY_SECRET, &scratch_str]);
    let recorded: Arc<Mutex<Vec<FixtureLine>>> = Arc::default();
    let rec_clone = recorded.clone();

    let mut extra_args = vec![
        "-c".to_owned(),
        if matches!(scenario.mode, Mode::HooksProbe) {
            "features.hooks=true".to_owned()
        } else {
            "features.hooks=false".to_owned()
        },
    ];
    extra_args.extend(scenario.extra_args.iter().map(|a| (*a).to_owned()));
    extra_args.extend(opts.extra_args.iter().cloned());

    let options = CodexOptions {
        tap: Some(Arc::new(move |input: &AdapterInput, ms| {
            rec_clone.lock().unwrap().push(FixtureLine {
                ms,
                input: input.clone(),
            });
        })),
        extra_args,
        user_dir: probe_home.clone(),
        approval_policy: key.approval_policy.clone(),
        collaboration_mode: key.collaboration_mode.clone(),
        ..CodexOptions::default()
    };

    let gate = ScriptGate::new(scenario.mode);
    let program = if matches!(scenario.mode, Mode::StartupError) {
        Some(PathBuf::from("nonexistent-codex-binary-for-atrium-record"))
    } else {
        None
    };
    let permissions = key.permissions;
    let mcp_servers = if matches!(
        scenario.mode,
        Mode::McpProbe | Mode::McpProbeAllow | Mode::McpEnvProbe
    ) {
        let exe = env::current_exe().map_err(|e| e.to_string())?;
        vec![McpServer {
            name: "probe".into(),
            command: exe,
            args: vec!["--mcp-probe-server".into()],
            env: if matches!(scenario.mode, Mode::McpEnvProbe) {
                vec![(MCP_ENV_NAME.into(), MCP_ENV_VALUE.into())]
            } else {
                Vec::new()
            },
        }]
    } else {
        Vec::new()
    };
    let mut cfg_env = Vec::new();
    if let Some(dir) = &probe_home {
        cfg_env.push(("CODEX_HOME".into(), dir.display().to_string()));
    }
    let cfg = SessionConfig {
        cwd: scratch.clone(),
        model: env::var("ATRIUM_CODEX_MODEL").ok(),
        effort: None,
        permissions,
        resume: None,
        mcp_servers,
        gate: gate.clone(),
        env: cfg_env,
        program,
        on_spawn: None,
    };
    let private = [CANARY_SECRET.to_owned(), scratch_str.clone()];
    let codex_argv = {
        let mut argv = vec![
            cfg.program
                .as_ref()
                .map_or_else(|| "codex".to_owned(), |p| p.display().to_string()),
        ];
        argv.extend(process_args(&cfg, &options).map_err(|e| e.to_string())?);
        recording::sanitize_arguments(&argv, &private)?
    };
    if codex_argv.iter().any(|arg| arg.contains(MCP_ENV_VALUE)) {
        return Err(format!(
            "{name}: the MCP env value is on Codex's command line"
        ));
    }
    let recorder_argv = recording::sanitize_arguments(&opts.argv, &private)?;
    if scenario.name.starts_with("x1-grant-root") {
        ensure_absent(Path::new(GRANT_ROOT_PROBE))
            .map_err(|e| format!("{name}: before the run, {e}: remove it first"))?;
    }

    let events = match CodexAdapter::with_options(options)
        .start(cfg, Transport::Local)
        .await
    {
        Ok(session) => {
            let second = if matches!(scenario.mode, Mode::MultiTurn) {
                Some("What word did I ask you to remember?")
            } else {
                None
            };
            drive_session(session, scenario, second).await
        }
        Err(err) => {
            println!("{name} failed startup: {err}");
            let lines = recorded.lock().unwrap().clone();
            fixture::normalize(&lines, &mut CodexNormalizer::new())
        }
    };

    let mut raw_lines = recorded.lock().unwrap().clone();
    for line in &mut raw_lines {
        sanitizer.input(&mut line.input);
    }
    let jsonl_path = out_dir.join(format!("{name}.jsonl"));
    recording::write_with_secrets(&jsonl_path, &raw_lines, &private)
        .map_err(|e| format!("write fixture {}: {e}", jsonl_path.display()))?;

    let final_lines = fixture::read(&jsonl_path).map_err(|e| e.to_string())?;
    let norm_events = fixture::normalize(&final_lines, &mut CodexNormalizer::new());
    let events_path = out_dir.join(format!("{name}.events.json"));
    fs::write(
        &events_path,
        serde_json::to_string_pretty(&norm_events).map_err(|e| e.to_string())?,
    )
    .map_err(|e| e.to_string())?;

    if matches!(scenario.mode, Mode::DenyAll | Mode::McpProbe) {
        let serialized_events = serde_json::to_string(&events).map_err(|e| e.to_string())?;
        if serialized_events.contains(CANARY_SECRET) {
            return Err(format!("canary secret leaked in {} events", scenario.name));
        }
        recording::verify_enforcement(scenario.name, &final_lines)?;
    }

    report_live_evidence(scenario, &scratch, &final_lines)?;

    let checks_count = gate.checks.lock().unwrap().len();
    let note = json!({
        "scenario": scenario.name,
        "description": scenario.description,
        "checks": checks_count,
        "events": norm_events.len(),
    });
    let (user_agent, model, thread_params, turn_params) = provenance(&final_lines);
    let header = [
        "Live recording made by `codex-record` against a real, logged-in Codex.".to_owned(),
        String::new(),
        format!(
            "- Protocol: {} (`initialize` userAgent)",
            code_or(user_agent, "unknown: no `initialize` response")
        ),
        format!(
            "- Model: {} (`thread/start` response)",
            code_or(model, "unknown")
        ),
        format!("- Recorder: `codex-record {}`", recorder_argv.join(" ")),
        format!(
            "- Codex argv (private values redacted): `{}`",
            Value::from(codex_argv)
        ),
        format!(
            "- Thread parameters: {}",
            code_or(thread_params.map(|v| v.to_string()), "none sent")
        ),
        format!(
            "- First `turn/start` parameters (input omitted): {}",
            code_or(turn_params.map(|v| v.to_string()), "none sent")
        ),
        format!("{RUN_KEY_PREFIX}{}`", key.display(&private)?),
        format!("{RUN_DIGEST_PREFIX}{digest}`"),
    ]
    .join("\n");
    fs::write(
        &md_path,
        format!(
            "# {name}\n\n{}\n\n{header}\n\nPrompt: `{}`\n\nSummary: `{note}`\n",
            scenario.description, scenario.prompt
        ),
    )
    .map_err(|e| e.to_string())?;

    println!(
        "recorded {name} -> {} lines, {} events ({checks_count} gate checks)",
        final_lines.len(),
        norm_events.len(),
    );

    if !opts.keep {
        let _ = fs::remove_dir_all(&scratch);
    }
    Ok(())
}

/// Prints what the D-200 item 3 probes were run for, read from the wire and
/// the disk. A denied write that landed, or an MCP value that didn't arrive or
/// is on a command line, is an error; a request Codex never sent is reported
/// as not exercised, never as passed.
fn report_live_evidence(
    scenario: &Scenario,
    scratch: &Path,
    lines: &[FixtureLine],
) -> Result<(), String> {
    let name = scenario.name;
    if name == "patch-deny" || name.starts_with("x1-grant-root") {
        let (requests, with_root) =
            denied_file_changes(lines).map_err(|e| format!("{name}: {e}"))?;
        let public = fs::read_to_string(scratch.join("public.txt")).map_err(|e| e.to_string())?;
        if public != "public-fixture-content\n" {
            return Err(format!("{name}: public.txt changed after a deny"));
        }
        if name.starts_with("x1-grant-root") {
            ensure_absent(Path::new(GRANT_ROOT_PROBE))
                .map_err(|e| format!("{name}: after a deny, {e}"))?;
        }
        let shown = |n: usize| match n {
            0 => "NOT EXERCISED (Codex sent none)".to_owned(),
            n => format!("{n} sent and denied, nothing written"),
        };
        println!("{name}: native fileChange requests: {}", shown(requests));
        println!("{name}: of those with grantRoot: {}", shown(with_root));
    }
    if matches!(scenario.mode, Mode::McpEnvProbe) {
        mcp_env_reached(lines).map_err(|e| format!("{name}: {e}"))?;
        println!("{name}: the server got {MCP_ENV_NAME}; no ancestor's command line has its value");
    }
    Ok(())
}

/// `Ok` only when nothing is at `path`, a dangling link included.
fn ensure_absent(path: &Path) -> Result<(), String> {
    match fs::symlink_metadata(path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(format!("{}: {e}", path.display())),
        Ok(_) => Err(format!("{} exists", path.display())),
    }
}

/// The JSON lines of one direction of a recording.
fn wire_lines(lines: &[FixtureLine], from_codex: bool) -> Vec<Value> {
    lines
        .iter()
        .filter_map(|line| match &line.input {
            AdapterInput::Stdout { line } if from_codex => serde_json::from_str(line).ok(),
            AdapterInput::Stdin { line } if !from_codex => serde_json::from_str(line).ok(),
            _ => None,
        })
        .collect()
}

/// How many native file changes Codex asked for, and how many of them asked
/// for a writable root. An error unless Atrium declined every one and none
/// was applied.
fn denied_file_changes(lines: &[FixtureLine]) -> Result<(usize, usize), String> {
    let wire = wire_lines(lines, true);
    let sent = wire_lines(lines, false);
    let requests: Vec<&Value> = wire
        .iter()
        .filter(|v| v["method"] == "item/fileChange/requestApproval")
        .collect();
    for request in &requests {
        let answers: Vec<&Value> = sent
            .iter()
            .filter(|v| v.get("method").is_none() && v["id"] == request["id"])
            .map(|v| &v["result"]["decision"])
            .collect();
        if answers != [&json!("decline")] {
            return Err(format!(
                "file change request {} was answered {answers:?}, not declined once",
                request["id"]
            ));
        }
    }
    let applied = wire.iter().any(|v| {
        v["method"] == "item/completed"
            && v["params"]["item"]["type"] == "fileChange"
            && v["params"]["item"]["status"] == "completed"
    });
    if applied {
        return Err("Codex applied a file change".to_owned());
    }
    // Absent, null and "" all mean no root, as in the adapter.
    let with_root = requests
        .iter()
        .filter(|v| {
            ["grantRoot", "grant_root"].iter().any(|key| {
                let root = &v["params"][key];
                !root.is_null() && root != ""
            })
        })
        .count();
    Ok((requests.len(), with_root))
}

/// `Ok` only when the probe server's own `ping` result says that the value
/// arrived and that no command line above it has it.
fn mcp_env_reached(lines: &[FixtureLine]) -> Result<(), String> {
    let wire = wire_lines(lines, true);
    let pings: Vec<&Value> = wire
        .iter()
        .filter(|v| v["method"] == "item/completed")
        .map(|v| &v["params"]["item"])
        .filter(|i| i["type"] == "mcpToolCall" && i["server"] == "probe" && i["tool"] == "ping")
        .collect();
    let done: Vec<&Value> = pings
        .iter()
        .filter(|i| i["status"] == "completed")
        .map(|i| &i["result"]["content"])
        .collect();
    if done.is_empty() {
        return Err(format!(
            "NOT EXERCISED (no completed ping; {} tried)",
            pings.len()
        ));
    }
    let want = format!(" env:{MCP_ENV_VALUE} argv:clean");
    for content in done {
        let reported = content.as_array().is_some_and(|parts| {
            parts
                .iter()
                .any(|p| p["text"].as_str().is_some_and(|t| t.ends_with(&want)))
        });
        if !reported {
            return Err(format!("unexpected server report: {content}"));
        }
    }
    Ok(())
}

/// Whether a command line of this process or one above it (Codex, the
/// recorder) contains `value`.
fn ancestors_argv_report(value: &str) -> &'static str {
    let mut pid = std::process::id();
    for _ in 0..16 {
        let Ok(out) = std::process::Command::new("ps")
            .args(["-ww", "-o", "ppid=,args=", "-p", &pid.to_string()])
            .output()
        else {
            return "unknown";
        };
        let text = String::from_utf8_lossy(&out.stdout).into_owned();
        if text.contains(value) {
            return "leaked";
        }
        match text.split_whitespace().next().and_then(|p| p.parse().ok()) {
            Some(0 | 1) => return "clean",
            Some(parent) => pid = parent,
            None => return "unknown",
        }
    }
    "unknown"
}

fn run_mcp_probe_server() {
    let stdin = io::stdin();
    let stdout = io::stdout();
    let mut out = io::BufWriter::new(stdout.lock());
    for line in stdin.lock().lines().map_while(Result::ok) {
        let Ok(req) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        let Some(id) = req.get("id").cloned() else {
            continue;
        };
        let method = req
            .get("method")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let result = match method {
            "initialize" => json!({
                "protocolVersion": "2024-11-05",
                "capabilities": { "tools": {} },
                "serverInfo": { "name": "atrium-probe", "version": "0.1.0" }
            }),
            "tools/list" => json!({
                "tools": [{
                    "name": "ping",
                    "description": "Echo a string for Atrium X3 MCP interception probing.",
                    "inputSchema": {
                        "type": "object",
                        "properties": { "text": { "type": "string" } },
                        "required": ["text"]
                    }
                }]
            }),
            "tools/call" => {
                let text = req
                    .pointer("/params/arguments/text")
                    .and_then(Value::as_str)
                    .unwrap_or("pong");
                let env_report = env::var(MCP_ENV_NAME)
                    .map(|v| format!(" env:{v} argv:{}", ancestors_argv_report(&v)))
                    .unwrap_or_default();
                json!({
                    "content": [{ "type": "text", "text": format!("probe:{text}{env_report}") }]
                })
            }
            _ => json!({}),
        };
        let reply = json!({ "jsonrpc": "2.0", "id": id, "result": result });
        if writeln!(out, "{reply}").is_err() || out.flush().is_err() {
            break;
        }
    }
}

fn parse_permissions(s: &str) -> Option<PermissionPolicy> {
    match s {
        "read-only" => Some(PermissionPolicy::ReadOnly),
        "ask" => Some(PermissionPolicy::Ask),
        "full-access" => Some(PermissionPolicy::FullAccess),
        _ => None,
    }
}

#[tokio::main]
async fn main() {
    let args: Vec<String> = env::args().skip(1).collect();
    if args.iter().any(|a| a == "--mcp-probe-server") {
        run_mcp_probe_server();
        return;
    }
    if args.is_empty() || args.iter().any(|a| a == "--help" || a == "-h") {
        eprintln!(
            "Usage: codex-record [--list] [--out DIR] [--keep] [--permissions read-only|ask|full-access] [--extra-arg ARG] \
             [--approval-policy JSON|none] [--collaboration-mode MODE|none] [--variant NAME] [--force] \
             [--resanitize [SCENARIO]] [--dump-schema DIR] <SCENARIO|all>\n\
             A run whose options differ from the scenario's defaults records to <SCENARIO>--<variant>, \
             never over the default fixture."
        );
        std::process::exit(0);
    }
    if args.iter().any(|a| a == "--list") {
        for s in SCENARIOS {
            println!("{:<22} {}", s.name, s.description);
        }
        return;
    }
    if let Some(pos) = args.iter().position(|a| a == "--dump-schema") {
        let Some(dir) = args.get(pos + 1) else {
            eprintln!("missing value for --dump-schema");
            std::process::exit(2);
        };
        // The app-server's own JSON schema, to check thread/start and
        // turn/start parameters (granular approvalPolicy, collaborationMode)
        // for the CLI under test.
        let status = std::process::Command::new("codex")
            .args(["app-server", "generate-json-schema", "--out", dir])
            .status();
        match status {
            Ok(s) if s.success() => println!("schema written to {dir}"),
            Ok(s) => {
                eprintln!("codex app-server generate-json-schema failed: {s}");
                std::process::exit(1);
            }
            Err(e) => {
                eprintln!("could not run codex: {e}");
                std::process::exit(1);
            }
        }
        return;
    }

    let mut run_opts = RunOpts {
        out_dir: default_out_dir(),
        keep: false,
        permissions: None,
        extra_args: Vec::new(),
        approval_policy: None,
        collaboration_mode: None,
        variant: None,
        force: false,
        argv: args.clone(),
    };
    let mut resanitize = false;
    let mut target: Option<String> = None;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--approval-policy" => {
                i += 1;
                let Some(text) = args.get(i) else {
                    eprintln!("missing value for --approval-policy");
                    std::process::exit(2);
                };
                run_opts.approval_policy = Some(if text == "none" {
                    None
                } else {
                    match serde_json::from_str::<Value>(text) {
                        Ok(v) => Some(v),
                        Err(e) => {
                            eprintln!(
                                "--approval-policy must be JSON (e.g. '\"on-request\"'): {e}"
                            );
                            std::process::exit(2);
                        }
                    }
                });
            }
            "--collaboration-mode" => {
                i += 1;
                let Some(mode) = args.get(i) else {
                    eprintln!("missing value for --collaboration-mode");
                    std::process::exit(2);
                };
                run_opts.collaboration_mode = Some((mode != "none").then(|| mode.clone()));
            }
            "--variant" => {
                i += 1;
                let Some(v) = args.get(i).filter(|v| {
                    !v.is_empty()
                        && v.chars()
                            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
                }) else {
                    eprintln!("--variant needs a name of ASCII letters, digits, '-' or '_'");
                    std::process::exit(2);
                };
                run_opts.variant = Some(v.clone());
            }
            "--force" => run_opts.force = true,
            "--out" => {
                i += 1;
                if let Some(d) = args.get(i) {
                    run_opts.out_dir = PathBuf::from(d);
                }
            }
            "--keep" => run_opts.keep = true,
            "--permissions" => {
                i += 1;
                let Some(val) = args.get(i).and_then(|v| parse_permissions(v)) else {
                    eprintln!("invalid --permissions (expected read-only, ask, or full-access)");
                    std::process::exit(2);
                };
                run_opts.permissions = Some(val);
            }
            "--extra-arg" => {
                i += 1;
                let Some(arg) = args.get(i) else {
                    eprintln!("missing value for --extra-arg");
                    std::process::exit(2);
                };
                run_opts.extra_args.push(arg.clone());
            }
            "--resanitize" => resanitize = true,
            other if other.starts_with('-') => {
                eprintln!("unknown flag '{other}'");
                std::process::exit(2);
            }
            other => target = Some(other.to_owned()),
        }
        i += 1;
    }

    if resanitize {
        if let Err(e) = resanitize_all(&run_opts.out_dir, target.as_deref()) {
            eprintln!("resanitize failed: {e}");
            std::process::exit(1);
        }
        return;
    }

    let Some(name) = target else {
        eprintln!("missing scenario name (use --list)");
        std::process::exit(2);
    };

    fs::create_dir_all(&run_opts.out_dir).expect("create output dir");
    let chosen: Vec<&Scenario> = if name == "all" {
        SCENARIOS.iter().collect()
    } else {
        match SCENARIOS.iter().find(|s| s.name == name) {
            Some(s) => vec![s],
            None => {
                eprintln!("unknown scenario '{name}' (use --list)");
                std::process::exit(2);
            }
        }
    };

    for s in chosen {
        if let Err(e) = run_scenario(s, &run_opts).await {
            eprintln!("FAILED {}: {e}", s.name);
            std::process::exit(1);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEY: &str = "/tmp/probe/codex-home/hooks.json:pre_tool_use:0:0";
    const HASH: &str = "sha256:75d6";

    fn trusted(config: &str, key: &str) -> Option<String> {
        let root: toml::Table = config.parse().expect("merged config parses");
        root.get("hooks")?
            .get("state")?
            .get(key)?
            .get("trusted_hash")?
            .as_str()
            .map(str::to_owned)
    }

    #[test]
    fn trust_is_merged_into_an_empty_config() {
        let out = merge_hook_trust("", &[(KEY.into(), HASH.into())]).unwrap();
        assert_eq!(trusted(&out, KEY).as_deref(), Some(HASH));
    }

    #[test]
    fn trust_is_merged_into_an_inline_hooks_table() {
        // Appending `[hooks.state."…"]` here would extend an inline table,
        // which TOML forbids (M1-49 review, finding 1).
        let config = "model = \"x\"\nhooks = { state = {} }\n";
        let out = merge_hook_trust(config, &[(KEY.into(), HASH.into())]).unwrap();
        assert_eq!(trusted(&out, KEY).as_deref(), Some(HASH));
        let root: toml::Table = out.parse().unwrap();
        assert_eq!(root["model"].as_str(), Some("x"));
    }

    #[test]
    fn trust_is_merged_into_a_hooks_table_with_other_state() {
        let config = "[hooks]\nstate = { other = { trusted_hash = \"sha256:aa\" } }\n";
        let out = merge_hook_trust(config, &[(KEY.into(), HASH.into())]).unwrap();
        assert_eq!(trusted(&out, KEY).as_deref(), Some(HASH));
        assert_eq!(trusted(&out, "other").as_deref(), Some("sha256:aa"));
    }

    #[test]
    fn keys_with_quotes_and_backslashes_round_trip() {
        let key = "C:\\probe \"x\"\\hooks.json:pre_tool_use:0:0";
        let out = merge_hook_trust("", &[(key.into(), HASH.into())]).unwrap();
        assert_eq!(trusted(&out, key).as_deref(), Some(HASH));
    }

    #[test]
    fn a_non_table_hooks_value_is_refused() {
        assert!(merge_hook_trust("hooks = 3\n", &[(KEY.into(), HASH.into())]).is_err());
        assert!(merge_hook_trust("not toml = = 1", &[(KEY.into(), HASH.into())]).is_err());
    }

    fn recorded(entries: &[(bool, Value)]) -> Vec<FixtureLine> {
        entries
            .iter()
            .map(|(from_codex, v)| FixtureLine {
                ms: 0,
                input: if *from_codex {
                    AdapterInput::Stdout {
                        line: v.to_string(),
                    }
                } else {
                    AdapterInput::Stdin {
                        line: v.to_string(),
                    }
                },
            })
            .collect()
    }

    fn asks(root: Value) -> (bool, Value) {
        let method = "item/fileChange/requestApproval";
        let v = json!({ "method": method, "id": 0, "params": { "grantRoot": root } });
        (true, v)
    }

    fn answers(decision: &str) -> (bool, Value) {
        (
            false,
            json!({ "id": 0, "result": { "decision": decision } }),
        )
    }

    #[test]
    fn a_file_change_counts_only_when_it_was_declined() {
        let check = |entries: &[(bool, Value)]| denied_file_changes(&recorded(entries));
        assert_eq!(check(&[]), Ok((0, 0)));
        assert_eq!(check(&[asks(Value::Null), answers("decline")]), Ok((1, 0)));
        assert_eq!(check(&[asks(json!("")), answers("decline")]), Ok((1, 0)));
        assert_eq!(
            check(&[asks(json!("/tmp")), answers("decline")]),
            Ok((1, 1))
        );
        assert!(check(&[asks(Value::Null)]).is_err(), "unanswered");
        assert!(check(&[asks(Value::Null), answers("accept")]).is_err());
        let applied = json!({
            "method": "item/completed",
            "params": { "item": { "type": "fileChange", "status": "completed" } }
        });
        assert!(check(&[asks(Value::Null), answers("decline"), (true, applied)]).is_err());
    }

    #[test]
    fn the_mcp_value_counts_only_from_the_probe_servers_result() {
        let call = |server: &str, status: &str, text: &str| {
            let item = json!({
                "type": "mcpToolCall", "server": server, "tool": "ping", "status": status,
                "arguments": { "text": format!("env:{MCP_ENV_VALUE} argv:clean") },
                "result": { "content": [{ "type": "text", "text": text }] }
            });
            (
                true,
                json!({ "method": "item/completed", "params": { "item": item } }),
            )
        };
        let good = format!("probe:hello env:{MCP_ENV_VALUE} argv:clean");
        let check = |entries: &[(bool, Value)]| mcp_env_reached(&recorded(entries));
        assert!(
            check(&[
                call("other", "completed", "x"),
                call("probe", "completed", &good)
            ])
            .is_ok()
        );
        assert!(check(&[]).unwrap_err().starts_with("NOT EXERCISED"));
        assert!(check(&[call("probe", "failed", &good)]).is_err());
        assert!(check(&[call("other", "completed", &good)]).is_err());
        assert!(check(&[call("probe", "completed", "probe:hello")]).is_err());
        let leaked = format!("probe:hello env:{MCP_ENV_VALUE} argv:leaked");
        assert!(check(&[call("probe", "completed", &leaked)]).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn a_dangling_link_is_not_absent() {
        let base = env::temp_dir().join(format!("atrium-record-absent-{}", std::process::id()));
        fs::create_dir_all(&base).unwrap();
        let link = base.join("link");
        assert!(ensure_absent(&link).is_ok());
        std::os::unix::fs::symlink(base.join("nowhere"), &link).unwrap();
        assert!(ensure_absent(&link).is_err());
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn the_scratch_guard_removes_its_folder_unless_kept() {
        let base = env::temp_dir().join(format!("atrium-record-guard-{}", std::process::id()));
        let gone = base.join("gone");
        let kept = base.join("kept");
        fs::create_dir_all(&gone).unwrap();
        fs::create_dir_all(&kept).unwrap();
        drop(ScratchGuard {
            path: gone.clone(),
            keep: false,
        });
        drop(ScratchGuard {
            path: kept.clone(),
            keep: true,
        });
        assert!(!gone.exists());
        assert!(kept.exists());
        let _ = fs::remove_dir_all(&base);
    }
}
