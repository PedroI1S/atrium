//! What can come between a thread's command and its session: the deadline, a
//! store that refuses, an archive. Nothing here runs a check or an agent.
use std::time::Instant;

use atrium_protocol::limits::COMMAND_DEADLINE;
use atrium_protocol::wire::{ClientMessage, CommandResult, DaemonCommand, ServerMessage};
use serde_json::{Value, json};
use tokio::net::UnixStream;

use super::*;
use crate::checks::tests::gates::Started;
use crate::checks::tests::{Bench, SOON, connect, isolated, native, receive, send, stop, until};
use crate::commands::{archive_thread, list_threads, prepare, resume_thread, start_thread};

const CONFIG: &str = "[checks]\na = 'true'";

async fn bench() -> Bench {
    Bench::new(CONFIG).await
}

async fn ask(client: &mut UnixStream, request_id: u64, command: DaemonCommand) {
    send(
        client,
        json!(ClientMessage::Command {
            request_id,
            command
        }),
    )
    .await;
}

async fn answer(client: &mut UnixStream, expected: u64) -> Result<Value, ErrorCode> {
    let ServerMessage::Response { request_id, result } = receive(client).await else {
        panic!("expected a command response")
    };
    assert_eq!(request_id, expected);
    match result {
        CommandResult::Ok { value } => Ok(value),
        CommandResult::Err { code, .. } => Err(code),
    }
}

fn start_linked(bench: &Bench) -> DaemonCommand {
    DaemonCommand::StartThread {
        agent: native(Preset::Normal),
        message: None,
        location: LocationRequest::Existing {
            worktree_id: bench.linked.worktree_id.clone(),
        },
    }
}

#[tokio::test]
async fn removal_and_a_hidden_start_exclude_each_other() {
    if !isolated("sessions::tests::removal_and_a_hidden_start_exclude_each_other").await {
        return;
    }
    for reserved in [false, true] {
        let mut bench = bench().await;
        let mut starts = connect(bench.inner()).await;
        let mut removes = connect(bench.inner()).await;
        let call = if reserved {
            "begin_incarnation"
        } else {
            "create_thread"
        };
        let held = bench.gates.before(call);
        ask(&mut starts, 1, start_linked(&bench)).await;
        held.reached().await;
        let workspace_id = bench.main.workspace_id.clone();
        let root_id = bench.main.root_id.clone();
        ask(
            &mut removes,
            1,
            DaemonCommand::RemoveRoot {
                workspace_id: workspace_id.clone(),
                root_id,
            },
        )
        .await;
        let expected = if reserved {
            Err(ErrorCode::Busy)
        } else {
            Ok(Value::Null)
        };
        assert_eq!(answer(&mut removes, 1).await, expected);
        ask(
            &mut removes,
            2,
            DaemonCommand::RemoveWorkspace { workspace_id },
        )
        .await;
        assert_eq!(answer(&mut removes, 2).await, expected);
        drop(held);
        let result = answer(&mut starts, 1).await;
        if reserved {
            result.unwrap();
            drop(bench.agent().await);
        } else {
            assert_eq!(result, Err(ErrorCode::UnknownTarget));
            assert!(bench.agents.try_recv().is_err());
            assert!(bench.inner().store.threads().await.unwrap().is_empty());
            for (request, command) in [
                (2, DaemonCommand::ListThreads),
                (3, DaemonCommand::ListInbox),
            ] {
                ask(&mut starts, request, command).await;
                assert_eq!(answer(&mut starts, request).await.unwrap(), json!([]));
            }
        }
        stop(bench.daemon).await;
    }
}

/// `Busy` while a session of the workspace has no end in the store.
async fn remove_workspace(bench: &Bench) -> Result<(), ErrorCode> {
    let workspace_id = bench.main.workspace_id.clone();
    let remove = DaemonCommand::RemoveWorkspace { workspace_id };
    let removed = crate::workspaces::command(bench.inner(), remove).await;
    removed.map(|_| ()).map_err(|(code, _)| code)
}

/// A thread in the linked worktree whose first session has ended.
async fn resumable(bench: &mut Bench) -> ThreadId {
    let linked = bench.linked.clone();
    let thread = bench.start(&linked).await.unwrap().unwrap().thread_id;
    let mut agent = bench.agent().await;
    agent.named().await;
    let inner = bench.inner();
    until(async || inner.store.resume_id(&thread).await.unwrap().is_some()).await;
    drop(agent);
    until(async || inner.sessions().is_empty()).await;
    thread
}

/// S14: past its deadline the command starts nothing, also when the store
/// answers later. Nor does it leave a thread or an open incarnation.
#[tokio::test]
async fn a_session_that_was_stored_too_late_never_starts() {
    if !isolated("sessions::tests::a_session_that_was_stored_too_late_never_starts").await {
        return;
    }
    let mut bench = bench().await;
    let linked = bench.linked.clone();
    let stored = bench.gates.after("signal");
    let late = bench.start(&linked);
    stored.reached().await;
    let inner = bench.inner().clone();
    // Nobody hears of a thread that may never start.
    assert!(inner.hub().members(&linked.worktree_id).is_empty());
    assert_eq!(inner.store.threads().await.unwrap().len(), 1);
    assert!(list_threads(&inner).await.unwrap().is_empty());
    assert_eq!(inner.sessions().len(), 1);
    let refused = late.await.unwrap().unwrap_err();
    assert_eq!(refused.0, ErrorCode::DeadlineExceeded);
    bench.gates.clear("signal");
    drop(stored);
    until(async || inner.store.threads().await.unwrap().is_empty()).await;
    until(async || inner.sessions().is_empty()).await;
    assert!(bench.agents.try_recv().is_err());
    assert_eq!(remove_workspace(&bench).await, Ok(()));
    stop(bench.daemon).await;
}

/// A list can be read before the start and returned after it. Its old
/// snapshot must not expose the unpublished thread, even with a known id.
#[tokio::test]
async fn a_list_cannot_publish_a_pending_start() {
    if !isolated("sessions::tests::a_list_cannot_publish_a_pending_start").await {
        return;
    }
    let mut bench = bench().await;
    let held = bench.gates.before("signal");
    let start = bench.start(&bench.linked);
    held.reached().await;
    let thread_id = bench
        .inner()
        .store
        .threads()
        .await
        .unwrap()
        .pop()
        .unwrap()
        .thread_id;
    let mut client = connect(bench.inner()).await;
    ask(&mut client, 1, DaemonCommand::GetThread { thread_id }).await;
    assert_eq!(answer(&mut client, 1).await, Err(ErrorCode::UnknownThread));
    let listed = bench.gates.after("threads");
    ask(&mut client, 2, DaemonCommand::ListThreads).await;
    listed.reached().await;
    drop(held);
    let accepted = start.await.unwrap().unwrap();
    drop(listed);
    assert_eq!(answer(&mut client, 2).await.unwrap(), json!([]));
    assert_eq!(accepted.title, crate::commands::UNTITLED);
    drop(bench.agent().await);
    stop(bench.daemon).await;
}

/// D4: a start that the store refuses leaves nothing that a client sees, and
/// what it stored before goes as soon as the store lets it.
#[tokio::test]
async fn a_start_the_store_refuses_is_taken_back() {
    if !isolated("sessions::tests::a_start_the_store_refuses_is_taken_back").await {
        return;
    }
    let mut bench = bench().await;
    let linked = bench.linked.clone();
    let inner = bench.inner().clone();
    for refused in ["begin_incarnation", "signal", "rename"] {
        bench.gates.fail(refused);
        bench.gates.fail("archive");
        let error = bench.start(&linked).await.unwrap().unwrap_err();
        assert_eq!(error.0, ErrorCode::Internal, "{refused}");
        assert!(inner.hub().members(&linked.worktree_id).is_empty());
        assert!(inner.sessions().is_empty());
        assert_eq!(inner.store.threads().await.unwrap().len(), 1);
        bench.gates.clear(refused);
        bench.gates.clear("archive");
        until(async || inner.store.threads().await.unwrap().is_empty()).await;
    }
    assert!(bench.agents.try_recv().is_err());
    until(async || remove_workspace(&bench).await.is_ok()).await;
    stop(bench.daemon).await;
}

/// S13: a resume that fails after it began an incarnation, and can't close it
/// at once, leaves it open for a moment. The next resume comes before the
/// second try: it closes that one, or nothing ever would.
#[tokio::test]
async fn a_second_resume_closes_what_a_failed_one_began() {
    if !isolated("sessions::tests::a_second_resume_closes_what_a_failed_one_began").await {
        return;
    }
    let mut bench = bench().await;
    let thread = resumable(&mut bench).await;
    let inner = bench.inner().clone();
    bench.gates.fail("signal");
    bench.gates.fail("append");
    let refused = resume_thread(&inner, &thread).await.unwrap_err();
    assert_eq!(refused.0, ErrorCode::Internal);
    bench.gates.clear("signal");
    bench.gates.clear("append");
    resume_thread(&inner, &thread).await.unwrap();
    drop(bench.agent().await);
    until(async || inner.sessions().is_empty()).await;
    let stored = inner.store.thread(&thread).await.unwrap().unwrap();
    assert_eq!(stored.incarnation, 3);
    until(async || remove_workspace(&bench).await.is_ok()).await;
    stop(bench.daemon).await;
}

/// What the hub tells who follows the inbox. Unlike `ListThreads`, nothing
/// filters it.
async fn followed(inner: &crate::Inner) -> Value {
    let mut client = connect(inner).await;
    let request_id = 1;
    send(
        &mut client,
        json!(ClientMessage::SubscribeInbox { request_id }),
    )
    .await;
    answer(&mut client, request_id).await.unwrap()["threads"].take()
}

/// The same daemon again, with nothing in the way of its stores.
fn again(bench: &Bench) -> crate::Options {
    let before = &bench.inner().options;
    let mut options = crate::Options::new(before.paths.clone(), before.home.clone());
    options.dev_socket = true;
    options.unit_paths_runner = None;
    options
}

/// `m1.md` §7: a full disk doesn't keep the daemon from starting, also when it
/// was the reason that a start couldn't be taken back. Nobody sees that thread
/// meanwhile, and it goes as soon as there is space.
#[tokio::test]
async fn a_restart_on_a_full_disk_takes_a_failed_start_back_later() {
    use std::sync::atomic::AtomicU64;
    if !isolated("sessions::tests::a_restart_on_a_full_disk_takes_a_failed_start_back_later").await
    {
        return;
    }
    let bench = bench().await;
    bench.gates.fail("begin_incarnation");
    bench.gates.fail("archive");
    let refused = bench.start(&bench.linked).await.unwrap().unwrap_err();
    assert_eq!(refused.0, ErrorCode::Internal);
    let mut options = again(&bench);
    let free = Arc::new(AtomicU64::new(0));
    let space = free.clone();
    options.store.free_space = Arc::new(move || space.load(Ordering::Relaxed));
    let workspace_id = bench.main.workspace_id.clone();
    stop(bench.daemon).await;

    let daemon = crate::Daemon::start(options).await.unwrap();
    let inner = &daemon.inner;
    assert_eq!(inner.store.threads().await.unwrap().len(), 1);
    assert_eq!(followed(inner).await, json!([]));
    assert!(list_threads(inner).await.unwrap().is_empty());
    free.store(u64::MAX, Ordering::Relaxed);
    until(async || inner.store.threads().await.unwrap().is_empty()).await;
    let remove = DaemonCommand::RemoveWorkspace { workspace_id };
    crate::workspaces::command(inner, remove).await.unwrap();
    stop(daemon).await;
}

/// A restart after any failed step finishes the same rollback. In particular,
/// a failed append must leave the incarnation visible to M1 recovery.
#[tokio::test]
async fn a_restart_finishes_taking_back_a_failed_start() {
    if !isolated("sessions::tests::a_restart_finishes_taking_back_a_failed_start").await {
        return;
    }
    for (fail, also) in [
        ("signal", "append"),
        ("signal", "archive"),
        ("begin_incarnation", "archive"),
    ] {
        let mut bench = bench().await;
        let mut client = connect(bench.inner()).await;
        bench.gates.fail(fail);
        bench.gates.fail(also);
        ask(&mut client, 1, start_linked(&bench)).await;
        assert_eq!(answer(&mut client, 1).await, Err(ErrorCode::Internal));
        assert!(bench.agents.try_recv().is_err());
        assert_eq!(bench.inner().store.threads().await.unwrap().len(), 1);
        let options = again(&bench);
        stop(bench.daemon).await;
        let daemon = crate::Daemon::start(options).await.unwrap();
        assert!(daemon.inner.store.threads().await.unwrap().is_empty());
        assert_eq!(followed(&daemon.inner).await, json!([]));
        let mut client = connect(&daemon.inner).await;
        ask(&mut client, 1, DaemonCommand::ListThreads).await;
        assert_eq!(answer(&mut client, 1).await.unwrap(), json!([]));
        ask(
            &mut client,
            2,
            DaemonCommand::RemoveWorkspace {
                workspace_id: bench.main.workspace_id,
            },
        )
        .await;
        answer(&mut client, 2).await.unwrap();
        stop(daemon).await;
    }
}

/// A start that waits for `Edit` has nothing to wait for once the daemon
/// stops, and leaves nothing.
#[tokio::test]
async fn a_stop_ends_a_start_that_waits_for_the_edit() {
    if !isolated("sessions::tests::a_stop_ends_a_start_that_waits_for_the_edit").await {
        return;
    }
    let mut bench = bench().await;
    let linked = bench.linked.clone();
    let inner = bench.inner().clone();
    let edit = inner.ws.edit(&inner).await.unwrap();
    let start = bench.start(&linked);
    until(async || !inner.store.threads().await.unwrap().is_empty()).await;
    let stopped = Instant::now();
    bench.daemon.stop(true);
    let refused = start.await.unwrap().unwrap_err();
    assert_eq!(refused.0, ErrorCode::Busy);
    assert!(stopped.elapsed() < COMMAND_DEADLINE / 2);
    drop(edit);
    assert!(inner.sessions().is_empty());
    assert!(bench.agents.try_recv().is_err());
    stop(bench.daemon).await;
}

#[tokio::test]
async fn a_resume_does_not_block_the_next_command_on_its_connection() {
    if !isolated("sessions::tests::a_resume_does_not_block_the_next_command_on_its_connection")
        .await
    {
        return;
    }
    let mut bench = bench().await;
    let thread_id = resumable(&mut bench).await;
    let held = bench.gates.before("resume_id");
    let mut client = connect(bench.inner()).await;
    ask(&mut client, 1, DaemonCommand::ResumeThread { thread_id }).await;
    held.reached().await;
    ask(&mut client, 2, DaemonCommand::ListInbox).await;
    answer(&mut client, 2).await.unwrap();
    drop(held);
    answer(&mut client, 1).await.unwrap();
    drop(bench.agent().await);
    stop(bench.daemon).await;
}

/// A Home thread that can be resumed, and its first agent.
async fn at_home(bench: &mut Bench) -> (ThreadId, Started) {
    let inner = bench.inner().clone();
    let start = prepare(&inner, native(Preset::Home), true).unwrap();
    let started = start_thread(&inner, start, None, Location::Home, None).await;
    let started: ThreadSummary = serde_json::from_value(started.unwrap()).unwrap();
    let mut first = bench.agent().await;
    first.named().await;
    let thread = started.thread_id;
    until(async || inner.store.resume_id(&thread).await.unwrap().is_some()).await;
    (thread, first)
}

/// Once the daemon has ended its sessions, no resume starts another one,
/// whatever it was waiting for.
#[tokio::test]
async fn a_home_resume_starts_nothing_once_the_daemon_stops() {
    if !isolated("sessions::tests::a_home_resume_starts_nothing_once_the_daemon_stops").await {
        return;
    }
    // It waits for the session before to end, or for the store.
    for ending in [true, false] {
        let mut bench = bench().await;
        let (thread, first) = at_home(&mut bench).await;
        let inner = bench.inner().clone();
        let resume = {
            let (inner, thread) = (inner.clone(), thread.clone());
            async move { resume_thread(&inner, &thread).await }
        };
        let resuming = if ending {
            let live = inner.sessions()[&thread].clone();
            live.stop();
            let resuming = tokio::spawn(resume);
            until(async || live.done.receiver_count() > 0).await;
            bench.daemon.stop(true);
            drop(first);
            stop(bench.daemon).await;
            resuming
        } else {
            drop(first);
            until(async || inner.sessions().is_empty()).await;
            let held = bench.gates.before("resume_id");
            let resuming = tokio::spawn(resume);
            held.reached().await;
            stop(bench.daemon).await;
            drop(held);
            resuming
        };
        let refused = resuming.await.unwrap().unwrap_err();
        assert_eq!(refused.0, ErrorCode::Invalid);
        assert!(bench.agents.try_recv().is_err());
        assert!(inner.sessions().is_empty());
        let stored = inner.store.thread(&thread).await.unwrap().unwrap();
        assert_eq!(stored.incarnation, 1);
    }
}

/// Home resume used to run inline even when the client went away. Moving
/// it off the reader must not drop a reservation half way through launch.
#[tokio::test]
async fn a_home_resume_survives_a_disconnect_during_launch() {
    if !isolated("sessions::tests::a_home_resume_survives_a_disconnect_during_launch").await {
        return;
    }
    let mut bench = bench().await;
    let (thread_id, first) = at_home(&mut bench).await;
    let mut client = connect(bench.inner()).await;
    drop(first);
    until(async || bench.inner().sessions().is_empty()).await;
    let slots = bench.inner().slow.available_permits();
    let held = bench.gates.before("begin_incarnation");
    ask(&mut client, 2, DaemonCommand::ResumeThread { thread_id }).await;
    held.reached().await;
    assert_eq!(bench.inner().slow.available_permits(), slots - 1);
    drop(client);
    until(async || bench.inner().slow.available_permits() == slots).await;
    drop(held);
    drop(bench.agent().await);
    until(async || bench.inner().sessions().is_empty()).await;
    stop(bench.daemon).await;
}

/// D2: the session before can take longer to end than a command may.
#[tokio::test]
async fn a_resume_answers_by_its_deadline_and_starts_nothing_after_it() {
    if !isolated("sessions::tests::a_resume_answers_by_its_deadline_and_starts_nothing_after_it")
        .await
    {
        return;
    }
    let mut bench = bench().await;
    let linked = bench.linked.clone();
    let thread = bench.start(&linked).await.unwrap().unwrap().thread_id;
    let mut agent = bench.agent().await;
    agent.named().await;
    let inner = bench.inner().clone();
    until(async || inner.store.resume_id(&thread).await.unwrap().is_some()).await;
    // This agent doesn't end when it is told to.
    let live = inner.sessions().get(&thread).cloned().unwrap();
    live.stop();
    let asked = Instant::now();
    let refused = resume_thread(&inner, &thread).await.unwrap_err();
    assert_eq!(refused.0, ErrorCode::DeadlineExceeded);
    assert!(asked.elapsed() < COMMAND_DEADLINE + SOON / 4);
    assert!(!inner.sessions().is_empty(), "it was still ending");
    // The outer deadline can answer first. The inner wait must also
    // release its receiver before we let this agent finish.
    until(async || live.done.receiver_count() == 0).await;
    assert!(
        !inner.sessions().is_empty(),
        "the wait ended only with teardown"
    );
    drop(agent);
    until(async || inner.sessions().is_empty()).await;
    // The next one starts exactly one agent: the refused one is out of it.
    resume_thread(&inner, &thread).await.unwrap();
    let agent = bench.agent().await;
    assert_eq!(agent.config.cwd, std::path::Path::new(&linked.path));
    drop(agent);
    until(async || inner.sessions().is_empty()).await;
    assert!(bench.agents.try_recv().is_err());
    let stored = inner.store.thread(&thread).await.unwrap().unwrap();
    assert_eq!(stored.incarnation, 2);
    stop(bench.daemon).await;
}

/// An archived thread gets no session, wherever the archive falls into the
/// resume that would start one.
#[tokio::test]
async fn an_archived_thread_gets_no_session() {
    if !isolated("sessions::tests::an_archived_thread_gets_no_session").await {
        return;
    }
    let mut bench = bench().await;
    let inner = bench.inner().clone();
    let resume = |thread: &ThreadId| {
        let (inner, thread) = (inner.clone(), thread.clone());
        tokio::spawn(async move { resume_thread(&inner, &thread).await })
    };

    // Before the session has its place.
    let thread = resumable(&mut bench).await;
    let held = bench.gates.before("resume_id");
    let resuming = resume(&thread);
    held.reached().await;
    archive_thread(&inner, &thread).await.unwrap();
    bench.gates.clear("resume_id");
    drop(held);
    let refused = resuming.await.unwrap().unwrap_err();
    assert_eq!(refused.0, ErrorCode::UnknownThread);
    assert!(inner.sessions().is_empty());

    // After it, and before the agent starts.
    let thread = resumable(&mut bench).await;
    let held = bench.gates.before("begin_incarnation");
    let resuming = resume(&thread);
    held.reached().await;
    archive_thread(&inner, &thread).await.unwrap();
    bench.gates.clear("begin_incarnation");
    drop(held);
    resuming.await.unwrap().unwrap();
    until(async || inner.sessions().is_empty()).await;
    assert!(bench.agents.try_recv().is_err());

    // All of it, after the archive had looked for a session.
    let thread = resumable(&mut bench).await;
    let held = bench.gates.before("archive");
    let archiving = tokio::spawn({
        let (inner, thread) = (inner.clone(), thread.clone());
        async move { archive_thread(&inner, &thread).await }
    });
    held.reached().await;
    resume(&thread).await.unwrap().unwrap();
    let agent = bench.agent().await;
    bench.gates.clear("archive");
    drop(held);
    archiving.await.unwrap().unwrap();
    let live = inner.sessions().get(&thread).cloned().unwrap();
    assert!(live.is_terminal(), "the archive ends it");
    drop(agent);
    until(async || inner.sessions().is_empty()).await;
    assert!(inner.store.threads().await.unwrap().is_empty());
    stop(bench.daemon).await;
}

/// Home is there at once, so nothing but the archive itself can keep the agent
/// from starting. Several times: an agent that is started and stopped at the
/// same moment would win only some of them.
#[tokio::test]
async fn an_archived_home_thread_starts_no_agent() {
    if !isolated("sessions::tests::an_archived_home_thread_starts_no_agent").await {
        return;
    }
    let mut bench = bench().await;
    let inner = bench.inner().clone();
    for _ in 0..10 {
        let held = bench.gates.before("begin_incarnation");
        let start = prepare(&inner, native(Preset::Home), true).unwrap();
        let starting = tokio::spawn({
            let inner = inner.clone();
            async move { start_thread(&inner, start, None, Location::Home, None).await }
        });
        held.reached().await;
        let thread = inner.sessions().keys().next().unwrap().clone();
        archive_thread(&inner, &thread).await.unwrap();
        bench.gates.clear("begin_incarnation");
        drop(held);
        starting.await.unwrap().unwrap();
        until(async || inner.sessions().is_empty()).await;
        assert!(bench.agents.try_recv().is_err());
    }
    stop(bench.daemon).await;
}
