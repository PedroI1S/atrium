//! What can come between a thread's command and its session: the deadline, a
//! store that refuses, an archive. Nothing here runs a check or an agent.
use std::time::Instant;

use atrium_protocol::limits::COMMAND_DEADLINE;
use atrium_protocol::wire::DaemonCommand;

use super::*;
use crate::checks::tests::{Bench, SOON, native, stop, until};
use crate::commands::{archive_thread, list_threads, prepare, resume_thread, start_thread};

const CONFIG: &str = "[checks]\na = 'true'";

async fn bench() -> Bench {
    Bench::new(CONFIG).await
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

/// D4: a start that the store refuses leaves nothing that a client sees, and
/// what it stored before goes as soon as the store lets it.
#[tokio::test]
async fn a_start_the_store_refuses_is_taken_back() {
    let mut bench = bench().await;
    let linked = bench.linked.clone();
    let inner = bench.inner().clone();
    for refused in ["begin_incarnation", "signal"] {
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

/// A start that waits for `Edit` has nothing to wait for once the daemon
/// stops, and leaves nothing.
#[tokio::test]
async fn a_stop_ends_a_start_that_waits_for_the_edit() {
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

/// D2: the session before can take longer to end than a command may.
#[tokio::test]
async fn a_resume_answers_by_its_deadline_and_starts_nothing_after_it() {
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
