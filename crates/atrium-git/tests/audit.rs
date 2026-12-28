mod support;
use atrium_git::GitError;
use atrium_protocol::{git::*, limits::*};
use support::Fixture;

#[tokio::test]
async fn rename_selection_requires_both_ids() {
    for selected in ["initial", "renamed"] {
        let f = Fixture::new();
        f.cmd(&["mv", "initial", "renamed"]);
        let before = std::fs::read(f.path().join(".git/index")).unwrap();
        let req = CommitRequest {
            files: vec![Fixture::id(selected)],
            message: "rename".into(),
            expected_head: Some(f.cmd(&["rev-parse", "HEAD"])),
        };
        assert!(matches!(
            f.git.commit(&f.ctx, f.path(), &req).await,
            Err(GitError::Invalid(_))
        ));
        assert_eq!(before, std::fs::read(f.path().join(".git/index")).unwrap());
        let mut both = req.clone();
        both.files = vec![Fixture::id("initial"), Fixture::id("renamed")];
        f.git.commit(&f.ctx, f.path(), &both).await.unwrap();
        assert_eq!(f.cmd(&["show", "HEAD:renamed"]), "initial");
        assert!(f.cmd(&["status", "--porcelain"]).is_empty());
    }
}

#[tokio::test]
async fn oversized_worktree_fields_are_preserved_for_daemon_omission_counts() {
    let f = Fixture::new();
    let repo = f.git.discover(&f.ctx, f.path()).await.unwrap().repo;
    let path = format!("/{}", "p".repeat(MAX_PATH_BYTES));
    let branch = "b".repeat(MAX_REF_BYTES + 1);
    let git = f.program(&format!(
        "#!/bin/sh\nprintf 'worktree %s\\000branch refs/heads/%s\\000\\000' '{path}' '{branch}'\n"
    ));
    let entries = git.worktrees(&f.ctx, &repo).await.unwrap();
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].path.as_os_str().len(), MAX_PATH_BYTES + 1);
    assert_eq!(entries[0].branch.as_deref(), Some(branch.as_str()));
}

#[tokio::test]
async fn stop_grace_allows_descendant_cleanup_before_group_kill() {
    let f = Fixture::new();
    // The leader waits for the hook; the hook deliberately keeps running after
    // SIGTERM to remove its lock. No shell is launched by the test harness.
    f.hook("pre-commit", "#!/bin/sh\ntrap 'sleep 0.15; rm -f hooks/child.lock; exit 1' TERM\nprintf lock > hooks/child.lock\nprintf ready > hooks/ready\nwhile :; do sleep 0.02; done\n");
    f.write("initial", "changed");
    let req = CommitRequest {
        files: vec![Fixture::id("initial")],
        message: "cancel".into(),
        expected_head: Some(f.cmd(&["rev-parse", "HEAD"])),
    };
    let ready = f.path().join("hooks/ready");
    let commit = f.git.commit(&f.ctx, f.path(), &req);
    tokio::pin!(commit);
    let result = tokio::select! {
        result = &mut commit => panic!("commit ended before pre-commit marker: {result:?}"),
        () = support::wait_for(&ready) => {
            f.ctx.cancel.cancel();
            commit.await
        }
    };
    assert!(
        matches!(result, Err(GitError::Cancelled { cleaned: true })),
        "{result:?}"
    );
    assert!(!f.path().join("hooks/child.lock").exists());
    assert!(!f.path().join(".git/index.lock").exists());
    assert_eq!(
        f.recorder.0.lock().unwrap().last().map(String::as_str),
        Some("clear")
    );
}

#[tokio::test]
async fn killed_push_has_unknown_outcome_without_upstream() {
    let f = Fixture::new();
    f.cmd(&["remote", "add", "origin", "file:///unused"]);
    let git = f.program("#!/bin/sh\nfor arg do\n if [ \"$arg\" = push ]; then kill -KILL $$; fi\ndone\nexec git \"$@\"\n");
    let spec = git.push_spec(&f.ctx, f.path(), None).await.unwrap();
    assert!(matches!(
        git.push(&f.ctx, f.path(), &spec).await,
        Err(GitError::Unknown(_))
    ));
    assert!(
        f.cmd(&["for-each-ref", "refs/remotes/origin/main"])
            .is_empty()
    );
}

#[tokio::test]
async fn fingerprint_keeps_split_index_and_unborn_index_untouched() {
    let f = Fixture::new();
    f.cmd(&["update-index", "--split-index"]);
    let before = std::fs::read(f.path().join(".git/index")).unwrap();
    f.write("initial", "modified");
    let fingerprint = f.git.tree_fingerprint(&f.ctx, f.path()).await.unwrap();
    assert!(!fingerprint.is_empty());
    assert_eq!(before, std::fs::read(f.path().join(".git/index")).unwrap());
    let empty = tempfile::tempdir().unwrap();
    f.at(empty.path(), &["init", "-b", "main"]);
    std::fs::write(empty.path().join("first"), "first").unwrap();
    assert!(
        !f.git
            .tree_fingerprint(&f.ctx, empty.path())
            .await
            .unwrap()
            .is_empty()
    );
    assert!(!empty.path().join(".git/index").exists());
}

#[tokio::test]
async fn snapshot_preserves_racy_index_detection() {
    let f = Fixture::new();
    f.cmd(&["config", "core.trustctime", "false"]);
    let path = f.path().join("initial");
    let modified = std::fs::metadata(&path).unwrap().modified().unwrap();
    // Same size and cached mtime, but changed contents: git must regard the
    // entry as racy because the real index's timestamp is the same.
    f.write("initial", "changed\n");
    std::fs::File::options()
        .write(true)
        .open(&path)
        .unwrap()
        .set_modified(modified)
        .unwrap();
    let index = f.path().join(".git/index");
    std::fs::File::options()
        .write(true)
        .open(&index)
        .unwrap()
        .set_modified(modified)
        .unwrap();
    let before = std::fs::read(&index).unwrap();
    tokio::time::sleep(std::time::Duration::from_millis(1100)).await;
    let d = f
        .git
        .diff_summary(&f.ctx, f.path(), DiffScope::Uncommitted, None)
        .await
        .unwrap();
    assert_eq!(d.files.len(), 1);
    assert_eq!(d.files[0].path, "initial");
    assert_eq!(before, std::fs::read(index).unwrap());
}

#[tokio::test]
async fn non_fast_forward_and_operation_block_merge() {
    let f = Fixture::new();
    f.cmd(&["checkout", "-b", "worker"]);
    f.write("worker", "worker");
    f.cmd(&["add", "worker"]);
    f.cmd(&["commit", "-m", "worker"]);
    f.cmd(&["checkout", "main"]);
    f.write("initial", "main");
    f.cmd(&["commit", "-am", "main"]);
    let spec = f
        .git
        .merge_spec(&f.ctx, f.path(), "worker", "main", MergeMode::FfOnly)
        .await
        .unwrap();
    assert!(spec.blockers.iter().any(|s| s.contains("fast-forward")));
    assert!(matches!(
        f.git.merge(&f.ctx, f.path(), &spec).await,
        Err(GitError::Precondition(_))
    ));
    f.write(".git/CHERRY_PICK_HEAD", f.cmd(&["rev-parse", "worker"]));
    let spec = f
        .git
        .merge_spec(&f.ctx, f.path(), "worker", "main", MergeMode::NoFf)
        .await
        .unwrap();
    assert!(spec.blockers.iter().any(|s| s.contains("operation")));
    assert!(matches!(
        f.git.merge(&f.ctx, f.path(), &spec).await,
        Err(GitError::Precondition(_))
    ));
}

#[tokio::test]
async fn branch_delete_refuses_checked_out_or_unmerged_tip() {
    let f = Fixture::new();
    let repo = f.git.discover(&f.ctx, f.path()).await.unwrap().repo;
    let head = f.cmd(&["rev-parse", "HEAD"]);
    f.mark("main");
    let res = f
        .git
        .delete_branch(&f.ctx, &repo, "main", Some(&head), false, support::MARK)
        .await;
    assert!(
        matches!(&res, Err(GitError::Precondition(why)) if why.contains("checked out")),
        "expected Precondition deleting checked-out main, got {res:?}"
    );
    f.cmd(&["checkout", "-b", "worker"]);
    f.write("initial", "worker");
    f.cmd(&["commit", "-am", "worker"]);
    let worker = f.cmd(&["rev-parse", "HEAD"]);
    f.cmd(&["checkout", "main"]);
    f.mark("worker");
    let res = f
        .git
        .delete_branch(&f.ctx, &repo, "worker", Some(&worker), true, support::MARK)
        .await;
    assert!(
        matches!(res, Ok(atrium_git::BranchDelete::NotMerged)),
        "expected NotMerged deleting unmerged worker, got {res:?}"
    );
    assert_eq!(worker, f.cmd(&["rev-parse", "worker"]));
}

#[tokio::test]
async fn reads_disable_external_diff_textconv_and_fsmonitor_markers() {
    let f = Fixture::new();
    let marker = f.path().join("hooks/marker");
    f.hook(
        "marker",
        &format!("#!/bin/sh\nprintf ran > '{}'\n", marker.display()),
    );
    let executable = f.path().join(".git/hooks/marker");
    for key in ["diff.external", "diff.test.textconv", "core.fsmonitor"] {
        f.cmd(&["config", key, executable.to_str().unwrap()]);
    }
    f.write(".gitattributes", "* diff=test\n");
    f.write("initial", "changed");
    f.git.status(&f.ctx, f.path(), None).await.unwrap();
    f.git
        .file_diff(
            &f.ctx,
            f.path(),
            DiffScope::Uncommitted,
            None,
            &Fixture::id("initial"),
            DiffContext::Full,
        )
        .await
        .unwrap();
    assert!(!marker.exists());
}

#[tokio::test]
async fn conflict_paths_are_complete_for_daemon_omission_accounting() {
    let f = Fixture::new();
    // Conflicts are runtime results. The daemon caps the wire paths and must
    // receive every path to compute its `omitted` count.
    for n in 0..MAX_CONFLICT_PATHS + 1 {
        f.write(format!("conflict-{n}"), "base\n");
    }
    f.cmd(&["add", "."]);
    f.cmd(&["commit", "-m", "base"]);
    f.cmd(&["checkout", "-b", "worker"]);
    for n in 0..MAX_CONFLICT_PATHS + 1 {
        f.write(format!("conflict-{n}"), "worker\n");
    }
    f.cmd(&["commit", "-am", "worker"]);
    f.cmd(&["checkout", "main"]);
    for n in 0..MAX_CONFLICT_PATHS + 1 {
        f.write(format!("conflict-{n}"), "main\n");
    }
    f.cmd(&["commit", "-am", "main"]);
    let spec = f
        .git
        .merge_spec(&f.ctx, f.path(), "worker", "main", MergeMode::NoFf)
        .await
        .unwrap();
    let Err(GitError::Conflict { paths, cleaned }) = f.git.merge(&f.ctx, f.path(), &spec).await
    else {
        panic!("expected conflict");
    };
    assert!(cleaned);
    assert_eq!(paths.len(), MAX_CONFLICT_PATHS + 1);
    assert!(paths.contains(&"conflict-100".into()));
}
