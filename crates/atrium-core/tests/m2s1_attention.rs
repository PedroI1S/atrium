//! M2 stage 1 (contract `docs/contracts/m2-stage1.md`, M2S1-08, S12):
//! attention for `InboxReason::ChecksFailed`.

use atrium_core::attention::{rank_inbox, should_notify_checks_failed};
use atrium_protocol::agent::Provider;
use atrium_protocol::checks::CheckRunId;
use atrium_protocol::limits::NOTIFY_MIN_INTERVAL;
use atrium_protocol::thread::{
    Cleanup, InboxReason, Location, ThreadId, ThreadState, ThreadSummary,
};

fn thread(id: &str, state: ThreadState, unread: bool, since: Option<u64>) -> ThreadSummary {
    ThreadSummary {
        thread_id: ThreadId(id.into()),
        title: format!("title {id}"),
        provider: Provider::Claude,
        model: None,
        location: Location::Home,
        state,
        enforcement: None,
        incarnation: 1,
        native_session_id: None,
        last_event: None,
        unread,
        pending_approvals: 0,
        pending_questions: 0,
        attention_since_ms: since,
        attention_detail: None,
        created_at_ms: 1,
        updated_at_ms: 2,
        checks_failed: None,
    }
}

fn run(id: &str) -> Option<CheckRunId> {
    Some(CheckRunId(id.into()))
}

fn flagged(id: &str, state: ThreadState, unread: bool, since: Option<u64>) -> ThreadSummary {
    let mut t = thread(id, state, unread, since);
    t.checks_failed = run("run-1");
    t.attention_detail = Some("Checks failed: fmt, clippy".into());
    t
}

/// M2S1-08.
#[test]
fn checks_failed_ranks_below_cleanup_unverified() {
    let unverified = ThreadState::Interrupted {
        cleanup: Cleanup::Unverified,
    };
    let threads = vec![
        thread("reply", ThreadState::Idle, true, Some(1)),
        flagged("checks", ThreadState::Idle, false, Some(2)),
        thread("cleanup", unverified, false, Some(3)),
        thread(
            "failed",
            ThreadState::Failed {
                message: "boom".into(),
            },
            false,
            Some(4),
        ),
    ];
    let items = rank_inbox(&threads, Some(9));
    let order: Vec<(Option<&str>, InboxReason)> = items
        .iter()
        .map(|i| (i.thread_id.as_ref().map(|t| t.0.as_str()), i.reason))
        .collect();
    assert_eq!(
        order,
        vec![
            (None, InboxReason::StorageFull),
            (Some("failed"), InboxReason::Failed),
            (Some("cleanup"), InboxReason::CleanupUnverified),
            (Some("checks"), InboxReason::ChecksFailed),
            (Some("reply"), InboxReason::Reply),
        ]
    );

    // A flagged thread that is also unread appears once, as ChecksFailed.
    let both = rank_inbox(&[flagged("x", ThreadState::Idle, true, Some(1))], None);
    assert_eq!(both.len(), 1);
    assert_eq!(both[0].reason, InboxReason::ChecksFailed);

    // A state that needs the user outranks the flag on the same thread.
    let needs = rank_inbox(
        &[flagged("y", ThreadState::NeedsApproval, false, None)],
        None,
    );
    assert_eq!(needs[0].reason, InboxReason::Approval);

    // Within the reason: oldest first.
    let two = rank_inbox(
        &[
            flagged("late", ThreadState::Idle, false, Some(20)),
            flagged("early", ThreadState::Idle, false, Some(10)),
        ],
        None,
    );
    assert_eq!(two[0].thread_id.as_ref().unwrap().0, "early");
}

/// M2S1-08: `attention_detail` carries "Checks failed: <names>".
#[test]
fn checks_failed_keeps_attention_fields() {
    let t = flagged("t", ThreadState::Idle, false, Some(42));
    let items = rank_inbox(&[t], None);
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].since_ms, 42);
    assert_eq!(items[0].title, "title t");
    assert_eq!(
        items[0].detail.as_deref(),
        Some("Checks failed: fmt, clippy")
    );

    // Without attention_since_ms the thread's update time is used.
    let items = rank_inbox(&[flagged("u", ThreadState::Idle, false, None)], None);
    assert_eq!(items[0].since_ms, 2);

    // No flag, not unread: not in the inbox.
    assert!(rank_inbox(&[thread("n", ThreadState::Idle, false, None)], None).is_empty());
}

/// M2S1-08.
#[test]
fn notify_checks_failed_is_honoured() {
    let interval = NOTIFY_MIN_INTERVAL.as_millis() as u64;
    let a = run("a");
    let b = run("b");
    let now = 10 * interval;

    // New flag, switch on: notifies.
    assert!(should_notify_checks_failed(
        None,
        a.as_ref(),
        true,
        false,
        None,
        now
    ));
    // Switch off: never.
    assert!(!should_notify_checks_failed(
        None,
        a.as_ref(),
        false,
        false,
        None,
        now
    ));
    // Focused thread: no.
    assert!(!should_notify_checks_failed(
        None,
        a.as_ref(),
        true,
        true,
        None,
        now
    ));
    // Unchanged or cleared flag: no.
    assert!(!should_notify_checks_failed(
        a.as_ref(),
        a.as_ref(),
        true,
        false,
        None,
        now
    ));
    assert!(!should_notify_checks_failed(
        a.as_ref(),
        None,
        true,
        false,
        None,
        now
    ));
    assert!(!should_notify_checks_failed(
        None, None, true, false, None, now
    ));
    // A different failed run notifies again.
    assert!(should_notify_checks_failed(
        a.as_ref(),
        b.as_ref(),
        true,
        false,
        None,
        now
    ));
    // Minimum interval since the last notification.
    assert!(!should_notify_checks_failed(
        None,
        a.as_ref(),
        true,
        false,
        Some(now - interval + 1),
        now
    ));
    assert!(should_notify_checks_failed(
        None,
        a.as_ref(),
        true,
        false,
        Some(now - interval),
        now
    ));
}
