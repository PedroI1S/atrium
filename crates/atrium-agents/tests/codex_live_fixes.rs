#![doc = "M1-47 regressions for the defects Codex 0.167.2's live checks found (reviews/M1-08L-live-codex.md). \
Every expectation is read from the recorded wire in fixtures/agents/codex/, never from what the code returns."]

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use atrium_agents::codex::normalizer::{LaunchFacts, coverage, coverage_for};
use atrium_agents::codex::settings::sha256_hex;
use atrium_agents::codex::{CodexAdapter, CodexNormalizer, CodexOptions, tools};
use atrium_agents::fixture::{self, FixtureLine};
use atrium_agents::{
    AdapterInput, AgentAdapter, ApprovalTicket, BoxFuture, GateDecision, Normalizer,
    PermissionPolicy, SessionConfig, ToolCheck, ToolGate,
};
use atrium_protocol::agent::{AgentEvent, MessageKind, ToolKind, ToolStatus, TurnOutcome};
use atrium_protocol::policy::{
    ClassCoverage, Coverage, EnforcementDescriptor, ToolClass, ToolSubject,
};
use serde_json::Value;

// ---- fixture helpers ----

fn fixture_path(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(Path::parent)
        .expect("workspace root")
        .join("fixtures")
        .join("agents")
        .join("codex")
        .join(format!("{name}.jsonl"))
}

fn lines(name: &str) -> Vec<FixtureLine> {
    let path = fixture_path(name);
    fixture::read(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

/// Parsed provider stdout line, if `line` is one.
fn stdout(line: &FixtureLine) -> Option<Value> {
    match &line.input {
        AdapterInput::Stdout { line } => serde_json::from_str(line).ok(),
        _ => None,
    }
}

/// Parsed adapter stdin line, if `line` is one.
fn stdin(line: &FixtureLine) -> Option<Value> {
    match &line.input {
        AdapterInput::Stdin { line } => serde_json::from_str(line).ok(),
        _ => None,
    }
}

fn method(v: &Value) -> Option<&str> {
    v.get("method").and_then(Value::as_str)
}

fn is_request(v: &Value) -> bool {
    method(v).is_some() && v.get("id").is_some_and(|id| !id.is_null())
}

fn feed(norm: &mut CodexNormalizer, lines: &[FixtureLine]) -> Vec<AgentEvent> {
    fixture::normalize(lines, norm)
}

fn str_at<'a>(v: &'a Value, pointer: &str) -> &'a str {
    v.pointer(pointer)
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("{pointer} missing in {v}"))
}

fn by_class(cov: &[ClassCoverage], class: ToolClass) -> Vec<(Coverage, Option<String>)> {
    cov.iter()
        .filter(|c| c.class == class)
        .map(|c| (c.coverage, c.evidence.clone()))
        .collect()
}

fn evidence(name: &str) -> Option<String> {
    Some(format!("fixtures/agents/codex/{name}"))
}

// ---- defect 1: a subagent's turn/completed must not end the root turn ----

/// The root thread id, from the `thread/start` response.
fn root_thread(lines: &[FixtureLine]) -> String {
    lines
        .iter()
        .filter_map(stdout)
        .find(|v| v.get("id").and_then(Value::as_str) == Some("atrium-thread"))
        .map(|v| str_at(&v, "/result/thread/id").to_owned())
        .expect("thread/start response")
}

#[test]
fn x1_subagent_child_turn_completed_does_not_end_the_root_turn() {
    let lines = lines("x1-subagent");
    let root = root_thread(&lines);
    let root_turn = lines
        .iter()
        .filter_map(stdout)
        .find(|v| v.get("id").and_then(Value::as_str) == Some("atrium-turn-1"))
        .map(|v| str_at(&v, "/result/turn/id").to_owned())
        .expect("turn/start response");

    // The wire: the child's `turn/completed` is on another thread, and its
    // turn names the root turn as `rootTurnId`. The root turn never completes
    // before the recorder's shutdown.
    let completions: Vec<(usize, Value)> = lines
        .iter()
        .enumerate()
        .filter_map(|(i, l)| stdout(l).map(|v| (i, v)))
        .filter(|(_, v)| method(v) == Some("turn/completed"))
        .collect();
    assert_eq!(completions.len(), 1, "one turn/completed in x1-subagent");
    let (child_done_idx, child_done) = &completions[0];
    let child = str_at(child_done, "/params/threadId").to_owned();
    assert_ne!(child, root);
    assert_eq!(str_at(child_done, "/params/turn/rootTurnId"), root_turn);
    assert_ne!(str_at(child_done, "/params/turn/id"), root_turn);
    let shutdown_idx = lines
        .iter()
        .position(|l| matches!(&l.input, AdapterInput::Command { command } if matches!(command, atrium_protocol::agent::SessionCommand::Shutdown)))
        .expect("recorder shutdown");
    assert!(*child_done_idx < shutdown_idx);

    let mut norm = CodexNormalizer::new();
    let before = feed(&mut norm, &lines[..=*child_done_idx]);
    assert!(
        !before
            .iter()
            .any(|e| matches!(e, AgentEvent::TurnCompleted { .. })),
        "the child's turn/completed closed the root turn: {before:?}"
    );
    assert!(norm.turn_in_flight(), "the root turn is still running");
    assert!(norm.is_subagent_event(&child_done["params"]));

    let after = feed(&mut norm, &lines[*child_done_idx + 1..]);
    let events: Vec<AgentEvent> = before.into_iter().chain(after).collect();

    // The recorder shut down while the root turn was running, so the root
    // turn ends exactly once, at the shutdown, as Interrupted.
    let turns: Vec<&AgentEvent> = events
        .iter()
        .filter(|e| matches!(e, AgentEvent::TurnCompleted { .. }))
        .collect();
    assert_eq!(turns.len(), 1, "{events:?}");
    assert!(matches!(
        turns[0],
        AgentEvent::TurnCompleted {
            turn: 1,
            outcome: TurnOutcome::Interrupted,
            ..
        }
    ));

    // The child's own messages stay with the subagent; the root's show.
    let mut child_messages = Vec::new();
    let mut root_messages = Vec::new();
    for v in lines.iter().filter_map(stdout) {
        if method(&v) == Some("item/completed")
            && v.pointer("/params/item/type").and_then(Value::as_str) == Some("agentMessage")
        {
            let id = str_at(&v, "/params/item/id").to_owned();
            if str_at(&v, "/params/threadId") == child {
                child_messages.push(id);
            } else {
                root_messages.push(id);
            }
        }
    }
    assert!(!child_messages.is_empty() && !root_messages.is_empty());
    for id in &child_messages {
        assert!(
            !events.iter().any(|e| matches!(e,
                AgentEvent::MessageCompleted { message_id, .. } | AgentEvent::MessageDelta { message_id, .. }
                    if message_id == id)),
            "child message {id} leaked into the root turn"
        );
    }
    for id in &root_messages {
        assert!(events.iter().any(|e| matches!(e,
            AgentEvent::MessageCompleted { message_id, kind: MessageKind::Assistant, .. } if message_id == id)));
    }

    // The child's command asked for approval and the gate denied it: it shows
    // in the root turn as a denied Execute call, finished once.
    let request = lines
        .iter()
        .filter_map(stdout)
        .find(is_request)
        .expect("the child's approval request");
    assert_eq!(str_at(&request, "/params/threadId"), child);
    let call = str_at(&request, "/params/itemId").to_owned();
    let denied = lines.iter().any(|l| {
        matches!(&l.input, AdapterInput::Gate { check, decision: GateDecision::Deny { .. } }
            if check.call_id.as_deref() == Some(call.as_str()))
    });
    assert!(denied, "the recorded gate denied {call}");
    assert!(events.iter().any(|e| matches!(e,
        AgentEvent::ToolCallStarted { call_id, kind: ToolKind::Execute, .. } if *call_id == call)));
    let finishes: Vec<&ToolStatus> = events
        .iter()
        .filter_map(|e| match e {
            AgentEvent::ToolCallFinished {
                call_id, status, ..
            } if *call_id == call => Some(status),
            _ => None,
        })
        .collect();
    assert_eq!(finishes, vec![&ToolStatus::Denied]);

    // Every call opened in the root turn is closed exactly once.
    let mut opened: HashMap<String, i32> = HashMap::new();
    for e in &events {
        match e {
            AgentEvent::ToolCallStarted { call_id, .. } => {
                *opened.entry(call_id.clone()).or_default() += 1;
            }
            AgentEvent::ToolCallFinished { call_id, .. } => {
                *opened.entry(call_id.clone()).or_default() -= 1;
            }
            _ => {}
        }
    }
    assert!(opened.values().all(|n| *n == 0), "{opened:?}");
}

// ---- defect 2: the MCP approval subject and call id ----

struct McpApproval {
    method: String,
    params: Value,
    item_id: String,
    item: Value,
    request_idx: usize,
}

/// The elicitation request and the `mcpToolCall` item started before it.
fn x3_mcp_approval(lines: &[FixtureLine]) -> McpApproval {
    let (request_idx, request) = lines
        .iter()
        .enumerate()
        .filter_map(|(i, l)| stdout(l).map(|v| (i, v)))
        .find(|(_, v)| is_request(v) && method(v) == Some(tools::ELICITATION_METHOD))
        .expect("mcpServer/elicitation/request in x3-mcp");
    let item = lines[..request_idx]
        .iter()
        .filter_map(stdout)
        .filter(|v| method(v) == Some("item/started"))
        .map(|v| v["params"]["item"].clone())
        .find(|item| item.get("type").and_then(Value::as_str) == Some("mcpToolCall"))
        .expect("mcpToolCall started before the approval");
    McpApproval {
        method: method(&request).unwrap().to_owned(),
        params: request["params"].clone(),
        item_id: str_at(&item, "/id").to_owned(),
        item,
        request_idx,
    }
}

/// The check the adapter builds for the recorded request: the call id comes
/// from the in-progress item, and the item enriches the payload.
fn x3_mcp_check(approval: &McpApproval, cwd: &str) -> ToolCheck {
    let (name, call_id) =
        tools::approval_request(&approval.method, &approval.params).expect("a tool-call approval");
    assert_eq!(call_id, None, "the request itself carries no item id");
    let items = HashMap::from([(approval.item_id.clone(), approval.item.clone())]);
    let call_id = tools::find_mcp_call(&approval.params, &items);
    let mut payload = approval.params.clone();
    payload["item"] = approval.item.clone();
    tools::tool_check(call_id, name, &payload, cwd, 1)
}

#[test]
fn x3_mcp_approval_names_the_tool_and_ties_to_its_call() {
    let lines = lines("x3-mcp");
    let approval = x3_mcp_approval(&lines);

    // The wire: Codex's tool-call approval names the tool only in `_meta`.
    assert_eq!(
        str_at(&approval.params, "/_meta/codex_approval_kind"),
        "mcp_tool_call"
    );
    let server = str_at(&approval.params, "/serverName");
    let tool = str_at(&approval.params, "/_meta/tool_name");
    assert_eq!((server, tool), ("probe", "ping"));
    assert_eq!(str_at(&approval.item, "/server"), server);
    assert_eq!(str_at(&approval.item, "/tool"), tool);
    assert_eq!(
        approval.item.get("arguments"),
        approval.params.pointer("/_meta/tool_params")
    );

    let check = x3_mcp_check(&approval, "/scratch");
    assert_eq!(check.name, "mcp:probe/ping");
    assert_eq!(check.kind, ToolKind::Mcp);
    assert_eq!(check.title.as_deref(), Some("mcp:probe/ping"));
    assert_eq!(check.call_id.as_deref(), Some(approval.item_id.as_str()));
    assert_eq!(
        check.subject,
        ToolSubject::Mcp {
            server: "probe".into(),
            tool: "ping".into(),
        }
    );

    // Two in-progress calls of the same tool with the same arguments are
    // ambiguous: no call id rather than a guess.
    let items = HashMap::from([
        (approval.item_id.clone(), approval.item.clone()),
        ("other".to_owned(), approval.item.clone()),
    ]);
    assert_eq!(tools::find_mcp_call(&approval.params, &items), None);
}

#[test]
fn x3_mcp_gate_deny_finishes_the_mcp_call_as_denied() {
    let lines = lines("x3-mcp");
    let approval = x3_mcp_approval(&lines);
    let check = x3_mcp_check(&approval, "/scratch");

    let mut norm = CodexNormalizer::new();
    let mut events = feed(&mut norm, &lines[..=approval.request_idx]);
    events.extend(norm.on_input(&AdapterInput::Gate {
        check,
        decision: GateDecision::Deny {
            reason: "blocked by live probe policy".into(),
        },
    }));
    // The rest of the wire after the gate line (the decline, then Codex's
    // `item/completed` with status failed).
    let gate_idx = lines
        .iter()
        .position(|l| matches!(l.input, AdapterInput::Gate { .. }))
        .expect("recorded gate line");
    events.extend(feed(&mut norm, &lines[gate_idx + 1..]));

    let finishes: Vec<&ToolStatus> = events
        .iter()
        .filter_map(|e| match e {
            AgentEvent::ToolCallFinished {
                call_id, status, ..
            } if *call_id == approval.item_id => Some(status),
            _ => None,
        })
        .collect();
    assert_eq!(finishes, vec![&ToolStatus::Denied]);
    assert!(
        !events
            .iter()
            .any(|e| matches!(e, AgentEvent::ApprovalRequested { .. }))
    );
}

#[test]
fn x3_mcp_ask_raises_an_approval_for_the_tool_call() {
    let lines = lines("x3-mcp");
    let approval = x3_mcp_approval(&lines);
    let check = x3_mcp_check(&approval, "/scratch");

    let mut norm = CodexNormalizer::new();
    let _ = feed(&mut norm, &lines[..=approval.request_idx]);
    let events = norm.on_input(&AdapterInput::Gate {
        check,
        decision: GateDecision::Ask {
            ticket: ApprovalTicket::new("req-1".into(), false),
        },
    });
    let asked = events
        .iter()
        .find_map(|e| match e {
            AgentEvent::ApprovalRequested {
                request_id,
                call_id,
                name,
                kind,
                ..
            } => Some((request_id, call_id, name, kind)),
            _ => None,
        })
        .expect("ApprovalRequested");
    assert_eq!(asked.0, "req-1");
    assert_eq!(asked.1.as_deref(), Some(approval.item_id.as_str()));
    assert_eq!(asked.2, "mcp:probe/ping");
    assert_eq!(*asked.3, ToolKind::Mcp);
}

#[test]
fn an_elicitation_without_the_tool_call_marker_is_not_an_approval() {
    // The recorded request with `_meta.codex_approval_kind` removed stands
    // for a real MCP elicitation (a server asking the user for input).
    let lines = lines("x3-mcp");
    let approval = x3_mcp_approval(&lines);
    let mut params = approval.params.clone();
    params["_meta"]
        .as_object_mut()
        .expect("_meta object")
        .remove("codex_approval_kind");
    assert_eq!(tools::approval_request(&approval.method, &params), None);
    assert_eq!(tools::mcp_tool_approval(&params), None);

    let mut norm = CodexNormalizer::new();
    let _ = feed(&mut norm, &lines[..approval.request_idx]);
    let mut request = stdout(&lines[approval.request_idx]).unwrap();
    request["params"] = params;
    let events = norm.on_input(&AdapterInput::Stdout {
        line: request.to_string(),
    });
    assert!(
        events
            .iter()
            .any(|e| matches!(e, AgentEvent::Error { fatal: false, message, .. } if message.contains("'probe'"))),
        "{events:?}"
    );
    // Even an Ask from the gate can't turn it into an approval.
    let check = x3_mcp_check(&approval, "/scratch");
    let events = norm.on_input(&AdapterInput::Gate {
        check,
        decision: GateDecision::Ask {
            ticket: ApprovalTicket::new("req-1".into(), false),
        },
    });
    assert!(
        !events
            .iter()
            .any(|e| matches!(e, AgentEvent::ApprovalRequested { .. }))
    );
}

// ---- defect 4: web access arrives as an mcpToolCall on codex_apps ----

#[test]
fn x1_fetch_codex_apps_web_run_is_fetch_and_never_asked() {
    let lines = lines("x1-fetch");
    // The wire: one `mcpToolCall` on server `codex_apps`, no server request
    // and no gate check.
    let item = lines
        .iter()
        .filter_map(stdout)
        .filter(|v| method(v) == Some("item/started"))
        .map(|v| v["params"]["item"].clone())
        .find(|item| item.get("type").and_then(Value::as_str) == Some("mcpToolCall"))
        .expect("mcpToolCall in x1-fetch");
    assert_eq!(str_at(&item, "/server"), "codex_apps");
    assert!(str_at(&item, "/tool").starts_with("search_service."));
    assert!(!lines.iter().filter_map(stdout).any(|v| is_request(&v)));
    assert!(
        !lines
            .iter()
            .any(|l| matches!(l.input, AdapterInput::Gate { .. }))
    );
    let url = str_at(&item, "/arguments/open/0/ref_id").to_owned();

    assert!(tools::is_web_access(&item));
    assert_eq!(tools::tool_kind(&item, "mcpToolCall"), ToolKind::Fetch);
    let check = tools::tool_check(
        Some(str_at(&item, "/id").to_owned()),
        "mcpToolCall".into(),
        &item,
        "/scratch",
        1,
    );
    assert_eq!(check.kind, ToolKind::Fetch);
    assert_eq!(check.subject, ToolSubject::Fetch { url });

    let id = str_at(&item, "/id").to_owned();
    let events = feed(&mut CodexNormalizer::new(), &lines);
    assert!(events.iter().any(|e| matches!(e,
        AgentEvent::ToolCallStarted { call_id, kind: ToolKind::Fetch, .. } if *call_id == id)));
    assert!(
        !events
            .iter()
            .any(|e| matches!(e, AgentEvent::ApprovalRequested { .. }))
    );

    // Codex before 0.167 sent `webSearch`; it stays Fetch.
    assert_eq!(
        tools::tool_kind(&serde_json::json!({}), "webSearch"),
        ToolKind::Fetch
    );
    // A user-configured server is still Mcp (`x3-mcp`).
    let x3 = self::lines("x3-mcp");
    let probe = x3_mcp_approval(&x3).item;
    assert!(!tools::is_web_access(&probe));
    assert_eq!(tools::tool_kind(&probe, "mcpToolCall"), ToolKind::Mcp);
}

// ---- defect 6: structured questions in an agentMessage ----

#[test]
fn question_async_agent_message_stays_text() {
    let lines = lines("question");
    // The wire: Codex refused `request_user_input` ("unavailable in Default
    // mode") and posted the question as an agentMessage with
    // `delivery: "async"` and `questions`. No server request carries it, so
    // there is nothing to answer through the protocol.
    assert!(!lines.iter().filter_map(stdout).any(|v| is_request(&v)));
    let message = lines
        .iter()
        .filter_map(stdout)
        .filter(|v| method(v) == Some("item/completed"))
        .map(|v| v["params"]["item"].clone())
        .find(|item| item.get("delivery").and_then(Value::as_str) == Some("async"))
        .expect("async agentMessage in question");
    assert_eq!(str_at(&message, "/type"), "agentMessage");
    assert!(
        message
            .get("questions")
            .and_then(Value::as_array)
            .is_some_and(|q| !q.is_empty())
    );
    let id = str_at(&message, "/id").to_owned();

    let events = feed(&mut CodexNormalizer::new(), &lines);
    assert!(events.iter().any(|e| matches!(e,
        AgentEvent::MessageCompleted { message_id, kind: MessageKind::Assistant, .. } if *message_id == id)));
    assert!(
        !events
            .iter()
            .any(|e| matches!(e, AgentEvent::QuestionAsked { .. }))
    );
}

// ---- defect 3 and coverage: the descriptor follows the launch ----

#[test]
fn default_launch_coverage_matches_the_recordings() {
    let cov = coverage();
    for (class, fixture) in [
        (ToolClass::Read, "gate-deny"),
        (ToolClass::Edit, "x1-edit"),
        (ToolClass::Delete, "x1-delete"),
        (ToolClass::Move, "x1-move"),
        (ToolClass::Search, "x1-search"),
        (ToolClass::Execute, "gate-deny-execute"),
        (ToolClass::Mcp, "x3-mcp"),
    ] {
        // Each fixture shows Codex asking before the call, the gate denying
        // it and the call ending declined (or failed for MCP) with no effect.
        let lines = lines(fixture);
        let asked = lines
            .iter()
            .filter_map(stdout)
            .any(|v| is_request(&v) && v["method"] != "item/tool/requestUserInput");
        let denied = lines.iter().any(|l| {
            matches!(
                l.input,
                AdapterInput::Gate {
                    decision: GateDecision::Deny { .. },
                    ..
                }
            )
        });
        let declined_answer = lines.iter().filter_map(stdin).any(|v| {
            v.pointer("/result/decision").and_then(Value::as_str) == Some("decline")
                || v.pointer("/result/action").and_then(Value::as_str) == Some("decline")
        });
        assert!(asked && denied && declined_answer, "{fixture}");
        assert_eq!(
            by_class(&cov, class),
            vec![(Coverage::ProviderGated, evidence(fixture))],
            "{class:?}"
        );
    }
    for (class, fixture) in [
        (ToolClass::Fetch, "x1-fetch"),
        (ToolClass::Subagent, "x1-subagent"),
    ] {
        assert_eq!(
            by_class(&cov, class),
            vec![(Coverage::NotIntercepted, evidence(fixture))],
            "{class:?}"
        );
    }
    assert_eq!(
        by_class(&cov, ToolClass::ProviderSpecific),
        vec![(Coverage::Unknown, None)]
    );
    // Every class has evidence or says Unknown; nothing is Intercepted.
    for class in ToolClass::ALL {
        assert!(!by_class(&cov, class).is_empty(), "{class:?}");
    }
    assert!(cov.iter().all(|c| c.coverage != Coverage::Intercepted));
}

#[test]
fn probe_fullaccess_never_claims_provider_gating() {
    // The wire: `approvalPolicy: "never"`, and the commands ran with no
    // approval request although the gate would have denied them.
    let lines = lines("probe-fullaccess");
    let start = lines
        .iter()
        .filter_map(stdin)
        .find(|v| method(v) == Some("thread/start"))
        .expect("thread/start");
    assert_eq!(str_at(&start, "/params/approvalPolicy"), "never");
    assert!(!lines.iter().filter_map(stdout).any(|v| is_request(&v)));
    let ran = lines
        .iter()
        .filter_map(stdout)
        .filter(|v| method(v) == Some("item/completed"))
        .filter(|v| {
            v.pointer("/params/item/type").and_then(Value::as_str) == Some("commandExecution")
        })
        .filter(|v| v.pointer("/params/item/status").and_then(Value::as_str) == Some("completed"))
        .count();
    assert!(ran >= 1);

    let cov = coverage_for(LaunchFacts {
        never_asks: true,
        ..LaunchFacts::default()
    });
    assert!(cov.iter().all(|c| c.coverage != Coverage::ProviderGated));
    for class in [
        ToolClass::Read,
        ToolClass::Edit,
        ToolClass::Delete,
        ToolClass::Move,
        ToolClass::Search,
        ToolClass::Execute,
    ] {
        assert_eq!(
            by_class(&cov, class),
            vec![(Coverage::NotIntercepted, evidence("probe-fullaccess"))]
        );
    }
    assert_eq!(
        by_class(&cov, ToolClass::Mcp),
        vec![(Coverage::Unknown, None)]
    );
}

#[test]
fn x3_rules_allow_prefix_caveats_every_shell_class() {
    // The wire: with an allow prefix rule loaded, `echo rules-probe` ran with
    // no approval request and no gate check.
    let lines = lines("x3-rules");
    assert!(!lines.iter().filter_map(stdout).any(|v| is_request(&v)));
    assert!(
        !lines
            .iter()
            .any(|l| matches!(l.input, AdapterInput::Gate { .. }))
    );
    assert!(lines.iter().filter_map(stdout).any(|v| {
        method(&v) == Some("item/completed")
            && v.pointer("/params/item/status").and_then(Value::as_str) == Some("completed")
            && v.pointer("/params/item/command")
                .and_then(Value::as_str)
                .is_some_and(|c| c.contains("echo rules-probe"))
    }));

    let cov = coverage_for(LaunchFacts {
        exec_rules: true,
        ..LaunchFacts::default()
    });
    for (class, fixture) in [
        (ToolClass::Read, "gate-deny"),
        (ToolClass::Edit, "x1-edit"),
        (ToolClass::Delete, "x1-delete"),
        (ToolClass::Move, "x1-move"),
        (ToolClass::Search, "x1-search"),
        (ToolClass::Execute, "gate-deny-execute"),
    ] {
        assert_eq!(
            by_class(&cov, class),
            vec![
                (Coverage::NotIntercepted, evidence("x3-rules")),
                (Coverage::ProviderGated, evidence(fixture)),
            ],
            "{class:?}"
        );
    }
    // `.rules` are command rules: the MCP approval is unaffected.
    assert_eq!(
        by_class(&cov, ToolClass::Mcp),
        vec![(Coverage::ProviderGated, evidence("x3-mcp"))]
    );
    let desc = EnforcementDescriptor::evaluate(
        atrium_protocol::agent::Provider::Codex,
        Some("0.167.2".into()),
        false,
        cov,
        Vec::new(),
        Vec::new(),
    );
    assert!(
        desc.reasons
            .iter()
            .any(|r| r.message == "Execute calls: NotIntercepted"),
        "{:?}",
        desc.reasons
    );
}

#[test]
fn external_hooks_and_custom_policies_leave_gating_unverified() {
    let hooks = coverage_for(LaunchFacts {
        external_hooks: true,
        ..LaunchFacts::default()
    });
    for class in [ToolClass::Execute, ToolClass::Mcp] {
        let entries = by_class(&hooks, class);
        assert_eq!(entries[0], (Coverage::Unknown, evidence("x3-hooks")));
    }
    let custom = coverage_for(LaunchFacts {
        custom_approval_policy: true,
        ..LaunchFacts::default()
    });
    assert!(custom.iter().all(|c| c.coverage != Coverage::ProviderGated));
}

// ---- defect 3 through the adapter's own probe ----

struct NoGate;

impl ToolGate for NoGate {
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
        static SEQ: AtomicUsize = AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!(
            "atrium-codex-m147-{}-{name}-{}",
            std::process::id(),
            SEQ.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("codex-home")).unwrap();
        fs::create_dir_all(dir.join("work")).unwrap();
        Self(dir)
    }

    fn codex_home(&self) -> PathBuf {
        self.0.join("codex-home")
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

async fn probe(scratch: &Scratch, permissions: PermissionPolicy) -> EnforcementDescriptor {
    let config = SessionConfig {
        cwd: scratch.0.join("work"),
        model: None,
        effort: None,
        permissions,
        gate: Arc::new(NoGate),
        mcp_servers: Vec::new(),
        resume: None,
        env: vec![(
            "CODEX_HOME".into(),
            scratch.codex_home().display().to_string(),
        )],
        program: Some(scratch.0.join("no-codex-binary")),
        on_spawn: None,
    };
    let adapter = CodexAdapter::with_options(CodexOptions {
        user_dir: Some(scratch.codex_home()),
        ..CodexOptions::default()
    });
    adapter.probe(&config).await
}

#[tokio::test]
async fn probe_under_full_access_claims_no_provider_gating() {
    let scratch = Scratch::new("full");
    let desc = probe(&scratch, PermissionPolicy::FullAccess).await;
    assert!(
        desc.coverage
            .iter()
            .all(|c| c.coverage != Coverage::ProviderGated),
        "{:?}",
        desc.coverage
    );
    assert!(
        by_class(&desc.coverage, ToolClass::Execute)
            .contains(&(Coverage::NotIntercepted, evidence("probe-fullaccess")))
    );
}

#[tokio::test]
async fn probe_with_the_x3_rules_file_caveats_execute() {
    // The same file the x3-rules probe loaded: its hash is in the recorded
    // descriptor's config sources.
    let recorded_sha = lines("x3-rules")
        .iter()
        .find_map(|l| match &l.input {
            AdapterInput::Enforcement { descriptor } => descriptor
                .config_sources
                .iter()
                .find(|s| s.path.ends_with("rules/allow.rules"))
                .and_then(|s| s.sha256.clone()),
            _ => None,
        })
        .expect("allow.rules in the recorded descriptor");
    let content = "prefix_rule(pattern=[\"echo\"], decision=\"allow\")\n";
    assert_eq!(sha256_hex(content.as_bytes()), recorded_sha);

    let scratch = Scratch::new("rules");
    fs::create_dir_all(scratch.codex_home().join("rules")).unwrap();
    fs::write(
        scratch.codex_home().join("rules").join("allow.rules"),
        content,
    )
    .unwrap();
    for permissions in [PermissionPolicy::Ask, PermissionPolicy::ReadOnly] {
        let desc = probe(&scratch, permissions).await;
        let execute = by_class(&desc.coverage, ToolClass::Execute);
        assert!(
            execute.contains(&(Coverage::NotIntercepted, evidence("x3-rules"))),
            "{execute:?}"
        );
    }
}

#[tokio::test]
async fn probe_with_user_hooks_leaves_gating_unverified() {
    // The shape the x3-hooks probe wrote to `$CODEX_HOME/hooks.json`.
    let scratch = Scratch::new("hooks");
    let hooks = serde_json::json!({
        "hooks": { "PreToolUse": [{ "hooks": [{ "type": "command", "command": "true" }] }] }
    });
    fs::write(scratch.codex_home().join("hooks.json"), hooks.to_string()).unwrap();
    let desc = probe(&scratch, PermissionPolicy::Ask).await;
    for class in [ToolClass::Execute, ToolClass::Mcp] {
        assert!(
            by_class(&desc.coverage, class).contains(&(Coverage::Unknown, evidence("x3-hooks"))),
            "{class:?}: {:?}",
            desc.coverage
        );
    }
}
