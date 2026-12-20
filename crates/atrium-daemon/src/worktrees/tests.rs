//! What can't be arranged through the socket.
use super::*;
use crate::blocks::Recorder;
use crate::checks::tests::{Bench, git, isolated, native, stop, until};
use crate::workspaces::tests::{registered, start, with_git};
use atrium_host::supervise::ProcessRecorder;

const HOUR: Duration = Duration::from_secs(3600);

/// `/tmp` is no place for a worktree: anybody can write to it. This is the
/// folder of the test's own program, below `target`.
fn private_folder() -> tempfile::TempDir {
    let program = std::env::current_exe().unwrap();
    tempfile::tempdir_in(program.parent().unwrap()).unwrap()
}

/// A creation of `path`, as it is stored before anything is made.
fn creation(root: &RootId, path: PathBuf, commit: &str, created_ms: u64) -> WorktreeRecord {
    WorktreeRecord {
        worktree_id: WorktreeId("wt_2222222222222222".into()),
        root_id: root.clone(),
        path,
        kind: WorktreeKind::Owned,
        branch: Some("atrium/new".into()),
        base: None,
        leaf: None,
        state: WorktreeState::Creating,
        op: Some(WorktreeOp::Create {
            branch: "atrium/new".into(),
            branch_created: false,
            base_commit: commit.into(),
        }),
        verdict_seq: 0,
        created_ms,
        updated_ms: 0,
    }
}

/// S7, S14: after `DeadlineExceeded` nothing is made or deleted, though the
/// store was only slow. What a crash would find meanwhile does nothing either.
#[tokio::test]
async fn deadline_wins_during_initial_store() {
    use atrium_protocol::wire::LocationRequest;
    if !isolated("worktrees::tests::deadline_wins_during_initial_store").await {
        return;
    }
    const MINE: &str = "wt_2222222222222222";
    let late = async |what: &str| {
        let bench = Bench::new("[checks]\nx = 'true'").await;
        let inner = bench.inner();
        let root = Path::new(&bench.main.path);
        git(root, &["branch", "atrium/new"]);
        // A creation that failed before it made a folder: its removal is the
        // branch's.
        let gone = root.with_file_name("gone");
        let mut mine = creation(&bench.main.root_id, gone, "c", now_ms());
        mine.state = failed("it failed");
        mine.op = None;
        let edit = inner.ws.edit(inner).await.unwrap();
        save(&edit, &bench.main.workspace_id, &mine, |_| {})
            .await
            .unwrap();
        drop(edit);
        let before = inner.ws.store.worktrees().await.unwrap();
        assert_eq!(before.len(), 3);

        let (workspace_id, root_id) = (bench.main.workspace_id.clone(), bench.main.root_id.clone());
        let (name, base) = ("other".to_owned(), None);
        let held = bench.gates.after("put_worktree");
        let long = async {
            match what {
                "removal" => {
                    let removal = DaemonCommand::RemoveWorktree {
                        worktree_id: WorktreeId(MINE.into()),
                        discard_changes: true,
                        branch: BranchDeletion::Force,
                    };
                    command(inner, removal).await
                }
                "creation" => {
                    let creation = DaemonCommand::CreateWorktree {
                        workspace_id,
                        root_id,
                        name,
                        base,
                    };
                    command(inner, creation).await
                }
                _ => {
                    let location = LocationRequest::NewWorktree {
                        workspace_id,
                        root_id,
                        name,
                        base,
                    };
                    let agent = native(atrium_protocol::policy::Preset::Normal);
                    crate::sessions::start_in(inner, agent, None, location).await
                }
            }
        };
        let answer = tokio::join!(long, held.reached()).0;
        assert_eq!(answer, Err(deadline()), "{what}");
        bench.gates.clear("put_worktree");
        for t in inner.ws.store.worktrees().await.unwrap() {
            let nothing = match &t.op {
                None => true,
                Some(WorktreeOp::Create { branch_created, .. }) => {
                    t.leaf.is_none() && !branch_created
                }
                Some(WorktreeOp::Remove { .. }) => false,
            };
            assert!(nothing, "{what}: {t:?}");
        }
        drop(held);
        until(async || crate::git_ops::running(inner) == 0).await;
        let now = inner.ws.store.worktrees().await.unwrap();
        assert_eq!(now, before, "{what}");
        assert_eq!(inner.hub().ws.trees.len(), before.len());
        let branches = std::fs::read_dir(root.join(".git/refs/heads/atrium")).unwrap();
        assert_eq!(branches.count(), 1, "{what}");
        let threads = crate::commands::list_threads(inner).await.unwrap();
        assert_eq!(threads.len(), 0, "{what}");
        stop(bench.daemon).await;
    };
    tokio::join!(late("removal"), late("creation"), late("session"));
}

/// The same inode isn't the same folder: it has to be as old as its record.
#[test]
fn a_folder_is_atriums_only_if_it_was_born_with_its_record() {
    let temp = private_folder();
    let path = temp.path().join("leaf");
    let root = RootId("rt_1111111111111111".into());
    let start = now_ms();
    let ms = |time: Duration| time.as_millis() as u64;
    let record = |ago| creation(&root, path.clone(), "c", start - ms(ago));
    assert_eq!(leaf(&record(Duration::ZERO)).unwrap(), Leaf::Nothing);
    std::fs::create_dir(&path).unwrap();
    let meta = std::fs::symlink_metadata(&path).unwrap();
    let id = LeafId {
        dev: meta.dev(),
        ino: meta.ino(),
    };
    let found = |ago, id| {
        let mut t = record(ago);
        t.leaf = id;
        leaf(&t).unwrap()
    };
    let made = born(&meta).expect("a file system that says when");
    assert_eq!(found(Duration::ZERO, Some(id)), Leaf::Ours(made));
    // It waited for the root's lock.
    let waited = GIT_WORKTREE_TIMEOUT / 2;
    assert_eq!(found(waited, Some(id)), Leaf::Ours(made));
    assert_eq!(found(HOUR, Some(id)), Leaf::Replaced);
    let other = LeafId { ino: 1, ..id };
    for id in [None, Some(other)] {
        assert_eq!(found(Duration::ZERO, id), Leaf::Replaced);
    }
    // Older than its record: the clock was changed, and nothing is sure.
    let mut t = record(Duration::ZERO);
    t.leaf = Some(id);
    t.created_ms += ms(HOUR);
    assert_eq!(leaf(&t).unwrap(), Leaf::Unsure(OLDER));
    // A removal needs to be sure that it is Atrium's, a session only that it
    // isn't another one.
    assert_eq!(leaf(&t).unwrap().foreign(), Some(OLDER));
    assert!(!made_again(&t));
    t.created_ms -= ms(HOUR * 2);
    assert_eq!(leaf(&t).unwrap().foreign(), Some(REPLACED));
    assert!(made_again(&t));
    // Atrium didn't make this one, so it knows nothing about its folder.
    t.leaf = None;
    assert!(!made_again(&t));
    // A link there isn't followed.
    std::fs::remove_dir(&path).unwrap();
    std::os::unix::fs::symlink(temp.path(), &path).unwrap();
    assert_eq!(found(Duration::ZERO, None), Leaf::Replaced);
}

/// `/proc` is such a file system. A worktree there couldn't be removed, but
/// its sessions and checks would work.
#[cfg(target_os = "linux")]
#[test]
fn without_birth_times_a_folder_is_used_but_not_removed() {
    let path = Path::new("/proc/sys");
    let meta = std::fs::symlink_metadata(path).unwrap();
    assert_eq!(born(&meta), None);
    let root = RootId("rt_1111111111111111".into());
    let mut t = creation(&root, path.into(), "c", now_ms());
    let (dev, ino) = (meta.dev(), meta.ino());
    t.leaf = Some(LeafId { dev, ino });
    assert_eq!(leaf(&t).unwrap(), Leaf::Unsure(NO_BIRTH));
    assert_eq!(leaf(&t).unwrap().foreign(), Some(NO_BIRTH));
    assert!(!made_again(&t));
    t.leaf = Some(LeafId { dev, ino: ino + 1 });
    assert!(made_again(&t));
}

/// [`git_dir`] says what is in a worktree's place, because what the user can
/// do about it differs.
#[test]
fn the_refusal_of_a_folder_says_what_is_there() {
    let temp = private_folder();
    let base = temp.path().canonicalize().unwrap();
    let repository = |name: &str| {
        let path = base.join(name);
        std::fs::create_dir(&path).unwrap();
        git(&path, &["init", "-b", "dev"]);
        git(&path, &["commit", "--allow-empty", "-m", "base"]);
        path
    };
    let (main, other) = (repository("main"), repository("other"));
    let (leaf, sibling) = (base.join("leaf"), base.join("sibling"));
    for path in [&leaf, &sibling] {
        let branch = path.file_name().unwrap().to_str().unwrap();
        let path = path.to_str().unwrap();
        git(&main, &["worktree", "add", "-b", branch, path]);
    }
    let root = RootRecord {
        root_id: RootId("rt_1111111111111111".into()),
        position: 0,
        path: main.clone(),
        common_dir: main.join(".git"),
        trusted_sha256: None,
    };
    let dir = git_dir(&root, &leaf).unwrap();
    assert_eq!(dir, main.join(".git/worktrees/leaf"));
    assert_eq!(git_dir(&root, &main).unwrap(), main.join(".git"));
    let refused = |checkout: &Path, why: &str| {
        let (code, message) = git_dir(&root, checkout).unwrap_err();
        assert_eq!(code, ErrorCode::Precondition);
        assert!(message.contains(why), "{message:?} isn't {why:?}");
    };
    let own = std::fs::read(leaf.join(".git")).unwrap();
    let points_to = |git_dir: &Path| {
        let text = format!("gitdir: {}\n", git_dir.display());
        std::fs::write(leaf.join(".git"), text).unwrap();
    };
    points_to(&main.join(".git/worktrees/sibling"));
    refused(&leaf, "another worktree");
    points_to(&main.join(".git"));
    refused(&leaf, "another worktree");
    points_to(&other.join(".git"));
    refused(&leaf, "another repository");
    points_to(&base.join("nowhere"));
    refused(&leaf, "git knows");
    // It says everything that git's own folder says, and isn't in its place.
    let made_up = base.join("made-up");
    std::fs::create_dir(&made_up).unwrap();
    let note = |name: &str, path: PathBuf| {
        std::fs::write(made_up.join(name), path.to_str().unwrap()).unwrap();
    };
    note("commondir", main.join(".git"));
    note("gitdir", leaf.join(".git"));
    points_to(&made_up);
    refused(&leaf, "git knows");
    std::fs::remove_file(leaf.join(".git")).unwrap();
    refused(&leaf, "git knows");
    std::fs::write(leaf.join(".git"), own).unwrap();
    git_dir(&root, &leaf).unwrap();
    let moved = base.join("moved");
    std::fs::rename(&leaf, &moved).unwrap();
    refused(&leaf, "is gone");
    std::os::unix::fs::symlink(&moved, &leaf).unwrap();
    refused(&leaf, "was replaced");
}

/// A cleanup goes on after a stop, but not for longer than the stop waits:
/// its git is refused then, and the intent or the message says what is left.
#[tokio::test]
async fn an_overdue_cleanup_is_ended() {
    let name = "worktrees::tests::an_overdue_cleanup_is_ended";
    let Some(dir) = with_git(name).await else {
        return;
    };
    let daemon = start(&dir).await;
    let inner = daemon.inner.clone();
    let (root_id, main) = registered(&inner, &dir.join("main")).await;
    let root = root_record(inner.ws.store.as_ref(), &root_id)
        .await
        .unwrap();
    let workspace = inner.hub().ws.trees[&main].workspace_id.clone();
    let by = Instant::now() + 10 * COMMAND_DEADLINE;
    let guard = RootWrite::acquire(&inner, &root_id, None, by)
        .await
        .unwrap();
    let place = private_folder();
    let base = place.path().canonicalize().unwrap().join("wt");
    let running = CancelToken::default();
    let made = async |name: &str, commit: &str| {
        let mut t = creation(&root_id, base.join(name), commit, now_ms());
        let made = create::make(&inner, &guard, &workspace, &root, &mut t, &running);
        (made.await.map(drop), t)
    };
    // It makes the folder, and then there is no such commit.
    let nothing = "1".repeat(40);
    let failed = |made| match made {
        Err(Stop::Failed(message)) => message,
        _ => panic!("it can't be made"),
    };
    let (cleaned, t) = made("cleaned", &nothing).await;
    assert!(!failed(cleaned).contains("Not cleaned up"));
    assert!(!t.path.exists());
    let ctx = context(&root_id, None, &root.path, None, by, &running);
    let commit = guard.git().resolve(&ctx, &repo(&root), "dev").await;
    let (ready, mut t) = made("ready", &commit.unwrap()).await;
    assert!(ready.is_ok());
    (t.op, t.state) = (None, WorktreeState::Ready);
    let edit = inner.ws.edit(&inner).await.unwrap();
    save(&edit, &workspace, &t, |_| {}).await.unwrap();
    drop(edit);

    // What `stop_within` does when its time is over. It ends a process that
    // runs already, and no other one is recorded.
    let late = late_context(&inner, &root_id, &t.worktree_id, &t.path, None);
    assert!(!late.cancel.is_cancelled());
    inner.ws.cleanup_token().cancel();
    assert!(late.cancel.is_cancelled());
    let remove = DaemonCommand::RemoveWorktree {
        worktree_id: t.worktree_id.clone(),
        discard_changes: true,
        branch: BranchDeletion::Force,
    };
    drop(guard);
    command(&inner, remove).await.unwrap();
    let mut state = WorktreeState::Removing;
    until(async || {
        let trees = inner.ws.store.worktrees().await.unwrap();
        let tree = trees.into_iter().find(|w| w.worktree_id == t.worktree_id);
        state = tree.expect("its record stays").state;
        state != WorktreeState::Removing
    })
    .await;
    assert!(matches!(state, WorktreeState::Failed { .. }), "{state:?}");

    drop(inner);
    daemon.stop(true);
    tokio::time::timeout(COMMAND_DEADLINE, daemon.stopped())
        .await
        .unwrap();
}

/// A creation that is cancelled before it made anything makes nothing. One
/// that isn't makes a worktree that is Atrium's, and a worktree that git was
/// given long after the folder was made isn't.
#[tokio::test]
async fn a_cancelled_creation_makes_nothing_and_a_late_registration_isnt_ours() {
    let name = "worktrees::tests::\
                a_cancelled_creation_makes_nothing_and_a_late_registration_isnt_ours";
    let Some(dir) = with_git(name).await else {
        return;
    };
    let daemon = start(&dir).await;
    let inner = daemon.inner.clone();
    let (root_id, main) = registered(&inner, &dir.join("main")).await;
    let root = root_record(inner.ws.store.as_ref(), &root_id)
        .await
        .unwrap();
    let workspace = inner.hub().ws.trees[&main].workspace_id.clone();
    let until = Instant::now() + COMMAND_DEADLINE;
    let guard = RootWrite::acquire(&inner, &root_id, None, until)
        .await
        .unwrap();
    let git = guard.git();
    let ctx = |cancel: &CancelToken| context(&root_id, None, &root.path, None, until, cancel);
    let running = CancelToken::default();
    let commit = git.resolve(&ctx(&running), &repo(&root), "dev").await;
    let place = private_folder();
    let path = place.path().canonicalize().unwrap().join("wt/new");
    let mut t = creation(&root_id, path.clone(), &commit.unwrap(), now_ms());

    let cancelled = CancelToken::default();
    cancelled.cancel();
    let made = create::steps(&inner, git, &ctx(&cancelled), &workspace, &root, &mut t).await;
    assert_eq!(made.unwrap_err(), blocks::stopping());
    assert!(!path.parent().unwrap().exists());
    let stored = inner.ws.store.worktrees().await.unwrap();
    assert_eq!(stored.len(), 1, "only the main checkout");

    create::steps(&inner, git, &ctx(&running), &workspace, &root, &mut t)
        .await
        .unwrap();
    let Leaf::Ours(made) = leaf(&t).unwrap() else {
        panic!()
    };
    assert_eq!(registered_here(&root, &t, made), Ok(()));
    let late = registered_here(&root, &t, made - HOUR);
    assert_eq!(late, Err(REPLACED.into()));

    // A read between two of its processes when the removal came: it gets no
    // other, and the user learns why.
    inner.hub().ws.trees.get_mut(&t.worktree_id).unwrap().state = WorktreeState::Removing;
    let read = context(&root_id, Some(&t.worktree_id), &path, None, until, &running);
    let refused = Recorder::new(&inner, None).intent(&read.owner).await;
    assert!(refused.unwrap_err().contains("removed"));
    let error = git_read(&inner)
        .commit_info(&read, &path)
        .await
        .unwrap_err();
    let (code, _) = read_failure(&inner, &t.worktree_id, error);
    assert_eq!(code, ErrorCode::Busy);

    drop((guard, inner));
    daemon.stop(true);
    tokio::time::timeout(COMMAND_DEADLINE, daemon.stopped())
        .await
        .unwrap();
}
