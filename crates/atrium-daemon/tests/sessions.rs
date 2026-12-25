//! Sessions, approvals, the inbox and the commands, against a real daemon
//! with a scripted adapter.

mod common;

use std::os::unix::fs::PermissionsExt;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use atrium_agents::GateDecision;
use atrium_daemon::{KEEP_RUNNING_SETTING, NotifyReason};
use atrium_protocol::agent::{
    AgentEvent, ApprovalDecision, MessageBody, MessageKind, Provider, Question, QuestionAnswer,
    RequestOutcome, SessionCommand, ToolKind, ToolStatus, TurnOutcome,
};
use atrium_protocol::policy::{
    Preset, RememberScope, Rule, RuleDecision, RuleDraft, RuleMatcher, RuleOrigin, RuleScope,
};
use atrium_protocol::thread::{Cleanup, InboxItem, InboxReason, ThreadId, ThreadState};
use atrium_protocol::wire::{
    AgentLaunch, DaemonCommand, ErrorCode, ExportFormat, ProviderProbe, ServerMessage,
};
use common::{Rig, Script, Start, Wire, kinds, native, posted, sha256_hex, soon};
use serde_json::{Value, json};

fn resolve(
    thread: &ThreadId,
    incarnation: u32,
    request_id: &str,
    decision: ApprovalDecision,
) -> DaemonCommand {
    DaemonCommand::ResolveApproval {
        thread_id: thread.clone(),
        incarnation,
        request_id: request_id.into(),
        decision,
        remember: None,
    }
}

fn say(thread: &ThreadId, text: &str) -> DaemonCommand {
    DaemonCommand::ThreadCommand {
        thread_id: thread.clone(),
        command: SessionCommand::SendUserMessage { text: text.into() },
    }
}

fn shutdown(thread: &ThreadId) -> DaemonCommand {
    DaemonCommand::ThreadCommand {
        thread_id: thread.clone(),
        command: SessionCommand::Shutdown,
    }
}

async fn inbox(wire: &mut Wire) -> Vec<InboxItem> {
    serde_json::from_value(wire.ok(DaemonCommand::ListInbox).await).expect("an inbox")
}

/// Polls `ListInbox` until the inbox satisfies `check`. It follows a thread
/// only after the store has the thread's new state and events, so seeing those
/// (`thread_when`, `history`) isn't enough.
async fn inbox_when(wire: &mut Wire, check: impl Fn(&[InboxItem]) -> bool) -> Vec<InboxItem> {
    soon(async {
        loop {
            let items = inbox(wire).await;
            if check(&items) {
                return items;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
}

/// A thread with a session that has started and is in its first turn.
async fn running(rig: &mut Rig, wire: &mut Wire) -> (ThreadId, Script) {
    let thread = wire.start_thread(native(), Some("go")).await.thread_id;
    let mut script = rig.script().await;
    // The message the thread was started with is the session's first.
    assert_eq!(
        script.command().await,
        SessionCommand::SendUserMessage { text: "go".into() }
    );
    script.started("native-1").await;
    script.turn(1).await;
    wire.thread_when(&thread, |summary| summary.state == ThreadState::Running)
        .await;
    (thread, script)
}

#[tokio::test]
async fn a_stale_approval_is_expired_and_never_reaches_the_session() {
    let mut rig = Rig::start().await;
    let mut wire = rig.dev().await;
    let (thread, mut script) = running(&mut rig, &mut wire).await;

    // An approval the ledger accepts reaches the session, once.
    let (ticket, check) = script.ask_ticket(1, "a.txt").await;
    let first = ticket.request_id.clone();
    let summary = wire
        .thread_when(&thread, |summary| summary.pending_approvals == 1)
        .await;
    assert_eq!(summary.state, ThreadState::NeedsApproval);
    assert_eq!(summary.incarnation, 1);
    let answer = wire
        .ok(resolve(&thread, 1, &first, ApprovalDecision::Allow))
        .await;
    assert_eq!(answer, json!({ "rule_id": null }));
    assert_eq!(
        script.command().await,
        SessionCommand::ResolveApproval {
            request_id: first.clone(),
            decision: ApprovalDecision::Allow
        }
    );
    // The grant is the ledger's: redeemed once by the session's gate.
    assert_eq!(
        script.config.gate.redeem(&ticket, &check).await,
        GateDecision::Allow
    );
    assert!(matches!(
        script.config.gate.redeem(&ticket, &check).await,
        GateDecision::Deny { .. }
    ));

    // Resolved twice, either way.
    for decision in [
        ApprovalDecision::Allow,
        ApprovalDecision::Deny { message: None },
    ] {
        assert_eq!(
            wire.refused(resolve(&thread, 1, &first, decision)).await,
            ErrorCode::Expired
        );
    }
    // Unknown request, unknown incarnation, unknown thread.
    assert_eq!(
        wire.refused(resolve(&thread, 1, "req_nope", ApprovalDecision::Allow))
            .await,
        ErrorCode::Expired
    );
    assert_eq!(
        wire.refused(resolve(&thread, 9, &first, ApprovalDecision::Allow))
            .await,
        ErrorCode::Expired
    );
    assert_eq!(
        wire.refused(resolve(
            &ThreadId("th-nobody".into()),
            1,
            &first,
            ApprovalDecision::Allow
        ))
        .await,
        ErrorCode::Expired
    );
    script.no_command().await;
    script
        .emit(AgentEvent::RequestResolved {
            request_id: first.clone(),
            outcome: RequestOutcome::Approved,
        })
        .await;

    // The provider withdrew it.
    let withdrawn = script.ask(1, "b.txt").await;
    script
        .emit(AgentEvent::RequestResolved {
            request_id: withdrawn.clone(),
            outcome: RequestOutcome::Cancelled,
        })
        .await;
    wire.thread_when(&thread, |summary| summary.state == ThreadState::Running)
        .await;
    assert_eq!(
        wire.refused(resolve(&thread, 1, &withdrawn, ApprovalDecision::Allow))
            .await,
        ErrorCode::Expired
    );

    // The turn ended under it.
    let late = script.ask(1, "c.txt").await;
    wire.thread_when(&thread, |summary| summary.pending_approvals == 1)
        .await;
    let before = wire.thread(&thread).await.last_event;
    script.turn_done(1).await;
    wire.thread_when(&thread, |summary| summary.last_event > before)
        .await;
    assert_eq!(
        wire.refused(resolve(&thread, 1, &late, ApprovalDecision::Allow))
            .await,
        ErrorCode::Expired
    );
    script.no_command().await;

    // An older incarnation's request, after the thread was resumed.
    script.turn(2).await;
    let old = script.ask(2, "d.txt").await;
    wire.thread_when(&thread, |summary| summary.pending_approvals >= 1)
        .await;
    script.ended(Some(0)).await;
    wire.thread_when(&thread, |summary| summary.state == ThreadState::Ended)
        .await;
    let resumed = wire
        .ok(DaemonCommand::ResumeThread {
            thread_id: thread.clone(),
        })
        .await;
    assert_eq!(resumed["incarnation"], 2);
    let mut second = rig.script().await;
    assert_eq!(second.config.resume.as_deref(), Some("native-1"));
    second.started("native-1").await;
    second.turn(1).await;
    wire.thread_when(&thread, |summary| summary.state == ThreadState::Running)
        .await;
    for incarnation in [1, 2] {
        assert_eq!(
            wire.refused(resolve(&thread, incarnation, &old, ApprovalDecision::Allow))
                .await,
            ErrorCode::Expired
        );
    }
    second.no_command().await;

    // The new incarnation's own request works, and a denial reaches it.
    let fresh = second.ask(1, "e.txt").await;
    wire.thread_when(&thread, |summary| summary.pending_approvals == 1)
        .await;
    let deny = ApprovalDecision::Deny {
        message: Some("not now".into()),
    };
    // Not with the old incarnation's number.
    assert_eq!(
        wire.refused(resolve(&thread, 1, &fresh, deny.clone()))
            .await,
        ErrorCode::Expired
    );
    wire.ok(resolve(&thread, 2, &fresh, deny.clone())).await;
    assert_eq!(
        second.command().await,
        SessionCommand::ResolveApproval {
            request_id: fresh,
            decision: deny
        }
    );
}

#[tokio::test]
async fn always_creates_a_rule_with_the_approval() {
    let mut rig = Rig::start().await;
    let mut wire = rig.dev().await;
    let (thread, mut script) = running(&mut rig, &mut wire).await;
    let request = script.ask(1, "notes.txt").await;
    wire.thread_when(&thread, |summary| summary.pending_approvals == 1)
        .await;
    let answer = wire
        .ok(DaemonCommand::ResolveApproval {
            thread_id: thread.clone(),
            incarnation: 1,
            request_id: request.clone(),
            decision: ApprovalDecision::Allow,
            remember: Some(RememberScope::Thread),
        })
        .await;
    let rule_id = answer["rule_id"].as_str().expect("a rule").to_owned();
    let rules: Vec<Rule> =
        serde_json::from_value(wire.ok(DaemonCommand::ListRules).await).expect("rules");
    assert_eq!(rules.len(), 1);
    assert_eq!(rules[0].id.0, rule_id);
    assert_eq!(
        rules[0].origin,
        RuleOrigin::Approval {
            request_id: request
        }
    );
    assert_eq!(
        rules[0].matcher,
        RuleMatcher::CommandExact {
            argv: vec!["touch".into(), "notes.txt".into()]
        }
    );
    // The session's gate sees it from the next check on: the same command
    // is allowed, another still asks.
    assert_eq!(
        script
            .config
            .gate
            .check(&Script::write_check(1, "notes.txt"))
            .await,
        GateDecision::Allow
    );
    assert!(matches!(
        script
            .config
            .gate
            .check(&Script::write_check(1, "other.txt"))
            .await,
        GateDecision::Ask { .. }
    ));
}

#[tokio::test]
async fn an_answer_goes_through_the_ledger_too() {
    let mut rig = Rig::start().await;
    let mut wire = rig.dev().await;
    let (thread, mut script) = running(&mut rig, &mut wire).await;
    let ticket = script
        .config
        .gate
        .question_ticket(Some(1))
        .await
        .expect("a ticket");
    script
        .emit(AgentEvent::QuestionAsked {
            request_id: ticket.request_id.clone(),
            questions: vec![Question {
                id: "q1".into(),
                prompt: "Which folder?".into(),
                options: Vec::new(),
                multi_select: false,
                allow_text: true,
            }],
        })
        .await;
    let summary = wire
        .thread_when(&thread, |summary| summary.pending_questions == 1)
        .await;
    assert_eq!(summary.state, ThreadState::NeedsInput);
    assert_eq!(summary.attention_detail.as_deref(), Some("Which folder?"));
    let answers = vec![QuestionAnswer {
        question_id: "q1".into(),
        selected: Vec::new(),
        text: Some("~/notes".into()),
    }];
    let answer = |incarnation| DaemonCommand::AnswerQuestion {
        thread_id: thread.clone(),
        incarnation,
        request_id: ticket.request_id.clone(),
        answers: answers.clone(),
    };
    assert_eq!(wire.refused(answer(2)).await, ErrorCode::Expired);
    wire.ok(answer(1)).await;
    assert_eq!(
        script.command().await,
        SessionCommand::AnswerQuestion {
            request_id: ticket.request_id.clone(),
            answers: answers.clone()
        }
    );
    assert_eq!(wire.refused(answer(1)).await, ErrorCode::Expired);
    // An approval can't be answered through the question's door, and the
    // session commands' own door is closed to both.
    assert_eq!(
        wire.refused(DaemonCommand::ThreadCommand {
            thread_id: thread.clone(),
            command: SessionCommand::AnswerQuestion {
                request_id: ticket.request_id.clone(),
                answers,
            },
        })
        .await,
        ErrorCode::Invalid
    );
    script.no_command().await;
}

/// Gate review N10 (m4): `AnswerQuestion` with an open approval's request id
/// is refused as unknown, reaches no session, and the approval stays pending
/// and resolvable.
#[tokio::test]
async fn an_approval_cannot_be_answered_as_a_question() {
    let mut rig = Rig::start().await;
    let mut wire = rig.dev().await;
    let (thread, mut script) = running(&mut rig, &mut wire).await;
    let request = script.ask(1, "notes.txt").await;
    wire.thread_when(&thread, |summary| summary.pending_approvals == 1)
        .await;
    assert_eq!(
        wire.refused(DaemonCommand::AnswerQuestion {
            thread_id: thread.clone(),
            incarnation: 1,
            request_id: request.clone(),
            answers: vec![QuestionAnswer {
                question_id: "q1".into(),
                selected: Vec::new(),
                text: Some("yes".into()),
            }],
        })
        .await,
        ErrorCode::Expired
    );
    script.no_command().await;
    let summary = wire.thread(&thread).await;
    assert_eq!(summary.pending_approvals, 1);
    assert_eq!(summary.state, ThreadState::NeedsApproval);
    // Still pending in the ledger: it resolves as an approval.
    wire.ok(resolve(&thread, 1, &request, ApprovalDecision::Allow))
        .await;
    assert_eq!(
        script.command().await,
        SessionCommand::ResolveApproval {
            request_id: request,
            decision: ApprovalDecision::Allow
        }
    );
}

#[tokio::test]
async fn a_session_that_dies_is_closed_in_order() {
    let mut rig = Rig::start().await;
    let mut wire = rig.dev().await;
    let (thread, mut script) = running(&mut rig, &mut wire).await;
    script.delta("m1", "hel").await;
    script.delta("m1", "lo").await;
    script
        .emit(AgentEvent::ToolCallStarted {
            call_id: "c1".into(),
            name: "Bash".into(),
            kind: ToolKind::Execute,
            title: None,
            input: json!({ "command": "sleep 100" }),
        })
        .await;
    let request = script.ask(1, "x.txt").await;
    wire.thread_when(&thread, |summary| summary.pending_approvals == 1)
        .await;

    // The provider is gone: no closing events, no `SessionEnded`.
    script.die();
    let summary = wire
        .thread_when(&thread, |summary| {
            matches!(summary.state, ThreadState::Interrupted { .. })
        })
        .await;
    assert_eq!(
        summary.state,
        ThreadState::Interrupted {
            cleanup: Cleanup::Verified
        }
    );
    assert_eq!(summary.pending_approvals, 0);

    let history = wire.history(&thread).await;
    assert_eq!(
        kinds(&history),
        [
            "session_started",
            "turn_started",
            "message_delta",
            "message_delta",
            "tool_call_started",
            "approval_requested",
            "message_completed",
            "tool_call_finished",
            "request_resolved",
            "turn_completed",
            "session_ended",
        ]
    );
    let closing: Vec<&AgentEvent> = history[6..].iter().map(|e| &e.envelope.event).collect();
    assert_eq!(
        *closing[0],
        AgentEvent::MessageCompleted {
            message_id: "m1".into(),
            kind: MessageKind::Assistant,
            body: MessageBody::Streamed {
                chars: 5,
                deltas: 2,
                sha256: sha256_hex("hello"),
            },
            elapsed_ms: None
        }
    );
    assert!(matches!(
        closing[1],
        AgentEvent::ToolCallFinished { call_id, status: ToolStatus::Cancelled, .. } if call_id == "c1"
    ));
    assert_eq!(
        *closing[2],
        AgentEvent::RequestResolved {
            request_id: request.clone(),
            outcome: RequestOutcome::Cancelled
        }
    );
    assert!(matches!(
        closing[3],
        AgentEvent::TurnCompleted {
            turn: 1,
            outcome: TurnOutcome::Interrupted,
            ..
        }
    ));
    // One incarnation, sequence numbers without a gap.
    for (at, event) in history.iter().enumerate() {
        assert_eq!(event.envelope.incarnation, 1);
        assert_eq!(event.envelope.seq, at as u64);
    }

    // Its request is over, and so is the session.
    assert_eq!(
        wire.refused(resolve(&thread, 1, &request, ApprovalDecision::Allow))
            .await,
        ErrorCode::Expired
    );
    assert_eq!(
        wire.refused(say(&thread, "still there?")).await,
        ErrorCode::NotRunning
    );
}

#[tokio::test]
async fn a_session_that_cannot_start_fails_or_is_stopped() {
    let mut rig = Rig::start().await;
    let mut wire = rig.dev().await;

    *rig.adapter.start.lock().expect("lock") = Start::Fail;
    let failed = wire.start_thread(native(), Some("go")).await;
    assert_eq!(failed.state, ThreadState::Starting);
    let summary = wire
        .thread_when(&failed.thread_id, |summary| {
            matches!(summary.state, ThreadState::Failed { .. })
        })
        .await;
    let ThreadState::Failed { message } = summary.state else {
        unreachable!()
    };
    assert!(message.contains("no such model"), "{message}");
    // A pre-session failure is exactly an error and the end.
    let history = wire.history(&failed.thread_id).await;
    assert_eq!(kinds(&history), ["error", "session_ended"]);
    let items = inbox_when(&mut wire, |items| !items.is_empty()).await;
    assert_eq!(
        items[0].reason,
        InboxReason::Failed,
        "it shows in the inbox"
    );
    let expected = [(&failed.thread_id, NotifyReason::Failed)];
    posted(&rig, &expected, "the failed start notifies").await;

    // Stopped while the adapter is still starting: no error, just the end.
    *rig.adapter.start.lock().expect("lock") = Start::Hang;
    let hung = wire.start_thread(native(), Some("go")).await.thread_id;
    wire.ok(shutdown(&hung)).await;
    wire.thread_when(&hung, |summary| {
        summary.state == ThreadState::Ended && summary.last_event.is_some()
    })
    .await;
    assert_eq!(kinds(&wire.history(&hung).await), ["session_ended"]);

    // No adapter for the provider, and resuming what never had a session.
    assert_eq!(
        wire.refused(DaemonCommand::StartThread {
            agent: AgentLaunch::Native {
                provider: atrium_protocol::agent::Provider::Codex,
                model: None,
                effort: None,
                preset: atrium_protocol::policy::Preset::Home,
            },
            message: None,
            location: Default::default(),
        })
        .await,
        ErrorCode::Invalid
    );
    assert_eq!(
        wire.refused(DaemonCommand::ResumeThread { thread_id: hung })
            .await,
        ErrorCode::Invalid
    );

    // The stop waits for both sessions' tasks, which post before they end.
    rig.stop(true).await;
    posted(&rig, &expected, "once, and nothing for the stopped one").await;
}

#[tokio::test]
async fn thread_commands_reach_the_session() {
    let mut rig = Rig::start().await;
    let mut wire = rig.dev().await;
    let nobody = ThreadId("th-nobody".into());
    assert_eq!(
        wire.refused(say(&nobody, "hi")).await,
        ErrorCode::UnknownThread
    );

    // Started without a message: untitled until the first one.
    let started = wire.start_thread(native(), None).await;
    let thread = started.thread_id.clone();
    assert_eq!(started.title, "New thread");
    let mut script = rig.script().await;
    script.started("native-1").await;
    wire.thread_when(&thread, |summary| summary.state == ThreadState::Idle)
        .await;
    assert_eq!(wire.refused(say(&thread, "  \n")).await, ErrorCode::Invalid);
    wire.ok(say(&thread, "Rename the photos\nby date")).await;
    assert_eq!(
        script.command().await,
        SessionCommand::SendUserMessage {
            text: "Rename the photos\nby date".into()
        }
    );
    assert_eq!(wire.thread(&thread).await.title, "Rename the photos");
    // A later message doesn't retitle it.
    wire.ok(say(&thread, "and the videos")).await;
    assert!(matches!(
        script.command().await,
        SessionCommand::SendUserMessage { .. }
    ));
    assert_eq!(wire.thread(&thread).await.title, "Rename the photos");

    wire.ok(DaemonCommand::ThreadCommand {
        thread_id: thread.clone(),
        command: SessionCommand::Interrupt,
    })
    .await;
    assert_eq!(script.command().await, SessionCommand::Interrupt);

    // A second session for the same thread is refused.
    assert_eq!(
        wire.refused(DaemonCommand::ResumeThread {
            thread_id: thread.clone()
        })
        .await,
        ErrorCode::Invalid
    );

    // The user's stop is `Ended`, whatever the provider exits with.
    wire.ok(shutdown(&thread)).await;
    assert_eq!(script.command().await, SessionCommand::Shutdown);
    assert_eq!(wire.thread(&thread).await.state, ThreadState::Ended);
    script.ended(Some(137)).await;
    soon(async {
        while wire.command(say(&thread, "hi")).await.is_ok() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await;
    assert_eq!(
        wire.refused(say(&thread, "hi")).await,
        ErrorCode::NotRunning
    );
    assert_eq!(wire.thread(&thread).await.state, ThreadState::Ended);
}

#[tokio::test]
async fn full_storage_interrupts_running_turns_and_refuses_new_ones() {
    let mut rig = Rig::start().await;
    let mut wire = rig.dev().await;
    let (busy, mut busy_script) = running(&mut rig, &mut wire).await;
    let idle = wire.start_thread(native(), Some("later")).await.thread_id;
    let mut idle_script = rig.script().await;
    idle_script.command().await;
    idle_script.started("native-2").await;
    wire.thread_when(&idle, |summary| summary.state == ThreadState::Idle)
        .await;
    assert!(inbox(&mut wire).await.is_empty());

    rig.free_bytes.store(1024, Ordering::Relaxed);
    // The thread with a turn is interrupted and its session stopped.
    let summary = wire
        .thread_when(&busy, |summary| {
            matches!(summary.state, ThreadState::Interrupted { .. })
        })
        .await;
    assert_eq!(
        summary.state,
        ThreadState::Interrupted {
            cleanup: Cleanup::Verified
        }
    );
    assert_eq!(busy_script.command().await, SessionCommand::Shutdown);
    // What it still streams is refused, and with it everything the session
    // sends later, or its history would have a hole: the daemon stores the
    // closing events itself, continuing the stored sequence. The daemon reads
    // the events in batches, and nothing visible here says where one ends. So
    // more closing events follow than fit in the delta's batch: whatever the
    // timing, some come in a batch of their own, which the store would take.
    busy_script.delta("m", "more").await;
    for _ in 0..atrium_agents::EVENT_BUFFER {
        busy_script.turn_done(1).await;
    }
    busy_script.ended(Some(0)).await;
    soon(async {
        while kinds(&wire.history(&busy).await).last() != Some(&"session_ended") {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await;
    let history = wire.history(&busy).await;
    assert_eq!(
        kinds(&history),
        [
            "session_started",
            "turn_started",
            "turn_completed",
            "session_ended"
        ]
    );
    for (at, event) in history.iter().enumerate() {
        assert_eq!(event.envelope.seq, at as u64);
    }

    // The inbox says so, first.
    let items = inbox_when(&mut wire, |items| !items.is_empty()).await;
    assert_eq!(items[0].reason, InboxReason::StorageFull);
    assert_eq!(items[0].thread_id, None);

    // New turns are refused; the idle session is left alone.
    assert_eq!(
        wire.refused(DaemonCommand::StartThread {
            agent: native(),
            message: Some("more".into()),
            location: Default::default(),
        })
        .await,
        ErrorCode::StorageReadOnly
    );
    assert_eq!(
        wire.refused(say(&idle, "more")).await,
        ErrorCode::StorageReadOnly
    );
    assert_eq!(
        wire.refused(DaemonCommand::ResumeThread {
            thread_id: busy.clone()
        })
        .await,
        ErrorCode::StorageReadOnly
    );
    idle_script.no_command().await;

    // It ends by itself when space returns.
    rig.free_bytes.store(u64::MAX, Ordering::Relaxed);
    soon(async {
        while !inbox(&mut wire).await.is_empty() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await;
    wire.ok(say(&idle, "more")).await;
    assert!(matches!(
        idle_script.command().await,
        SessionCommand::SendUserMessage { .. }
    ));
    wire.ok(DaemonCommand::ResumeThread { thread_id: busy })
        .await;
}

/// A scripted provider that ends cleanly when told to.
fn obedient(mut script: Script) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        while script.command().await != SessionCommand::Shutdown {}
        script.turn_done(1).await;
        script.ended(Some(0)).await;
    })
}

#[tokio::test]
async fn shutdown_waits_for_turns_unless_forced() {
    let mut rig = Rig::start().await;
    let mut wire = rig.dev().await;
    let (thread, mut script) = running(&mut rig, &mut wire).await;

    // Not forced, with a turn running: refused, and nothing changes.
    assert_eq!(
        wire.refused(DaemonCommand::ShutdownDaemon { force: false })
            .await,
        ErrorCode::TurnsRunning
    );
    assert!(wire.ok(DaemonCommand::ListThreads).await.is_array());

    // `SIGTERM`: it keeps serving until the turn ends, without taking on
    // new work.
    rig.daemon.as_ref().expect("running").stop(false);
    assert_eq!(wire.thread(&thread).await.state, ThreadState::Running);
    assert_eq!(
        wire.refused(DaemonCommand::StartThread {
            agent: native(),
            message: None,
            location: Default::default(),
        })
        .await,
        ErrorCode::Invalid
    );
    assert_eq!(wire.refused(say(&thread, "more")).await, ErrorCode::Invalid);
    script.turn_done(1).await;
    // The turn is over: connections close, the idle session is ended.
    assert!(wire.closed().await);
    assert_eq!(script.command().await, SessionCommand::Shutdown);
    script.ended(Some(0)).await;
    rig.stop(false).await;
    assert!(!rig.paths.socket.exists(), "the socket is removed");

    // The same home starts again, with the thread as it was left.
    rig.boot(|_| {}).await;
    let mut wire = rig.dev().await;
    assert_eq!(wire.thread(&thread).await.state, ThreadState::Ended);
    assert_eq!(
        kinds(&wire.history(&thread).await),
        [
            "session_started",
            "turn_started",
            "turn_completed",
            "session_ended"
        ]
    );

    // Forced: answered, then running turns are interrupted and it exits.
    let other = wire.start_thread(native(), Some("again")).await.thread_id;
    let mut script = rig.script().await;
    script.command().await;
    script.started("native-9").await;
    script.turn(1).await;
    wire.thread_when(&other, |summary| summary.state == ThreadState::Running)
        .await;
    let ending = obedient(script);
    wire.ok(DaemonCommand::ShutdownDaemon { force: true }).await;
    assert!(wire.closed().await);
    rig.stop(true).await;
    soon(ending).await.expect("the provider ended");

    rig.boot(|_| {}).await;
    let mut wire = rig.dev().await;
    assert_eq!(wire.thread(&other).await.state, ThreadState::Ended);
    assert_eq!(
        kinds(&wire.history(&other).await),
        [
            "session_started",
            "turn_started",
            "turn_completed",
            "session_ended"
        ]
    );
    // Not forced, with nothing running: it exits at once.
    wire.ok(DaemonCommand::ShutdownDaemon { force: false })
        .await;
    assert!(wire.closed().await);
    rig.stop(false).await;
}

fn updates_of(
    messages: &[ServerMessage],
    thread: &ThreadId,
) -> Vec<atrium_protocol::thread::ThreadSummary> {
    messages
        .iter()
        .filter_map(|message| match message {
            ServerMessage::ThreadUpdated { summary } if summary.thread_id == *thread => {
                Some(summary.clone())
            }
            _ => None,
        })
        .collect()
}

#[tokio::test]
async fn the_inbox_stream_follows_threads_without_following_every_token() {
    let mut rig = Rig::start().await;
    let mut watcher = rig.dev().await;
    assert_eq!(
        watcher.subscribe_inbox().await,
        json!({ "threads": [], "inbox": [] })
    );
    let mut wire = rig.dev().await;
    let thread = wire
        .start_thread(native(), Some("  Fix   the build\nplease"))
        .await
        .thread_id;
    let first = wait_update(&mut watcher, &thread, |summary| {
        summary.state == ThreadState::Starting
    })
    .await;
    assert_eq!(first.title, "Fix the build");
    let mut script = rig.script().await;
    script.command().await;
    script.started("native-1").await;
    script.turn(1).await;
    wait_update(&mut watcher, &thread, |summary| {
        summary.state == ThreadState::Running
    })
    .await;

    // Forty deltas, each stored by itself: the reply shows as unread once,
    // and no update follows the rest.
    let before = wire.thread(&thread).await.last_event;
    script.delta("m", "0 ").await;
    wire.thread_when(&thread, |summary| summary.last_event > before)
        .await;
    let unread = wait_update(&mut watcher, &thread, |summary| summary.unread).await;
    assert!(unread.unread);
    let reply = soon(async {
        loop {
            if let ServerMessage::InboxUpdated { items } = watcher.next().await {
                return items;
            }
        }
    })
    .await;
    assert_eq!(reply.len(), 1);
    assert_eq!(reply[0].reason, InboxReason::Reply);
    assert_eq!(reply[0].thread_id.as_ref(), Some(&thread));

    // An event's update is sent before the next event is stored, so the last
    // delta here only proves that the updates of those before it, had there
    // been any, are on their way.
    watcher.aside.clear();
    for n in 1..=40 {
        let before = wire.thread(&thread).await.last_event;
        script.delta("m", &format!("{n} ")).await;
        wire.thread_when(&thread, |summary| summary.last_event > before)
            .await;
    }
    watcher.ok(DaemonCommand::ListInbox).await;
    let seen: Vec<ServerMessage> = watcher.aside.drain(..).collect();
    let updates = updates_of(&seen, &thread);
    assert!(updates.is_empty(), "{updates:?}");

    // Reading and renaming it show too.
    wire.ok(DaemonCommand::MarkRead {
        thread_id: thread.clone(),
    })
    .await;
    wire.ok(DaemonCommand::RenameThread {
        thread_id: thread.clone(),
        title: "Build fix".into(),
    })
    .await;
    assert_eq!(
        wire.refused(DaemonCommand::RenameThread {
            thread_id: thread.clone(),
            title: "  ".into(),
        })
        .await,
        ErrorCode::Invalid
    );
    let mut saw_cleared_inbox = false;
    let mut saw_renamed = false;
    soon(async {
        while !(saw_cleared_inbox && saw_renamed) {
            match watcher.next().await {
                ServerMessage::InboxUpdated { items } if items.is_empty() => {
                    saw_cleared_inbox = true;
                }
                ServerMessage::ThreadUpdated { summary }
                    if summary.thread_id == thread
                        && !summary.unread
                        && summary.title == "Build fix" =>
                {
                    saw_renamed = true;
                }
                _ => {}
            }
        }
    })
    .await;

    // An approval is in the inbox and posts a notification, once.
    script.ask(1, "a.txt").await;
    wait_update(&mut watcher, &thread, |summary| {
        summary.pending_approvals == 1
    })
    .await;
    let items = inbox(&mut watcher).await;
    assert_eq!(items[0].reason, InboxReason::Approval);
    assert_eq!(items[0].detail.as_deref(), Some("touch a.txt"));
    let expected = [(&thread, NotifyReason::Approval)];
    posted(&rig, &expected, "the approval notifies").await;
    assert_eq!(rig.notes()[0].title, "Build fix");

    // None for a thread someone is looking at. The update is sent before a
    // notification would be posted, so that is checked once the daemon has
    // stopped, at the end.
    let focused = wire.start_thread(native(), Some("second")).await.thread_id;
    let mut other = rig.script().await;
    other.started("native-2").await;
    other.turn(1).await;
    watcher
        .ok(DaemonCommand::SetFocus {
            thread_id: Some(focused.clone()),
        })
        .await;
    other.ask(1, "b.txt").await;
    wait_update(&mut watcher, &focused, |summary| {
        summary.pending_approvals == 1
    })
    .await;

    // Archived by one connection: it leaves the list for every watcher,
    // and its session is told to stop. The session's task holds the adapter
    // until it returns, which is after the last update it could send. It may
    // return at any time from here on (the daemon gives it only so long to
    // stop), so the holders are counted before.
    watcher.aside.clear();
    let holders = Arc::strong_count(&rig.adapter);
    wire.ok(DaemonCommand::ArchiveThread {
        thread_id: thread.clone(),
    })
    .await;
    assert_eq!(script.command().await, SessionCommand::Shutdown);
    let listed: Vec<Value> =
        serde_json::from_value(watcher.ok(DaemonCommand::ListThreads).await).expect("threads");
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0]["thread_id"], focused.0);
    let seen: Vec<ServerMessage> = watcher.aside.drain(..).collect();
    let removed = ServerMessage::ThreadRemoved {
        thread_id: thread.clone(),
    };
    let removed = seen.iter().position(|message| *message == removed);
    let after = &seen[removed.expect("it was removed")..];
    // Whatever its session does afterwards, no update for it follows.
    assert!(updates_of(after, &thread).is_empty(), "{after:?}");
    script.die();
    common::until(|| Arc::strong_count(&rig.adapter) < holders).await;
    let items = inbox(&mut watcher).await;
    assert!(
        items
            .iter()
            .all(|item| item.thread_id.as_ref() != Some(&thread))
    );
    let seen: Vec<ServerMessage> = watcher.aside.drain(..).collect();
    assert!(updates_of(&seen, &thread).is_empty(), "{seen:?}");
    for command in [
        DaemonCommand::MarkRead {
            thread_id: thread.clone(),
        },
        DaemonCommand::ArchiveThread {
            thread_id: thread.clone(),
        },
        say(&thread, "hello?"),
    ] {
        assert_eq!(wire.refused(command).await, ErrorCode::UnknownThread);
    }
    // A new watcher starts from the current set.
    let mut late = rig.dev().await;
    let all = late.subscribe_inbox().await;
    assert_eq!(all["threads"].as_array().expect("threads").len(), 1);
    assert_eq!(all["inbox"][0]["reason"], "approval");
    other.ended(Some(0)).await;
    rig.stop(true).await;
    posted(&rig, &expected, "once, and none for the focused thread").await;
}

#[tokio::test]
async fn rules_settings_and_probes() {
    let rig = Rig::start().await;
    let mut wire = rig.dev().await;

    let draft = |argv: &[&str]| RuleDraft {
        scope: RuleScope::Home,
        tool_kind: ToolKind::Execute,
        tool_name: None,
        matcher: RuleMatcher::CommandPrefix {
            argv: argv.iter().map(|word| (*word).to_owned()).collect(),
        },
        path_scope: None,
        decision: RuleDecision::Deny,
    };
    let created: Rule = serde_json::from_value(
        wire.ok(DaemonCommand::CreateRule {
            rule: draft(&["rm"]),
        })
        .await,
    )
    .expect("a rule");
    assert_eq!(created.origin, RuleOrigin::Settings);
    assert!(created.created_at_ms > 0);
    let second: Rule = serde_json::from_value(
        wire.ok(DaemonCommand::CreateRule {
            rule: draft(&["mv"]),
        })
        .await,
    )
    .expect("a rule");
    assert_ne!(created.id, second.id);
    assert_eq!(
        wire.refused(DaemonCommand::CreateRule { rule: draft(&[]) })
            .await,
        ErrorCode::Invalid
    );
    let listed: Vec<Rule> =
        serde_json::from_value(wire.ok(DaemonCommand::ListRules).await).expect("rules");
    assert_eq!(listed.len(), 2);
    wire.ok(DaemonCommand::DeleteRule {
        rule_id: created.id.clone(),
    })
    .await;
    let listed: Vec<Rule> =
        serde_json::from_value(wire.ok(DaemonCommand::ListRules).await).expect("rules");
    assert_eq!(listed, [second]);

    assert_eq!(wire.ok(DaemonCommand::GetSettings).await, json!({}));
    wire.ok(DaemonCommand::SetSetting {
        key: "theme".into(),
        value: json!({ "name": "dark" }),
    })
    .await;
    // Tests never touch the user's login services (`manage_service`).
    wire.ok(DaemonCommand::SetSetting {
        key: KEEP_RUNNING_SETTING.into(),
        value: json!(true),
    })
    .await;
    assert_eq!(
        wire.ok(DaemonCommand::GetSettings).await,
        json!({ KEEP_RUNNING_SETTING: true, "theme": { "name": "dark" } })
    );
    for (key, value) in [
        (KEEP_RUNNING_SETTING.to_owned(), json!("yes")),
        (String::new(), json!(1)),
        ("k".repeat(200), json!(1)),
    ] {
        assert_eq!(
            wire.refused(DaemonCommand::SetSetting { key, value }).await,
            ErrorCode::Invalid
        );
    }

    let probes: Vec<ProviderProbe> = serde_json::from_value(
        wire.ok(DaemonCommand::ProbeProviders {
            preset: atrium_protocol::policy::Preset::Home,
        })
        .await,
    )
    .expect("probes");
    assert_eq!(probes.len(), 1);
    assert_eq!(probes[0].provider, atrium_protocol::agent::Provider::Claude);
    assert!(probes[0].enforcement.is_some());
    assert_eq!(
        wire.refused(DaemonCommand::GetThread {
            thread_id: ThreadId("th-nobody".into())
        })
        .await,
        ErrorCode::UnknownThread
    );
}

#[tokio::test]
async fn an_export_is_private_and_removed_when_it_fails() {
    let mut rig = Rig::start().await;
    let mut wire = rig.dev().await;
    let (thread, mut script) = running(&mut rig, &mut wire).await;
    script.delta("m1", "The answer ").await;
    script.delta("m1", "is 42.").await;
    script.completed("m1", &["The answer ", "is 42."]).await;
    script.turn_done(1).await;
    wire.thread_when(&thread, |summary| summary.state == ThreadState::Idle)
        .await;

    let export = |thread: &ThreadId, format, path: &std::path::Path| DaemonCommand::ExportThread {
        thread_id: thread.clone(),
        format,
        path: path.to_string_lossy().into_owned(),
    };
    let markdown = rig.home.join("thread.md");
    let answer = wire
        .ok(export(&thread, ExportFormat::Markdown, &markdown))
        .await;
    let text = std::fs::read_to_string(&markdown).expect("the export");
    assert_eq!(answer["bytes"], text.len() as u64);
    assert_eq!(answer["damaged"], 0);
    assert!(text.contains("The answer is 42."), "{text}");
    let mode = std::fs::metadata(&markdown)
        .expect("stat")
        .permissions()
        .mode();
    assert_eq!(mode & 0o777, 0o600);

    let jsonl = rig.home.join("thread.jsonl");
    let answer = wire.ok(export(&thread, ExportFormat::Jsonl, &jsonl)).await;
    let text = std::fs::read_to_string(&jsonl).expect("the export");
    assert_eq!(answer["bytes"], text.len() as u64);
    assert_eq!(answer["damaged"], 0);
    assert!(text.lines().count() >= 4);

    // Never over something that exists, never a relative path, never into
    // a folder that isn't there.
    for path in [
        markdown.clone(),
        std::path::PathBuf::from("thread.md"),
        rig.home.join("nowhere/thread.md"),
    ] {
        assert_eq!(
            wire.refused(export(&thread, ExportFormat::Markdown, &path))
                .await,
            ErrorCode::Invalid,
            "{path:?}"
        );
    }
    assert_eq!(
        wire.refused(export(
            &ThreadId("th-nobody".into()),
            ExportFormat::Markdown,
            &rig.home.join("nobody.md")
        ))
        .await,
        ErrorCode::UnknownThread
    );
    assert!(!rig.home.join("nobody.md").exists());

    // A message that doesn't match its completion still exports as a marked
    // placeholder (CR-16), reporting the count in `damaged`.
    let damaged = wire.start_thread(native(), Some("go")).await.thread_id;
    let mut script = rig.script().await;
    script.started("native-2").await;
    script.turn(1).await;
    script.delta("m1", "one ").await;
    script.completed("m1", &["one ", "two"]).await;
    script.turn_done(1).await;
    wire.thread_when(&damaged, |summary| summary.state == ThreadState::Idle)
        .await;
    let damaged_md = rig.home.join("damaged.md");
    let answer = wire
        .ok(export(&damaged, ExportFormat::Markdown, &damaged_md))
        .await;
    let text = std::fs::read_to_string(&damaged_md).expect("damaged export");
    assert_eq!(answer["bytes"], text.len() as u64);
    assert_eq!(answer["damaged"], 1);
    assert!(text.contains("⚠ Damaged message"), "{text}");
    assert!(!text.contains("one "), "{text}");
}

#[tokio::test]
async fn export_thread_with_damaged_message_succeeds_with_damaged_count() {
    let mut rig = Rig::start().await;
    let mut wire = rig.dev().await;
    let (thread, mut script) = running(&mut rig, &mut wire).await;
    script.delta("m1", "First ").await;
    script.delta("m1", "reply.").await;
    script.completed("m1", &["First ", "reply."]).await;
    script.delta("m2", "DAMAGED_FRAG_ONE ").await;
    script.delta("m2", "DAMAGED_FRAG_TWO").await;
    script.completed("m2", &["completely different"]).await;
    script.delta("m3", "After.").await;
    script.completed("m3", &["After."]).await;
    script.turn_done(1).await;
    wire.thread_when(&thread, |summary| summary.state == ThreadState::Idle)
        .await;

    let export = |format, path: &std::path::Path| DaemonCommand::ExportThread {
        thread_id: thread.clone(),
        format,
        path: path.to_string_lossy().into_owned(),
    };

    let md_path = rig.home.join("damaged-thread.md");
    let md_answer = wire.ok(export(ExportFormat::Markdown, &md_path)).await;
    let md_text = std::fs::read_to_string(&md_path).expect("markdown export");
    assert_eq!(md_answer["bytes"], md_text.len() as u64);
    assert_eq!(md_answer["damaged"], 1);
    assert!(md_text.contains("First reply."), "{md_text}");
    assert!(md_text.contains("After."), "{md_text}");
    assert!(md_text.contains("⚠ Damaged message"), "{md_text}");
    assert!(md_text.contains("`m2`"), "{md_text}");
    for leaked in [
        "DAMAGED_FRAG_ONE",
        "DAMAGED_FRAG_TWO",
        "completely different",
    ] {
        assert!(!md_text.contains(leaked), "leaked {leaked}:\n{md_text}");
    }

    let jsonl_path = rig.home.join("damaged-thread.jsonl");
    let jsonl_answer = wire.ok(export(ExportFormat::Jsonl, &jsonl_path)).await;
    let jsonl_text = std::fs::read_to_string(&jsonl_path).expect("jsonl export");
    assert_eq!(jsonl_answer["bytes"], jsonl_text.len() as u64);
    assert_eq!(jsonl_answer["damaged"], 1);
    assert!(jsonl_text.contains("First reply."), "{jsonl_text}");
    assert!(jsonl_text.contains("After."), "{jsonl_text}");
    assert!(jsonl_text.contains("\"damaged\":true"), "{jsonl_text}");
    assert!(jsonl_text.contains("\"message_id\":\"m2\""), "{jsonl_text}");
    for leaked in [
        "DAMAGED_FRAG_ONE",
        "DAMAGED_FRAG_TWO",
        "completely different",
    ] {
        assert!(
            !jsonl_text.contains(leaked),
            "leaked {leaked}:\n{jsonl_text}"
        );
    }
}

#[tokio::test]
async fn the_synthetic_agent_runs_turns_and_stops() {
    let mut rig = Rig::start().await;
    let mut wire = rig.dev().await;
    let fake = |duration_ms| AgentLaunch::Fake {
        tokens_per_second: 2_000,
        chunk_chars: 16,
        duration_ms,
        tool_call_every_ms: 100,
        approval_at_ms: None,
        question_at_ms: None,
    };
    let thread = wire.start_thread(fake(300), Some("hi")).await.thread_id;
    wire.thread_when(&thread, |summary| summary.state == ThreadState::Idle)
        .await;
    let history = wire.history(&thread).await;
    let shape = kinds(&history);
    assert_eq!(
        shape[..3],
        ["session_started", "turn_started", "message_completed"]
    );
    assert_eq!(
        shape[shape.len() - 2..],
        ["message_completed", "turn_completed"]
    );
    assert_eq!(
        shape
            .iter()
            .filter(|kind| **kind == "tool_call_started")
            .count(),
        3
    );
    assert_eq!(
        shape
            .iter()
            .filter(|kind| **kind == "tool_call_finished")
            .count(),
        3
    );
    // 300 ms at 2,000 tokens a second, four characters a token.
    let text: String = history
        .iter()
        .filter_map(|event| match &event.envelope.event {
            AgentEvent::MessageDelta { text, .. } => Some(text.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(text.len(), 2_400);
    let completed = history
        .iter()
        .rev()
        .find_map(|event| match &event.envelope.event {
            AgentEvent::MessageCompleted {
                kind: MessageKind::Assistant,
                body,
                ..
            } => Some(body.clone()),
            _ => None,
        });
    assert_eq!(
        completed,
        Some(MessageBody::Streamed {
            chars: 2_400,
            deltas: 150,
            sha256: sha256_hex(&text),
        })
    );
    for (at, event) in history.iter().enumerate() {
        assert_eq!(event.envelope.seq, at as u64);
    }

    // A second turn, cut short.
    let long = wire.start_thread(fake(600_000), Some("hi")).await.thread_id;
    wire.thread_when(&long, |summary| summary.unread).await;
    wire.ok(DaemonCommand::ThreadCommand {
        thread_id: long.clone(),
        command: SessionCommand::Interrupt,
    })
    .await;
    wire.thread_when(&long, |summary| summary.state == ThreadState::Idle)
        .await;
    let history = wire.history(&long).await;
    assert!(matches!(
        history.last().expect("events").envelope.event,
        AgentEvent::TurnCompleted {
            outcome: TurnOutcome::Interrupted,
            ..
        }
    ));
    wire.ok(say(&long, "again")).await;
    wire.thread_when(&long, |summary| summary.state == ThreadState::Running)
        .await;
    wire.ok(shutdown(&long)).await;
    soon(async {
        while kinds(&wire.history(&long).await).last() != Some(&"session_ended") {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await;
    assert_eq!(wire.thread(&long).await.state, ThreadState::Ended);
    // Nothing to resume: it has no provider session.
    assert_eq!(
        wire.refused(DaemonCommand::ResumeThread { thread_id: long })
            .await,
        ErrorCode::Invalid
    );

    // A user message too long to store inline is kept whole, as deltas.
    let text = "é".repeat(40_000);
    let wordy = wire
        .start_thread(
            AgentLaunch::Fake {
                tokens_per_second: 0,
                chunk_chars: 1,
                duration_ms: 0,
                tool_call_every_ms: 0,
                approval_at_ms: None,
                question_at_ms: None,
            },
            Some(&text),
        )
        .await
        .thread_id;
    wire.thread_when(&wordy, |summary| summary.state == ThreadState::Idle)
        .await;
    let history = wire.history(&wordy).await;
    let parts: Vec<&str> = history
        .iter()
        .filter_map(|event| match &event.envelope.event {
            AgentEvent::MessageDelta {
                kind: MessageKind::User,
                text,
                ..
            } => Some(text.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(parts.len(), 2);
    assert!(
        parts
            .iter()
            .all(|part| part.len() <= atrium_protocol::limits::MAX_INLINE_MESSAGE_BYTES)
    );
    assert_eq!(parts.concat(), text);
    assert!(history.iter().any(|event| {
        event.envelope.event
            == AgentEvent::MessageCompleted {
                message_id: "u1".into(),
                kind: MessageKind::User,
                body: MessageBody::Streamed {
                    chars: 40_000,
                    deltas: 2,
                    sha256: sha256_hex(&text),
                },
                elapsed_ms: None,
            }
    }));
    rig.stop(true).await;
}

/// Gate review O2.3 (m8): a synthetic thread is listed under a real provider
/// (the wire needs one), but its exports name the synthetic agent; a Claude
/// thread's still say Claude Code.
#[tokio::test]
async fn a_synthetic_thread_exports_as_the_synthetic_agent() {
    let mut rig = Rig::start().await;
    let mut wire = rig.dev().await;
    let export = |thread: &ThreadId, format, path: &std::path::Path| DaemonCommand::ExportThread {
        thread_id: thread.clone(),
        format,
        path: path.to_string_lossy().into_owned(),
    };
    let agent_of = |jsonl: &str| -> Vec<Value> {
        jsonl
            .lines()
            .map(|line| serde_json::from_str::<Value>(line).expect("a JSON line"))
            .filter(|line| line["envelope"]["event"]["type"] == "session_started")
            .map(|line| line["agent"].clone())
            .collect()
    };

    let synthetic = wire
        .start_thread(
            AgentLaunch::Fake {
                tokens_per_second: 2_000,
                chunk_chars: 16,
                duration_ms: 100,
                tool_call_every_ms: 1_000,
                approval_at_ms: None,
                question_at_ms: None,
            },
            Some("hi"),
        )
        .await
        .thread_id;
    let summary = wire
        .thread_when(&synthetic, |summary| summary.state == ThreadState::Idle)
        .await;
    assert!(
        summary
            .native_session_id
            .as_deref()
            .is_some_and(|id| id.starts_with("atrium-fake:")),
        "{summary:?}"
    );
    let md = rig.home.join("synthetic.md");
    wire.ok(export(&synthetic, ExportFormat::Markdown, &md))
        .await;
    let text = std::fs::read_to_string(&md).expect("the export");
    assert!(
        text.contains("## Session 1: Synthetic agent (test)"),
        "{text}"
    );
    assert!(!text.contains("Claude Code"), "{text}");
    let jsonl = rig.home.join("synthetic.jsonl");
    wire.ok(export(&synthetic, ExportFormat::Jsonl, &jsonl))
        .await;
    let text = std::fs::read_to_string(&jsonl).expect("the export");
    assert_eq!(agent_of(&text), vec![json!("Synthetic agent (test)")]);
    assert!(!text.contains("Claude Code"), "{text}");

    // A thread of the (scripted) Claude adapter.
    let (claude, mut script) = running(&mut rig, &mut wire).await;
    script.delta("m1", "Hello.").await;
    script.completed("m1", &["Hello."]).await;
    script.turn_done(1).await;
    wire.thread_when(&claude, |summary| summary.state == ThreadState::Idle)
        .await;
    let md = rig.home.join("claude.md");
    wire.ok(export(&claude, ExportFormat::Markdown, &md)).await;
    let text = std::fs::read_to_string(&md).expect("the export");
    assert!(text.contains("## Session 1: Claude Code"), "{text}");
    assert!(!text.contains("Synthetic agent"), "{text}");
    let jsonl = rig.home.join("claude.jsonl");
    wire.ok(export(&claude, ExportFormat::Jsonl, &jsonl)).await;
    let text = std::fs::read_to_string(&jsonl).expect("the export");
    assert_eq!(agent_of(&text), vec![json!("Claude Code")]);
    rig.stop(true).await;
}

#[tokio::test]
async fn a_snapshot_is_made_once_a_day_when_no_turn_runs() {
    let mut rig = Rig::start_with(|options| {
        options.snapshot_check_every = Duration::from_millis(50);
    })
    .await;
    let dir = rig.paths.snapshots_dir.clone();
    let count = || std::fs::read_dir(&dir).map_or(0, |entries| entries.count());
    common::until(|| count() == 1).await;
    // Not again at the next look: today's exists. A snapshot holds up every
    // append until it is made, so an event that is stored says that the
    // snapshots begun before it are done, the first one here and any wrong
    // one during the wait. The wait gives the daemon time for several looks.
    // Nothing visible says that it had one: on a stalled machine a wrong
    // snapshot could be missed, but a right daemon can't fail.
    let mut wire = rig.dev().await;
    let thread = wire.start_thread(native(), Some("go")).await.thread_id;
    let mut script = rig.script().await;
    script.started("native-1").await;
    wire.thread_when(&thread, |summary| summary.state == ThreadState::Idle)
        .await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    // (not a turn: while one runs, no snapshot is made at all)
    let before = wire.thread(&thread).await.last_event;
    script
        .emit(AgentEvent::ContextUpdated {
            used_tokens: 1,
            window_tokens: None,
        })
        .await;
    wire.thread_when(&thread, |summary| summary.last_event > before)
        .await;
    assert_eq!(count(), 1);
    let file = std::fs::read_dir(&dir)
        .expect("the folder")
        .next()
        .expect("a file")
        .expect("an entry")
        .path();
    let mode = std::fs::metadata(&file).expect("stat").permissions().mode();
    assert_eq!(mode & 0o777, 0o600);

    // With none left, a new one is due, but not while a turn runs.
    script.turn(1).await;
    wire.thread_when(&thread, |summary| summary.state == ThreadState::Running)
        .await;
    std::fs::remove_file(&file).expect("removes");
    tokio::time::sleep(Duration::from_millis(300)).await;
    let before = wire.thread(&thread).await.last_event;
    script.delta("m", "more").await;
    wire.thread_when(&thread, |summary| summary.last_event > before)
        .await;
    assert_eq!(count(), 0);
    script.turn_done(1).await;
    wire.thread_when(&thread, |summary| summary.state == ThreadState::Idle)
        .await;
    common::until(|| count() == 1).await;
}

#[tokio::test]
async fn an_event_the_store_refuses_fails_the_session() {
    let mut rig = Rig::start().await;
    let mut wire = rig.dev().await;
    let (thread, mut script) = running(&mut rig, &mut wire).await;
    // Over `MAX_EVENT_BYTES`: only a bug in an adapter gets here.
    let huge = "x".repeat(atrium_protocol::limits::MAX_EVENT_BYTES + 1);
    script.delta("m", &huge).await;
    let summary = wire
        .thread_when(&thread, |summary| {
            matches!(summary.state, ThreadState::Failed { .. })
        })
        .await;
    let ThreadState::Failed { message } = summary.state else {
        unreachable!()
    };
    assert!(message.contains("couldn't be stored"), "{message}");
    // Nothing of the refused batch is stored, and the incarnation is closed
    // with the error first.
    let history = wire.history(&thread).await;
    assert_eq!(
        kinds(&history),
        [
            "session_started",
            "turn_started",
            "error",
            "turn_completed",
            "session_ended"
        ]
    );
    assert!(matches!(
        history[3].envelope.event,
        AgentEvent::TurnCompleted {
            outcome: TurnOutcome::Failed,
            ..
        }
    ));
    // The closing events continue the stored sequence: the refused event's
    // number is not skipped.
    for (at, event) in history.iter().enumerate() {
        assert_eq!(event.envelope.seq, at as u64);
    }
    // The session was let go of: its command channel is closed.
    assert_eq!(soon(script.commands.recv()).await, None);
    assert_eq!(
        wire.refused(say(&thread, "hi")).await,
        ErrorCode::NotRunning
    );
}

#[tokio::test]
async fn a_process_the_adapter_left_running_is_killed_or_reported() {
    let mut rig = Rig::start().await;
    let mut wire = rig.dev().await;
    *rig.adapter.start.lock().expect("lock") = Start::Process;
    let alive = |pid: u32| {
        std::process::Command::new("kill")
            .args(["-0", &pid.to_string()])
            .stderr(std::process::Stdio::null())
            .status()
            .is_ok_and(|status| status.success())
    };

    // The adapter's stream stops while its provider is still running. The
    // daemon kills the provider's group; here something still reaps it, as
    // an adapter's own cleanup would.
    let thread = wire.start_thread(native(), Some("go")).await.thread_id;
    let mut script = rig.script().await;
    script.command().await;
    script.started("native-1").await;
    script.turn(1).await;
    wire.thread_when(&thread, |summary| summary.state == ThreadState::Running)
        .await;
    let mut provider = script.process.take().expect("a process");
    let pid = provider.identity.pid;
    assert!(alive(pid));
    let reaping = tokio::spawn(async move { provider.child.wait().await });
    script.die();
    let summary = wire
        .thread_when(&thread, |summary| {
            matches!(summary.state, ThreadState::Interrupted { .. })
        })
        .await;
    assert_eq!(
        summary.state,
        ThreadState::Interrupted {
            cleanup: Cleanup::Verified
        }
    );
    let status = soon(reaping).await.expect("joins").expect("waits");
    assert!(!status.success(), "it was killed");
    assert!(!alive(pid));
    rig.stop(true).await;
}

#[tokio::test]
async fn a_dead_provider_nobody_reaped_is_not_called_stopped() {
    let mut rig = Rig::start().await;
    let mut wire = rig.dev().await;
    *rig.adapter.start.lock().expect("lock") = Start::Process;
    let thread = wire.start_thread(native(), Some("go")).await.thread_id;
    let mut script = rig.script().await;
    script.command().await;
    script.started("native-1").await;
    script.turn(1).await;
    wire.thread_when(&thread, |summary| summary.state == ThreadState::Running)
        .await;
    // The adapter's stream stops and nothing reaps its provider: killed, it
    // is still a member of its group, so the daemon can't tell that the
    // group is empty. It says so instead of calling the thread stopped.
    script.die();
    let summary = wire
        .thread_when(&thread, |summary| {
            matches!(summary.state, ThreadState::Interrupted { .. })
        })
        .await;
    assert_eq!(
        summary.state,
        ThreadState::Interrupted {
            cleanup: Cleanup::Unverified
        }
    );
    soon(async {
        while kinds(&wire.history(&thread).await).last() != Some(&"session_ended") {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await;
    assert_eq!(
        kinds(&wire.history(&thread).await),
        [
            "session_started",
            "turn_started",
            "turn_completed",
            "session_ended"
        ]
    );
    // The closing events don't take it back.
    assert_eq!(
        wire.thread(&thread).await.state,
        ThreadState::Interrupted {
            cleanup: Cleanup::Unverified
        }
    );
    inbox_when(&mut wire, |items| {
        items.iter().any(|item| {
            item.reason == InboxReason::CleanupUnverified
                && item.thread_id.as_ref() == Some(&thread)
        })
    })
    .await;
    rig.stop(true).await;
}

#[tokio::test]
async fn a_session_that_takes_no_commands_can_still_be_stopped() {
    let mut rig = Rig::start().await;
    let mut wire = rig.dev().await;
    // Its command queue is full from the start, so the thread's first
    // message can't be handed over.
    *rig.adapter.start.lock().expect("lock") = Start::Clogged;
    let thread = wire.start_thread(native(), Some("go")).await.thread_id;
    let mut script = rig.script().await;
    script.started("native-1").await;
    wire.thread_when(&thread, |summary| summary.state == ThreadState::Idle)
        .await;
    // The stop gets through all the same, and the incarnation is closed
    // once the provider is gone.
    wire.ok(shutdown(&thread)).await;
    script.die();
    wire.thread_when(&thread, |summary| {
        summary.state == ThreadState::Ended
            && summary.last_event > Some(atrium_protocol::wire::EventId(0))
    })
    .await;
    soon(async {
        while kinds(&wire.history(&thread).await).last() != Some(&"session_ended") {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await;
    assert_eq!(
        kinds(&wire.history(&thread).await),
        ["session_started", "session_ended"]
    );
    // And the daemon itself stops, with nothing held.
    rig.stop(true).await;
    assert!(!rig.paths.socket.exists());
}

#[tokio::test]
async fn a_new_inbox_subscriber_gets_current_summaries() {
    let mut rig = Rig::start().await;
    let mut wire = rig.dev().await;
    let (thread, mut script) = running(&mut rig, &mut wire).await;
    // Text alone refreshes nobody's list after the first delta.
    for n in 0..5 {
        let before = wire.thread(&thread).await.last_event;
        script.delta("m", &format!("{n} ")).await;
        wire.thread_when(&thread, |summary| summary.last_event > before)
            .await;
    }
    let current = wire.thread(&thread).await;
    let mut late = rig.dev().await;
    let all = late.subscribe_inbox().await;
    assert_eq!(all["threads"][0]["last_event"], json!(current.last_event));
}

#[tokio::test]
async fn the_synthetic_agent_says_when_it_does_not_queue_a_message() {
    let mut rig = Rig::start().await;
    let mut wire = rig.dev().await;
    let thread = wire
        .start_thread(
            AgentLaunch::Fake {
                tokens_per_second: 100,
                chunk_chars: 16,
                duration_ms: 600_000,
                tool_call_every_ms: 0,
                approval_at_ms: None,
                question_at_ms: None,
            },
            Some("hi"),
        )
        .await
        .thread_id;
    wire.thread_when(&thread, |summary| summary.unread).await;
    // Two more than wait while a turn runs.
    for n in 0..atrium_agents::MAX_QUEUED_MESSAGES + 2 {
        wire.ok(say(&thread, &format!("message {n}"))).await;
    }
    soon(async {
        loop {
            let refused = wire
                .history(&thread)
                .await
                .iter()
                .filter(|event| {
                    matches!(event.envelope.event, AgentEvent::Error { fatal: false, .. })
                })
                .count();
            if refused == 2 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await;
    // Not a failure of the session.
    assert_eq!(wire.thread(&thread).await.state, ThreadState::Running);
    wire.ok(shutdown(&thread)).await;
    rig.stop(true).await;
}

#[tokio::test]
async fn a_stopped_session_with_unverified_cleanup_becomes_interrupted() {
    let mut rig = Rig::start().await;
    let mut wire = rig.dev().await;
    *rig.adapter.start.lock().expect("lock") = Start::Process;
    let thread = wire.start_thread(native(), Some("go")).await.thread_id;
    let mut script = rig.script().await;
    script.command().await;
    script.started("native-1").await;
    script.turn(1).await;
    wire.thread_when(&thread, |summary| summary.state == ThreadState::Running)
        .await;
    // User stops the session (moves to Ended), then the stream drops without
    // SessionEnded and nobody reaps the provider process.
    wire.ok(shutdown(&thread)).await;
    wire.thread_when(&thread, |summary| summary.state == ThreadState::Ended)
        .await;
    assert_eq!(script.command().await, SessionCommand::Shutdown);
    script.die();
    let summary = wire
        .thread_when(&thread, |summary| {
            matches!(summary.state, ThreadState::Interrupted { .. })
        })
        .await;
    assert_eq!(
        summary.state,
        ThreadState::Interrupted {
            cleanup: Cleanup::Unverified
        }
    );
    soon(async {
        while kinds(&wire.history(&thread).await).last() != Some(&"session_ended") {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await;
    assert_eq!(
        wire.thread(&thread).await.state,
        ThreadState::Interrupted {
            cleanup: Cleanup::Unverified
        }
    );
    inbox_when(&mut wire, |items| {
        items.iter().any(|item| {
            item.reason == InboxReason::CleanupUnverified
                && item.thread_id.as_ref() == Some(&thread)
        })
    })
    .await;
    rig.stop(true).await;
}

#[tokio::test]
async fn resume_keeps_effort_and_non_home_preset() {
    let mut rig = Rig::start().await;
    let mut wire = rig.dev().await;
    let launch = AgentLaunch::Native {
        provider: Provider::Claude,
        model: Some("claude-sonnet".into()),
        effort: Some("high".into()),
        preset: Preset::FullAccess,
    };
    let thread = wire.start_thread(launch, Some("go")).await.thread_id;
    let mut script = rig.script().await;
    assert_eq!(script.config.model.as_deref(), Some("claude-sonnet"));
    assert_eq!(script.config.effort.as_deref(), Some("high"));
    assert_eq!(
        script.config.permissions,
        atrium_agents::PermissionPolicy::FullAccess
    );
    assert_eq!(
        script
            .config
            .gate
            .check(&Script::write_check(1, "a.txt"))
            .await,
        GateDecision::Allow
    );
    script.command().await;
    script.started("native-1").await;
    script.ended(Some(0)).await;
    wire.thread_when(&thread, |summary| summary.state == ThreadState::Ended)
        .await;

    wire.ok(DaemonCommand::ResumeThread {
        thread_id: thread.clone(),
    })
    .await;
    let mut resumed = rig.script().await;
    assert_eq!(resumed.config.model.as_deref(), Some("claude-sonnet"));
    assert_eq!(resumed.config.effort.as_deref(), Some("high"));
    assert_eq!(
        resumed.config.permissions,
        atrium_agents::PermissionPolicy::FullAccess
    );
    assert_eq!(
        resumed
            .config
            .gate
            .check(&Script::write_check(1, "a.txt"))
            .await,
        GateDecision::Allow
    );
    resumed.started("native-1").await;
    resumed.ended(Some(0)).await;
    wire.thread_when(&thread, |summary| summary.state == ThreadState::Ended)
        .await;
    rig.stop(true).await;
}

async fn wait_update(
    watcher: &mut Wire,
    thread: &ThreadId,
    check: impl Fn(&atrium_protocol::thread::ThreadSummary) -> bool,
) -> atrium_protocol::thread::ThreadSummary {
    soon(async {
        loop {
            if let ServerMessage::ThreadUpdated { summary } = watcher.next().await
                && summary.thread_id == *thread
                && check(&summary)
            {
                return summary;
            }
        }
    })
    .await
}

#[tokio::test]
async fn resume_right_after_final_state_in_a_tight_loop() {
    let mut rig = Rig::start().await;
    let mut watcher = rig.dev().await;
    assert_eq!(
        watcher.subscribe_inbox().await,
        json!({ "threads": [], "inbox": [] })
    );
    let mut wire = rig.dev().await;
    let thread = wire.start_thread(native(), None).await.thread_id;
    let mut script = Some(rig.script().await);
    script.as_mut().unwrap().started("native-1").await;
    wait_update(&mut watcher, &thread, |s| s.state == ThreadState::Idle).await;

    let mut expected_incarnation = 1u64;
    for round in 0..201u64 {
        match round % 4 {
            // 0: Ended via SessionEnded(0)
            0 => {
                script.take().unwrap().ended(Some(0)).await;
                wait_update(&mut watcher, &thread, |s| {
                    s.incarnation as u64 == expected_incarnation && s.state == ThreadState::Ended
                })
                .await;
            }
            // 1: Interrupted via SessionEnded(1)
            1 => {
                script.take().unwrap().ended(Some(1)).await;
                wait_update(&mut watcher, &thread, |s| {
                    s.incarnation as u64 == expected_incarnation
                        && matches!(s.state, ThreadState::Interrupted { .. })
                })
                .await;
            }
            // 2: Failed via Start::Fail (then reset to Start::Script to resume again)
            2 => {
                script.take().unwrap().ended(Some(0)).await;
                wait_update(&mut watcher, &thread, |s| {
                    s.incarnation as u64 == expected_incarnation && s.state == ThreadState::Ended
                })
                .await;
                *rig.adapter.start.lock().expect("lock") = Start::Fail;
                let failed = wire
                    .ok(DaemonCommand::ResumeThread {
                        thread_id: thread.clone(),
                    })
                    .await;
                expected_incarnation += 1;
                assert_eq!(failed["incarnation"], expected_incarnation);
                wait_update(&mut watcher, &thread, |s| {
                    s.incarnation as u64 == expected_incarnation
                        && matches!(s.state, ThreadState::Failed { .. })
                })
                .await;
                *rig.adapter.start.lock().expect("lock") = Start::Script;
            }
            // 3: Ended immediately via user Shutdown while provider finishes asynchronously
            _ => {
                let mut ending_script = script.take().unwrap();
                tokio::spawn(async move {
                    if ending_script.command().await == SessionCommand::Shutdown {
                        ending_script.ended(Some(0)).await;
                    }
                });
                wire.ok(shutdown(&thread)).await;
                wait_update(&mut watcher, &thread, |s| {
                    s.incarnation as u64 == expected_incarnation && s.state == ThreadState::Ended
                })
                .await;
            }
        }

        let resumed = wire
            .ok(DaemonCommand::ResumeThread {
                thread_id: thread.clone(),
            })
            .await;
        expected_incarnation += 1;
        assert_eq!(resumed["incarnation"], expected_incarnation);

        let mut next = rig.script().await;
        next.started("native-1").await;
        wait_update(&mut watcher, &thread, |s| {
            s.incarnation as u64 == expected_incarnation && s.state == ThreadState::Idle
        })
        .await;
        script = Some(next);
    }

    // Two concurrent ResumeThreads right after Ended: one wins, one is refused.
    script.take().unwrap().ended(Some(0)).await;
    wait_update(&mut watcher, &thread, |s| {
        s.incarnation as u64 == expected_incarnation && s.state == ThreadState::Ended
    })
    .await;
    let mut second_wire = rig.dev().await;
    let (a, b) = tokio::join!(
        wire.command(DaemonCommand::ResumeThread {
            thread_id: thread.clone(),
        }),
        second_wire.command(DaemonCommand::ResumeThread {
            thread_id: thread.clone(),
        }),
    );
    match (a, b) {
        (Ok(val), Err((ErrorCode::Invalid, _))) | (Err((ErrorCode::Invalid, _)), Ok(val)) => {
            assert_eq!(val["incarnation"], expected_incarnation + 1);
        }
        other => panic!("expected exactly one winner and one Invalid refusal: {other:?}"),
    }
    let mut last = rig.script().await;
    last.started("native-1").await;
    last.ended(Some(0)).await;
    wait_update(&mut watcher, &thread, |s| {
        s.incarnation as u64 == expected_incarnation + 1 && s.state == ThreadState::Ended
    })
    .await;
    rig.stop(true).await;
}
