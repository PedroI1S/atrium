//! What can't be arranged through the socket.
use super::*;
use crate::blocks::Recorder;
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
    assert_eq!(found(HOUR, Some(id)), Leaf::Foreign(REPLACED));
    let other = LeafId { ino: 1, ..id };
    for id in [None, Some(other)] {
        assert_eq!(found(Duration::ZERO, id), Leaf::Foreign(REPLACED));
    }
    // Older than its record: the clock was changed, and nothing is sure.
    let mut t = record(Duration::ZERO);
    t.leaf = Some(id);
    t.created_ms += ms(HOUR);
    assert_eq!(leaf(&t).unwrap(), Leaf::Foreign(REPLACED));
    // A link there isn't followed.
    std::fs::remove_dir(&path).unwrap();
    std::os::unix::fs::symlink(temp.path(), &path).unwrap();
    assert_eq!(found(Duration::ZERO, None), Leaf::Foreign(REPLACED));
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
