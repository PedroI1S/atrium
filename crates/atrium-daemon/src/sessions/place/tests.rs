//! The exact fields, the wait for a worktree that is being created, and what
//! can take the folder's place.
use std::pin::Pin;
use std::task::Poll;

use atrium_core::LeafId;
use atrium_protocol::wire::ServerMessage;

use super::*;
use crate::Daemon;
use crate::checks::tests::{Bench, SOON, git, project, stop};

/// Runs `what` as far as it goes without anything else happening: whether it
/// waits now. There is no moment at which it only hasn't begun yet.
async fn waits<T>(mut what: Pin<&mut impl Future<Output = T>>) -> bool {
    std::future::poll_fn(|cx| Poll::Ready(what.as_mut().poll(cx).is_pending())).await
}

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
        decision: None,
        pending_title: Some("thread".into()),
        resume: Some("native".into()),
        message: None,
    };
    let edit = inner.ws.edit(inner).await.unwrap();
    let mut launching = Box::pin(inner.launch(&thread, launch));
    // It goes as far as it can without `Edit`.
    assert!(waits(launching.as_mut()).await);
    // The removal sees no session yet, so it goes through.
    assert!(inner.sessions().is_empty());
    let worktree_id = linked.worktree_id.clone();
    let removed = ServerMessage::WorktreeRemoved { worktree_id };
    inner.hub().ws.post(removed);
    drop(edit);
    let refused = tokio::time::timeout(SOON, launching).await.unwrap();
    assert_eq!(
        refused.map(|_| ()).unwrap_err().0,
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
        Box::pin(async move { resolve(&inner, &location, cancel).await })
    };
    // Each one has looked at the worktree, and waits, before it changes.
    let never = CancelToken::default();
    let mut waiting = start(&never);
    assert!(waits(waiting.as_mut()).await);
    // An update that doesn't end the creation doesn't end the wait.
    post(&daemon, &linked, WorktreeState::Creating);
    assert!(waits(waiting.as_mut()).await);
    post(&daemon, &linked, WorktreeState::Ready);
    let place = tokio::time::timeout(SOON, waiting).await.unwrap();
    assert_eq!(place.unwrap().cwd, Path::new(&linked.path));

    let mut waiting = start(&never);
    assert!(waits(waiting.as_mut()).await);
    let message = "no such base".to_owned();
    post(&daemon, &linked, WorktreeState::Failed { message });
    let failed = tokio::time::timeout(SOON, waiting).await.unwrap();
    assert!(failed.unwrap_err().contains("no such base"));

    let mut waiting = start(&never);
    assert!(waits(waiting.as_mut()).await);
    let worktree_id = linked.worktree_id.clone();
    let gone = ServerMessage::WorktreeRemoved { worktree_id };
    daemon.inner.hub().ws.post(gone);
    let gone = tokio::time::timeout(SOON, waiting).await.unwrap();
    assert!(gone.unwrap_err().contains("gone"));

    let stopped = CancelToken::default();
    let mut waiting = start(&stopped);
    assert!(waits(waiting.as_mut()).await);
    stopped.cancel();
    let stopped = tokio::time::timeout(SOON, waiting).await.unwrap();
    assert_eq!(stopped.unwrap_err(), "stopped");
    stop(daemon).await;
}

/// S1: a linked worktree's folder is told by what git says is its own, not by
/// any worktree's `.git` file in it, and is looked at again after git has.
#[tokio::test]
async fn a_folder_that_another_one_replaces_is_no_place() {
    if !crate::checks::tests::isolated(
        "sessions::place::tests::a_folder_that_another_one_replaces_is_no_place",
    )
    .await
    {
        return;
    }
    let bench = Bench::new("[checks]\na = 'true'").await;
    let inner = bench.inner();
    let folder = Path::new(&bench.linked.path);
    let place = location(&bench.linked);
    let find = || resolve(inner, &place, CancelToken::default());
    let sibling = folder.with_file_name("sibling");
    let main = Path::new(&bench.main.path);
    let path = sibling.to_str().unwrap();
    git(main, &["worktree", "add", "-b", "sibling", path]);
    let own = fs::read(folder.join(".git")).unwrap();
    fs::copy(sibling.join(".git"), folder.join(".git")).unwrap();
    let refused = find().await.unwrap_err();
    assert!(refused.contains("another worktree"), "{refused}");
    fs::write(folder.join(".git"), own).unwrap();
    assert_eq!(find().await.unwrap().cwd, folder);

    // While git looks, a link to the real worktree takes its place.
    let held = bench.gates.before("confirm_git");
    let mut finding = Box::pin(find());
    tokio::select! {
        found = &mut finding => panic!("{found:?}"),
        () = held.reached() => {}
    }
    let moved = folder.with_file_name("moved");
    fs::rename(folder, &moved).unwrap();
    std::os::unix::fs::symlink(&moved, folder).unwrap();
    bench.gates.clear("confirm_git");
    drop(held);
    let refused = tokio::time::timeout(SOON, finding).await.unwrap();
    assert!(refused.unwrap_err().contains("replaced"));
    fs::remove_file(folder).unwrap();
    fs::rename(&moved, folder).unwrap();

    // Another folder with the same `.git` file. Of a folder that Atrium made
    // the store knows which one it was; of any other, a caller that looked
    // before does.
    let mut registered = Registered::load(inner, &bench.linked.worktree_id)
        .await
        .unwrap();
    let before = registered.find().unwrap();
    let (dev, ino) = before.id;
    registered.record.leaf = Some(LeafId { dev, ino });
    assert!(registered.find().unwrap().is(&before));
    // It has the inode of one that was made long before: it was made again.
    let recorded = registered.record.created_ms;
    registered.record.created_ms = recorded - 60 * 60 * 1000;
    let refused = registered.find().unwrap_err();
    assert_eq!(refused.0, ErrorCode::Precondition);
    assert!(refused.1.contains("replaced"), "{refused:?}");
    // Older than its record, as after a change of the clock: no proof.
    registered.record.created_ms = recorded + 60 * 60 * 1000;
    assert!(registered.find().unwrap().is(&before));
    registered.record.created_ms = recorded;
    fs::rename(folder, &moved).unwrap();
    fs::create_dir(folder).unwrap();
    fs::copy(moved.join(".git"), folder.join(".git")).unwrap();
    assert!(registered.find().unwrap_err().1.contains("replaced"));
    registered.record.leaf = None;
    assert!(!registered.find().unwrap().is(&before));

    // A link above a main checkout, whose git directory is somewhere else.
    let mut registered = Registered::load(inner, &bench.main.worktree_id)
        .await
        .unwrap();
    let parent = main.parent().unwrap();
    let (apart, real) = (
        parent.with_file_name("apart"),
        parent.with_file_name("real"),
    );
    fs::rename(main.join(".git"), &apart).unwrap();
    let text = format!("gitdir: {}\n", apart.display());
    fs::write(main.join(".git"), text).unwrap();
    registered.root.common_dir = apart;
    registered.find().unwrap();
    fs::rename(parent, &real).unwrap();
    std::os::unix::fs::symlink(&real, parent).unwrap();
    assert!(registered.find().unwrap_err().1.contains("replaced"));
    stop(bench.daemon).await;
}

/// A new folder can get the inode of the one before. Without birth times, as
/// on some file systems, the inode has to do, and nothing is refused.
#[test]
fn a_folder_born_later_is_another_one() {
    let at = |seconds| SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(seconds);
    let folder = |born, ino, git_dir: &str| Folder {
        id: (1, ino),
        born,
        git_dir: git_dir.into(),
    };
    let before = folder(Some(at(5)), 2, "/git");
    assert!(before.is(&before));
    assert!(!folder(Some(at(6)), 2, "/git").is(&before));
    assert!(!folder(Some(at(5)), 3, "/git").is(&before));
    assert!(!folder(Some(at(5)), 2, "/other").is(&before));
    // macOS moves a birth back with the modification time.
    assert!(folder(Some(at(4)), 2, "/git").is(&before));
    let unknown = folder(None, 2, "/git");
    assert!(unknown.is(&unknown) && unknown.is(&before) && before.is(&unknown));
    assert!(!folder(None, 3, "/git").is(&unknown));
}
