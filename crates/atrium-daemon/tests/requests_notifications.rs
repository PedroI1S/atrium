use std::time::Duration;

use atrium_daemon::{
    NOTIFY_APPROVAL_SETTING, NOTIFY_FAILED_SETTING, NOTIFY_QUESTION_SETTING, NotifyReason,
};
use atrium_protocol::agent::SessionCommand;
use atrium_protocol::thread::{ThreadId, ThreadState};
use atrium_protocol::wire::{AgentLaunch, DaemonCommand, ErrorCode};
use serde_json::{Value, json};

mod common;

use common::{Rig, SOON, Start, native};

fn fake_approval() -> AgentLaunch {
    AgentLaunch::Fake {
        tokens_per_second: 100,
        chunk_chars: 8,
        duration_ms: 2_000,
        tool_call_every_ms: 0,
        approval_at_ms: Some(10),
        question_at_ms: None,
    }
}

fn fake_question() -> AgentLaunch {
    AgentLaunch::Fake {
        tokens_per_second: 100,
        chunk_chars: 8,
        duration_ms: 2_000,
        tool_call_every_ms: 0,
        approval_at_ms: None,
        question_at_ms: Some(10),
    }
}

fn interrupt(thread_id: &ThreadId) -> DaemonCommand {
    DaemonCommand::ThreadCommand {
        thread_id: thread_id.clone(),
        command: SessionCommand::Interrupt,
    }
}

async fn set_setting(wire: &mut common::Wire, key: &str, value: Value) {
    wire.ok(DaemonCommand::SetSetting {
        key: key.into(),
        value,
    })
    .await;
}

/// Waits, with a limit, until as many notifications as `expected` are there,
/// then checks that they are exactly those, in order. A thread's new state is
/// in the store, where `thread_when` reads it, before its notification is
/// posted, so seeing the state isn't enough.
///
/// A notification that must not be there is only caught if it was posted by
/// now: call this after something that comes later than its posting would.
async fn posted(rig: &Rig, expected: &[(&ThreadId, NotifyReason)], what: &str) {
    // Past the limit, the comparison below says which are missing.
    let _ = tokio::time::timeout(SOON, async {
        while rig.notes().len() < expected.len() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await;
    let notes = rig.notes();
    let seen: Vec<_> = notes.iter().map(|n| (&n.thread_id, n.reason)).collect();
    assert_eq!(seen, expected, "{what}");
}

#[tokio::test]
async fn notify_settings_require_booleans() {
    let mut rig = Rig::start().await;
    let mut wire = rig.dev().await;

    for key in [
        NOTIFY_APPROVAL_SETTING,
        NOTIFY_QUESTION_SETTING,
        NOTIFY_FAILED_SETTING,
    ] {
        for bad in [json!("yes"), json!(1), json!(null)] {
            assert_eq!(
                wire.refused(DaemonCommand::SetSetting {
                    key: key.into(),
                    value: bad,
                })
                .await,
                ErrorCode::Invalid
            );
        }
        set_setting(&mut wire, key, json!(false)).await;
    }

    let settings = wire.ok(DaemonCommand::GetSettings).await;
    assert_eq!(
        settings,
        json!({
            NOTIFY_APPROVAL_SETTING: false,
            NOTIFY_QUESTION_SETTING: false,
            NOTIFY_FAILED_SETTING: false,
        })
    );

    rig.stop(true).await;
}

#[tokio::test]
async fn notify_switches_gate_each_reason_and_persist_across_restart() {
    let mut rig = Rig::start().await;
    let mut wire = rig.dev().await;

    // A fake thread that is idle again is past its notification: its session
    // stores the next events only once the ones before were shown and posted.
    // A failed thread has nothing later to wait for but the daemon's stop,
    // which waits for its session's task.

    // 1. Default (absent): all three notify.
    let t_a1 = wire
        .start_thread(fake_approval(), Some("a1"))
        .await
        .thread_id;
    wire.thread_when(&t_a1, |s| s.state == ThreadState::NeedsApproval)
        .await;
    wire.ok(interrupt(&t_a1)).await;
    wire.thread_when(&t_a1, |s| s.state == ThreadState::Idle)
        .await;

    let t_q1 = wire
        .start_thread(fake_question(), Some("q1"))
        .await
        .thread_id;
    wire.thread_when(&t_q1, |s| s.state == ThreadState::NeedsInput)
        .await;
    wire.ok(interrupt(&t_q1)).await;
    wire.thread_when(&t_q1, |s| s.state == ThreadState::Idle)
        .await;

    *rig.adapter.start.lock().expect("lock") = Start::Fail;
    let t_f1 = wire.start_thread(native(), Some("f1")).await.thread_id;
    wire.thread_when(&t_f1, |s| matches!(s.state, ThreadState::Failed { .. }))
        .await;
    *rig.adapter.start.lock().expect("lock") = Start::Script;

    let mut expected = vec![
        (&t_a1, NotifyReason::Approval),
        (&t_q1, NotifyReason::Question),
        (&t_f1, NotifyReason::Failed),
    ];
    posted(&rig, &expected, "all three notify by default").await;

    // 2. Disable notify_approval: approval does not post, question and failed still post.
    set_setting(&mut wire, NOTIFY_APPROVAL_SETTING, json!(false)).await;
    let t_a2 = wire
        .start_thread(fake_approval(), Some("a2"))
        .await
        .thread_id;
    wire.thread_when(&t_a2, |s| s.state == ThreadState::NeedsApproval)
        .await;
    wire.ok(interrupt(&t_a2)).await;
    wire.thread_when(&t_a2, |s| s.state == ThreadState::Idle)
        .await;
    posted(&rig, &expected, "approval notification suppressed").await;

    let t_q2 = wire
        .start_thread(fake_question(), Some("q2"))
        .await
        .thread_id;
    wire.thread_when(&t_q2, |s| s.state == ThreadState::NeedsInput)
        .await;
    wire.ok(interrupt(&t_q2)).await;
    wire.thread_when(&t_q2, |s| s.state == ThreadState::Idle)
        .await;
    expected.push((&t_q2, NotifyReason::Question));
    posted(&rig, &expected, "question still notifies").await;

    *rig.adapter.start.lock().expect("lock") = Start::Fail;
    let t_f2 = wire.start_thread(native(), Some("f2")).await.thread_id;
    wire.thread_when(&t_f2, |s| matches!(s.state, ThreadState::Failed { .. }))
        .await;
    *rig.adapter.start.lock().expect("lock") = Start::Script;
    // Before the switch below: it would suppress one not posted yet.
    expected.push((&t_f2, NotifyReason::Failed));
    posted(&rig, &expected, "failed still notifies").await;

    // 3. Re-enable approval, disable question & failed, and restart to verify startup loading.
    set_setting(&mut wire, NOTIFY_APPROVAL_SETTING, json!(true)).await;
    set_setting(&mut wire, NOTIFY_QUESTION_SETTING, json!(false)).await;
    set_setting(&mut wire, NOTIFY_FAILED_SETTING, json!(false)).await;
    drop(wire);
    rig.stop(true).await;
    posted(&rig, &expected, "nothing more by the first stop").await;
    rig.boot(|_| {}).await;
    let mut wire = rig.dev().await;

    let t_q3 = wire
        .start_thread(fake_question(), Some("q3"))
        .await
        .thread_id;
    wire.thread_when(&t_q3, |s| s.state == ThreadState::NeedsInput)
        .await;
    wire.ok(interrupt(&t_q3)).await;
    wire.thread_when(&t_q3, |s| s.state == ThreadState::Idle)
        .await;
    posted(&rig, &expected, "question stayed suppressed after restart").await;

    *rig.adapter.start.lock().expect("lock") = Start::Fail;
    let t_f3 = wire.start_thread(native(), Some("f3")).await.thread_id;
    wire.thread_when(&t_f3, |s| matches!(s.state, ThreadState::Failed { .. }))
        .await;
    *rig.adapter.start.lock().expect("lock") = Start::Script;
    // Too early to say that nothing was posted for it: the checks below do.

    let t_a3 = wire
        .start_thread(fake_approval(), Some("a3"))
        .await
        .thread_id;
    wire.thread_when(&t_a3, |s| s.state == ThreadState::NeedsApproval)
        .await;
    wire.ok(interrupt(&t_a3)).await;
    wire.thread_when(&t_a3, |s| s.state == ThreadState::Idle)
        .await;
    expected.push((&t_a3, NotifyReason::Approval));
    posted(
        &rig,
        &expected,
        "re-enabled approval notifies after restart",
    )
    .await;

    rig.stop(true).await;
    posted(&rig, &expected, "failed stayed suppressed after restart").await;
}
