//! The exact fields, and the wait for a worktree that is being created, which
//! until stage B nothing but a test can start.
use std::time::Duration;

use atrium_protocol::wire::ServerMessage;

use super::*;
use crate::Daemon;
use crate::checks::tests::{SOON, git, project, stop};

fn location(tree: &WorktreeSummary) -> Location {
    Location::Worktree {
        workspace_id: tree.workspace_id.clone(),
        worktree_id: tree.worktree_id.clone(),
    }
}

fn post(daemon: &Daemon, tree: &WorktreeSummary, state: WorktreeState) {
    let mut worktree = tree.clone();
    worktree.state = state;
    let message = ServerMessage::WorktreeUpdated { worktree };
    daemon.inner.hub().ws.post(message);
}

#[tokio::test]
async fn a_place_is_the_registered_worktree_or_nothing() {
    let temp = tempfile::tempdir_in("/tmp").unwrap();
    let (daemon, main, linked) = project(temp.path()).await;
    let inner = &daemon.inner;
    let find = async |tree: &WorktreeSummary| {
        let location = location(tree);
        let found = resolve(inner, &location, CancelToken::default());
        tokio::time::timeout(SOON, found).await.unwrap()
    };
    let common = Path::new(&main.path).join(".git");
    let own = common.join("worktrees/linked");
    for (tree, dirs) in [
        (&main, vec![common.clone()]),
        (&linked, vec![own.clone(), common.clone()]),
    ] {
        let place = find(tree).await.unwrap();
        assert_eq!(place.cwd, Path::new(&tree.path));
        assert_eq!(place.folder, Some(place.cwd));
        assert_eq!(place.git_dirs, dirs);
        assert_eq!(place.workspace_id, Some(tree.workspace_id.clone()));
    }
    let home = resolve(inner, &Location::Home, CancelToken::default()).await;
    let home = home.unwrap();
    assert_eq!(home.cwd, inner.home);
    assert_eq!((home.folder, home.workspace_id), (None, None));
    assert!(home.git_dirs.is_empty());

    // The folder is a link to the worktree, which was moved.
    let (folder, moved) = (Path::new(&linked.path), temp.path().join("moved"));
    fs::rename(folder, &moved).unwrap();
    std::os::unix::fs::symlink(&moved, folder).unwrap();
    assert!(find(&linked).await.unwrap_err().contains("replaced"));
    fs::remove_file(folder).unwrap();
    // It belongs to another repository.
    fs::create_dir(folder).unwrap();
    git(folder, &["init", "-b", "dev"]);
    assert!(find(&linked).await.unwrap_err().contains("repository"));
    fs::remove_dir_all(folder).unwrap();
    // It is gone.
    assert!(find(&linked).await.is_err());
    stop(daemon).await;
}

/// `StartThread` and `ResumeThread` both end in `launch`. A removal holds
/// `Edit` from its look at the sessions to the last post.
#[tokio::test]
async fn a_launch_that_meets_a_removal_starts_nothing() {
    use crate::sessions::{Agent, Launch};
    let temp = tempfile::tempdir_in("/tmp").unwrap();
    let (daemon, _, linked) = project(temp.path()).await;
    let inner = &daemon.inner;
    let preset = atrium_protocol::policy::Preset::Normal;
    let new = atrium_core::NewThread {
        provider: crate::fake::PROVIDER,
        model: None,
        effort: None,
        preset,
        location: location(&linked),
        title: "thread".into(),
    };
    let thread = inner.store.create_thread(new).await.unwrap().thread_id;
    let launch = Launch {
        agent: Agent::Fake(crate::fake::Params {
            tokens_per_second: 100,
            chunk_chars: 8,
            duration_ms: 10,
            tool_call_every_ms: 0,
            approval_at_ms: None,
            question_at_ms: None,
        }),
        provider: crate::fake::PROVIDER,
        model: None,
        effort: None,
        preset,
        location: location(&linked),
        until: None,
        resume: Some("native".into()),
        message: None,
    };
    let edit = inner.ws.edit(inner).await.unwrap();
    let launching = tokio::spawn({
        let inner = inner.clone();
        async move { inner.launch(&thread, launch).await.map(|_| ()) }
    });
    tokio::time::sleep(Duration::from_millis(50)).await;
    // The removal sees no session yet, so it goes through.
    assert!(inner.sessions().is_empty());
    let worktree_id = linked.worktree_id.clone();
    let removed = ServerMessage::WorktreeRemoved { worktree_id };
    inner.hub().ws.post(removed);
    drop(edit);
    let refused = tokio::time::timeout(SOON, launching).await.unwrap();
    assert_eq!(
        refused.unwrap().unwrap_err().0,
        atrium_protocol::wire::ErrorCode::UnknownTarget
    );
    assert!(inner.sessions().is_empty());
    stop(daemon).await;
}

#[tokio::test]
async fn a_session_waits_for_its_worktree_and_for_nothing_else() {
    let temp = tempfile::tempdir_in("/tmp").unwrap();
    let (daemon, _, linked) = project(temp.path()).await;
    let start = |cancel: &CancelToken| {
        post(&daemon, &linked, WorktreeState::Creating);
        let (inner, location, cancel) = (daemon.inner.clone(), location(&linked), cancel.clone());
        tokio::spawn(async move { resolve(&inner, &location, cancel).await })
    };
    let never = CancelToken::default();
    let mut waiting = start(&never);
    // An update that doesn't end the creation doesn't end the wait.
    post(&daemon, &linked, WorktreeState::Creating);
    let early = tokio::time::timeout(Duration::from_millis(200), &mut waiting).await;
    assert!(early.is_err(), "{early:?}");
    post(&daemon, &linked, WorktreeState::Ready);
    let place = tokio::time::timeout(SOON, waiting).await.unwrap().unwrap();
    assert_eq!(place.unwrap().cwd, Path::new(&linked.path));

    let waiting = start(&never);
    let message = "no such base".to_owned();
    post(&daemon, &linked, WorktreeState::Failed { message });
    let failed = tokio::time::timeout(SOON, waiting).await.unwrap().unwrap();
    assert!(failed.unwrap_err().contains("no such base"));

    let waiting = start(&never);
    let worktree_id = linked.worktree_id.clone();
    let gone = ServerMessage::WorktreeRemoved { worktree_id };
    daemon.inner.hub().ws.post(gone);
    let gone = tokio::time::timeout(SOON, waiting).await.unwrap().unwrap();
    assert!(gone.unwrap_err().contains("gone"));

    let stopped = CancelToken::default();
    let waiting = start(&stopped);
    stopped.cancel();
    let stopped = tokio::time::timeout(SOON, waiting).await.unwrap().unwrap();
    assert_eq!(stopped.unwrap_err(), "stopped");
    stop(daemon).await;
}
