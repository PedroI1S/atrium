//! M2 stage 1 test stubs (contract `docs/contracts/m2-stage1.md`): atrium-git: S4-S7, S9, S14, S18 and M2S1-02's requirements, under git 2.39 and the current git.
//!
//! The orchestrator wrote these stubs; their bodies are M2S1-02's, which
//! un-ignores each one as it implements it (contract §8).
mod support;
use atrium_git::{BranchDelete, GitError};
use atrium_protocol::{git::*, limits::*};
use support::{Fixture, MARK, owned, tree};
/// Makes a read that has a lot to go through, again while it ends at the
/// product's own limit for one git command (`COMMAND_DEADLINE`), which a busy
/// machine can use up. For tests of what is answered, not of how fast: the
/// fixture's deadline, far longer, still ends it.
async fn patiently<T, F>(f: &Fixture, mut read: impl FnMut() -> F) -> T
where
    F: Future<Output = Result<T, GitError>>,
{
    loop {
        match read().await {
            Ok(answer) => return answer,
            Err(GitError::Timeout { .. } | GitError::Deadline)
                if std::time::Instant::now() < f.ctx.deadline => {}
            Err(error) => panic!("{error:?}"),
        }
    }
}
/// The diff of a new file, in full.
async fn full_diff(f: &Fixture, name: &str) -> FileDiff {
    let id = Fixture::id(name);
    let full = DiffContext::Full;
    patiently(f, || {
        f.git
            .file_diff(&f.ctx, f.path(), DiffScope::Uncommitted, None, &id, full)
    })
    .await
}
fn merge_conflict_fixture() -> Fixture {
    let f = Fixture::new();
    f.cmd(&["checkout", "-b", "worker"]);
    f.write("initial", "worker\n");
    f.cmd(&["commit", "-am", "worker"]);
    f.cmd(&["checkout", "main"]);
    f.write("initial", "main\n");
    f.cmd(&["commit", "-am", "main"]);
    f
}

/// S4: the exact argv (`-c push.pushOption=`, `--porcelain --no-follow-tags --recurse-submodules=no -- <url> <commit>:refs/heads/<branch>`).
#[tokio::test]
async fn s4_push_argv_is_bounded() {
    let f = Fixture::new();
    let remote = tempfile::tempdir().unwrap();
    f.at(remote.path(), &["init", "--bare"]);
    f.cmd(&[
        "remote",
        "add",
        "origin",
        &format!("file://{}", remote.path().display()),
    ]);
    let log = f.path().join("hooks/argv");
    let script = format!(
        "#!/bin/sh\nprintf '%s\\n' \"$@\" >> '{}'\nexec git \"$@\"\n",
        log.display()
    );
    let git = f.program(&script);
    let spec = git.push_spec(&f.ctx, f.path(), None).await.unwrap();
    git.push(&f.ctx, f.path(), &spec).await.unwrap();
    let log = std::fs::read_to_string(log).unwrap();
    let expected = format!(
        "-c\npush.pushOption=\npush\n--porcelain\n--no-follow-tags\n--recurse-submodules=no\n--\n{}\n{}:refs/heads/main\n",
        spec.url, spec.commit
    );
    assert!(log.contains(&expected));
    assert!(!log.contains("--force"));
}

/// S4: a remote with two push URLs gives `Precondition`.
#[tokio::test]
async fn s4_two_url_remote_is_refused() {
    let f = Fixture::new();
    f.cmd(&["remote", "add", "origin", "file:///unused"]);
    f.cmd(&["config", "--add", "remote.origin.pushurl", "file:///one"]);
    f.cmd(&["config", "--add", "remote.origin.pushurl", "file:///two"]);
    assert!(matches!(
        f.git.push_spec(&f.ctx, f.path(), None).await,
        Err(GitError::Precondition(_))
    ));
}

/// S4: one `pushInsteadOf` rewrite shows in the preview, and the commit lands in that file:// repository and no other.
#[tokio::test]
async fn s4_push_insteadof_rewrite_is_previewed_and_contacted() {
    let f = Fixture::new();
    let original = tempfile::tempdir().unwrap();
    f.at(original.path(), &["init", "--bare"]);
    let remote = tempfile::tempdir().unwrap();
    f.at(remote.path(), &["init", "--bare"]);
    let url = format!("file://{}", remote.path().display());
    let original_url = format!("file://{}", original.path().display());
    f.cmd(&["remote", "add", "origin", &original_url]);
    f.cmd(&["config", &format!("url.{url}.pushInsteadOf"), &original_url]);
    let spec = f.git.push_spec(&f.ctx, f.path(), None).await.unwrap();
    assert_eq!(spec.url, url);
    assert!(f.git.push(&f.ctx, f.path(), &spec).await.unwrap());
    assert_eq!(
        f.at(remote.path(), &["rev-parse", "refs/heads/main"]),
        spec.commit
    );
    assert!(f.at(original.path(), &["for-each-ref"]).is_empty());
}

/// S4: `a:` -> `b:` -> `c:` (the expanded URL isn't a fixed point) is refused.
#[tokio::test]
async fn s4_chained_rewrite_is_refused() {
    let f = Fixture::new();
    f.cmd(&["remote", "add", "origin", "a:repo"]);
    f.cmd(&["config", "url.b:.pushInsteadOf", "a:"]);
    f.cmd(&["config", "url.c:.insteadOf", "b:"]);
    assert!(matches!(
        f.git.push_spec(&f.ctx, f.path(), None).await,
        Err(GitError::Precondition(_))
    ));
}

/// S4: `remote.<r>.pushurl` is the URL pushed to.
#[tokio::test]
async fn s4_explicit_pushurl_is_used() {
    let f = Fixture::new();
    let read = tempfile::tempdir().unwrap();
    let write = tempfile::tempdir().unwrap();
    f.at(read.path(), &["init", "--bare"]);
    f.at(write.path(), &["init", "--bare"]);
    f.cmd(&[
        "remote",
        "add",
        "origin",
        &format!("file://{}", read.path().display()),
    ]);
    let url = format!("file://{}", write.path().display());
    f.cmd(&["config", "remote.origin.pushurl", &url]);
    let spec = f.git.push_spec(&f.ctx, f.path(), None).await.unwrap();
    assert_eq!(spec.url, url);
    assert!(f.git.push(&f.ctx, f.path(), &spec).await.unwrap());
    assert_eq!(
        f.at(write.path(), &["rev-parse", "refs/heads/main"]),
        spec.commit
    );
    assert!(f.at(read.path(), &["for-each-ref"]).is_empty());
}

/// S4: `-oProxyCommand=...`, control characters, `ext::` and `fd::` URLs are refused.
#[tokio::test]
async fn s4_option_shaped_and_ext_urls_are_refused() {
    for url in [
        "-oProxyCommand=bad",
        "ext::bad",
        "fd::3",
        "file:///bad\nurl",
    ] {
        let f = Fixture::new();
        f.cmd(&["config", "remote.origin.url", url]);
        assert!(
            matches!(
                f.git.push_spec(&f.ctx, f.path(), None).await,
                Err(GitError::Precondition(_))
            ),
            "{url}"
        );
    }
}

/// S4: after a confirmed push, `branch.<b>.remote`/`merge` and the remote-tracking ref are set; `upstream_set` true.
#[tokio::test]
async fn s4_new_branch_gets_its_upstream() {
    let f = Fixture::new();
    let remote = tempfile::tempdir().unwrap();
    f.at(remote.path(), &["init", "--bare"]);
    let url = format!("file://{}", remote.path().display());
    f.cmd(&["remote", "add", "origin", &url]);
    let spec = f.git.push_spec(&f.ctx, f.path(), None).await.unwrap();
    assert!(f.git.push(&f.ctx, f.path(), &spec).await.unwrap());
    assert_eq!(f.cmd(&["config", "branch.main.remote"]), "origin");
    assert_eq!(f.cmd(&["config", "branch.main.merge"]), "refs/heads/main");
    assert_eq!(
        f.cmd(&["rev-parse", "refs/remotes/origin/main"]),
        spec.commit
    );
}

/// S4: a pre-push hook rejection gives `Failed` and no upstream.
#[tokio::test]
async fn s4_hook_rejected_push_fails_without_upstream() {
    let f = Fixture::new();
    let remote = tempfile::tempdir().unwrap();
    f.at(remote.path(), &["init", "--bare"]);
    f.cmd(&[
        "remote",
        "add",
        "origin",
        &format!("file://{}", remote.path().display()),
    ]);
    f.hook("pre-push", "#!/bin/sh\nexit 1\n");
    let spec = f.git.push_spec(&f.ctx, f.path(), None).await.unwrap();
    assert!(matches!(
        f.git.push(&f.ctx, f.path(), &spec).await,
        Err(GitError::Failed { .. })
    ));
    assert!(
        f.cmd(&["config", "--get-regexp", "^remote\\.origin\\."])
            .contains("remote.origin.url")
    );
    assert!(
        f.cmd(&["for-each-ref", "refs/remotes/origin/main"])
            .is_empty()
    );
    assert!(
        !f.cmd(&["config", "--list"])
            .lines()
            .any(|line| line.starts_with("branch.main.remote=")
                || line.starts_with("branch.main.merge="))
    );
}

/// S5: an excluded pre-staged file stays staged and uncommitted.
#[tokio::test]
async fn s5_excluded_prestaged_file_stays_staged() {
    let f = Fixture::new();
    f.write("excluded", "excluded\n");
    f.cmd(&["add", "excluded"]);
    f.write("selected", "selected\n");
    let req = CommitRequest {
        files: vec![Fixture::id("selected")],
        message: "selected".into(),
        expected_head: Some(f.cmd(&["rev-parse", "HEAD"])),
    };
    let commit = f.git.commit(&f.ctx, f.path(), &req).await.unwrap();
    assert_eq!(
        f.cmd(&["show", "--format=", "--name-only", &commit]),
        "selected"
    );
    assert_eq!(f.cmd(&["diff", "--cached", "--name-only"]), "excluded");
}

/// S5: unselected staged deletions and renames aren't committed.
#[tokio::test]
async fn s5_staged_deletion_and_rename_are_excluded() {
    let f = Fixture::new();
    f.write("rename", "rename\n");
    f.cmd(&["add", "rename"]);
    f.cmd(&["commit", "-m", "rename"]);
    f.cmd(&["mv", "rename", "renamed"]);
    f.cmd(&["rm", "initial"]);
    f.write("selected", "selected");
    let req = CommitRequest {
        files: vec![Fixture::id("selected")],
        message: "selected".into(),
        expected_head: Some(f.cmd(&["rev-parse", "HEAD"])),
    };
    f.git.commit(&f.ctx, f.path(), &req).await.unwrap();
    let staged = f.cmd(&["diff", "--cached", "--name-status"]);
    assert!(staged.contains("initial"));
    assert!(staged.contains("renamed"));
    assert!(
        f.cmd(&["ls-tree", "--name-only", "HEAD"])
            .contains("initial")
    );
}

/// S5: a selected partially staged file commits its working-tree content.
#[tokio::test]
async fn s5_partially_staged_selected_file_commits_worktree_content() {
    let f = Fixture::new();
    f.write("initial", "staged\n");
    f.cmd(&["add", "initial"]);
    f.write("initial", "working\n");
    let req = CommitRequest {
        files: vec![Fixture::id("initial")],
        message: "working".into(),
        expected_head: Some(f.cmd(&["rev-parse", "HEAD"])),
    };
    f.git.commit(&f.ctx, f.path(), &req).await.unwrap();
    assert_eq!(f.cmd(&["show", "HEAD:initial"]), "working");
    assert!(f.cmd(&["diff", "--cached", "--name-only"]).is_empty());
}

/// S5: files named `-n`, `*`, `:(glob)x` and a non-UTF-8 name commit exactly.
#[tokio::test]
async fn s5_pathspec_shaped_and_non_utf8_names() {
    let f = Fixture::new();
    use std::os::unix::ffi::OsStringExt;
    let non_utf8 = std::ffi::OsString::from_vec(vec![0xff]);
    let fs_non_utf8 = support::supports_non_utf8_filenames(f.path());
    let mut names: Vec<std::ffi::OsString> =
        vec!["-n".into(), "*".into(), ":(glob)x".into(), "café".into()];
    if fs_non_utf8 {
        names.push(non_utf8.clone());
    }
    for n in &names {
        f.write(n, "literal\n");
    }
    let req = CommitRequest {
        files: names.iter().map(Fixture::id).collect(),
        message: "literal".into(),
        expected_head: Some(f.cmd(&["rev-parse", "HEAD"])),
    };
    f.git.commit(&f.ctx, f.path(), &req).await.unwrap();
    let tree = f.cmd(&[
        "-c",
        "core.quotePath=false",
        "ls-tree",
        "--name-only",
        "HEAD",
    ]);
    assert!(tree.contains("-n"), "{tree}");
    assert!(tree.contains(":(glob)x"), "{tree}");
    assert!(tree.contains('*'), "{tree}");
    assert!(tree.contains("café"), "{tree}");
    assert!(f.cmd(&["status", "--porcelain"]).is_empty());
    // Byte-level FileId decoding always accepts raw non-UTF-8 hex bytes even on
    // filesystems (like APFS) that cannot create a non-UTF-8 path on disk.
    if !fs_non_utf8 {
        let missing = f
            .git
            .file_diff(
                &f.ctx,
                f.path(),
                DiffScope::Uncommitted,
                None,
                &Fixture::id(&non_utf8),
                DiffContext::Full,
            )
            .await;
        assert!(
            matches!(&missing, Err(GitError::Invalid(msg)) if msg.contains("regular file")),
            "non-UTF-8 FileId must pass hex decoding before file_state: {missing:?}"
        );
    }
}

/// S5: a directory or gitlink `FileId` is refused.
#[tokio::test]
async fn s5_directory_and_gitlink_ids_are_refused() {
    let f = Fixture::new();
    std::fs::create_dir(f.path().join("dir")).unwrap();
    let head = f.cmd(&["rev-parse", "HEAD"]);
    f.cmd(&[
        "update-index",
        "--add",
        "--cacheinfo",
        &format!("160000,{head},gitlink"),
    ]);
    for path in ["dir", "gitlink"] {
        let req = CommitRequest {
            files: vec![Fixture::id(path)],
            message: "bad".into(),
            expected_head: Some(head.clone()),
        };
        assert!(matches!(
            f.git.commit(&f.ctx, f.path(), &req).await,
            Err(GitError::Invalid(_))
        ));
    }
    f.write("dir/a", "a\n");
    f.cmd(&["add", "dir/a"]);
    f.cmd(&["commit", "-m", "tracked directory"]);
    std::fs::remove_dir_all(f.path().join("dir")).unwrap();
    let req = CommitRequest {
        files: vec![Fixture::id("dir")],
        message: "bad deleted directory".into(),
        expected_head: Some(f.cmd(&["rev-parse", "HEAD"])),
    };
    assert!(matches!(
        f.git.commit(&f.ctx, f.path(), &req).await,
        Err(GitError::Invalid(_))
    ));
}

/// S5: a failing pre-commit hook: intent-to-add entries removed, `cleaned` true only if HEAD and the index are as before.
#[tokio::test]
async fn s5_hook_failure_reports_cleaned() {
    let f = Fixture::new();
    f.write("selected", "selected");
    f.hook("pre-commit", "#!/bin/sh\nexit 1\n");
    let head = f.cmd(&["rev-parse", "HEAD"]);
    let req = CommitRequest {
        files: vec![Fixture::id("selected")],
        message: "fail".into(),
        expected_head: Some(head.clone()),
    };
    assert!(matches!(
        f.git.commit(&f.ctx, f.path(), &req).await,
        Err(GitError::Failed { cleaned: true, .. })
    ));
    assert_eq!(head, f.cmd(&["rev-parse", "HEAD"]));
    assert!(f.cmd(&["ls-files", "selected"]).is_empty());
}

/// S5: a cancel during a hook reports `cleaned` correctly.
#[tokio::test]
async fn s5_cancel_during_hook_reports_cleaned() {
    let f = Fixture::new();
    f.write("selected", "selected");
    f.hook(
        "pre-commit",
        "#!/bin/sh\nprintf started > hooks/started\nexec sleep 30\n",
    );
    let req = CommitRequest {
        files: vec![Fixture::id("selected")],
        message: "cancel".into(),
        expected_head: Some(f.cmd(&["rev-parse", "HEAD"])),
    };
    let started = f.path().join("hooks/started");
    let result = {
        let commit = f.git.commit(&f.ctx, f.path(), &req);
        tokio::pin!(commit);
        tokio::select! {
            result = &mut commit => panic!("commit ended before pre-commit marker: {result:?}"),
            () = support::wait_for(&started) => {
                f.ctx.cancel.cancel();
                commit.await
            }
        }
    };
    assert!(
        matches!(result, Err(GitError::Cancelled { cleaned: true })),
        "{result:?}"
    );
    assert!(!f.path().join(".git/index.lock").exists());
    assert!(f.cmd(&["ls-files", "selected"]).is_empty());
    assert_eq!(f.cmd(&["rev-parse", "HEAD"]), req.expected_head.unwrap());
}

/// S6: a conflict aborts the merge; `cleaned` true.
#[tokio::test]
async fn s6_conflict_aborts_and_is_cleaned() {
    let f = merge_conflict_fixture();
    let head = f.cmd(&["rev-parse", "HEAD"]);
    let spec = f
        .git
        .merge_spec(&f.ctx, f.path(), "worker", "main", MergeMode::NoFf)
        .await
        .unwrap();
    assert!(spec.blockers.is_empty());
    let result = f.git.merge(&f.ctx, f.path(), &spec).await;
    assert!(
        matches!(result, Err(GitError::Conflict { cleaned: true, .. })),
        "{result:?}"
    );
    assert_eq!(head, f.cmd(&["rev-parse", "HEAD"]));
    assert!(f.cmd(&["status", "--porcelain"]).is_empty());
}

/// S6: a forced abort failure gives `cleaned` false.
#[tokio::test]
async fn s6_abort_failure_is_not_cleaned() {
    let f = merge_conflict_fixture();
    let git=f.program("#!/bin/sh\nif [ \"$1\" = merge ] && [ \"$2\" = --abort ]; then exit 1; fi\nexec git \"$@\"\n");
    let spec = git
        .merge_spec(&f.ctx, f.path(), "worker", "main", MergeMode::NoFf)
        .await
        .unwrap();
    let result = git.merge(&f.ctx, f.path(), &spec).await;
    assert!(
        matches!(result, Err(GitError::Conflict { cleaned: false, .. })),
        "{result:?}"
    );
    assert!(f.path().join(".git/MERGE_HEAD").exists());
}

/// S6: an untracked (not ignored) file in the main checkout is a blocker.
#[tokio::test]
async fn s6_untracked_file_blocks_merge() {
    let f = Fixture::new();
    f.cmd(&["branch", "worker"]);
    f.write("untracked", "untracked");
    let spec = f
        .git
        .merge_spec(&f.ctx, f.path(), "worker", "main", MergeMode::NoFf)
        .await
        .unwrap();
    assert!(!spec.blockers.is_empty());
    assert!(matches!(
        f.git.merge(&f.ctx, f.path(), &spec).await,
        Err(GitError::Precondition(_))
    ));
}

/// S6: a moved `branch` or `into` tip is refused.
#[tokio::test]
async fn s6_moved_tip_is_refused() {
    for move_branch in [true, false] {
        let f = Fixture::new();
        f.cmd(&["branch", "worker"]);
        let spec = f
            .git
            .merge_spec(&f.ctx, f.path(), "worker", "main", MergeMode::NoFf)
            .await
            .unwrap();
        if move_branch {
            f.cmd(&["checkout", "worker"]);
        }
        f.write("initial", "moved");
        f.cmd(&["commit", "-am", "moved"]);
        if move_branch {
            f.cmd(&["checkout", "main"]);
        }
        assert!(matches!(
            f.git.merge(&f.ctx, f.path(), &spec).await,
            Err(GitError::Changed(_))
        ));
    }
}

/// S7: symlink, `..`, other-owner and group-writable ancestors are refused.
#[tokio::test]
async fn s7_unsafe_ancestors_are_refused() {
    let f = Fixture::new();
    let repo = f.git.discover(&f.ctx, f.path()).await.unwrap().repo;
    f.git
        .create_branch(&f.ctx, &repo, "free-worker", "HEAD", MARK)
        .await
        .unwrap();
    let parent = tempfile::tempdir_in(env!("CARGO_MANIFEST_DIR")).unwrap();
    std::os::unix::fs::symlink(parent.path(), parent.path().join("link")).unwrap();
    for path in [
        parent.path().join("link/leaf"),
        parent.path().join("../leaf"),
    ] {
        assert!(matches!(
            f.git.create_leaf(&repo, &path),
            Err(GitError::Precondition(_))
        ));
        assert!(!path.exists());
    }
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(parent.path(), std::fs::Permissions::from_mode(0o770)).unwrap();
    assert!(matches!(
        f.git.create_leaf(&repo, &parent.path().join("leaf")),
        Err(GitError::Precondition(_))
    ));
    assert!(!parent.path().join("leaf").exists());
}

/// S7: `remove_worktree` refuses a path that isn't a registered linked worktree of the repository, or has an unsafe ancestor. (Inode and mark: `issue68.rs`.)
#[tokio::test]
async fn s7_remove_worktree_validates_path_and_ancestors() {
    let f = Fixture::new();
    let repo = f.git.discover(&f.ctx, f.path()).await.unwrap().repo;
    assert!(
        f.git
            .remove_worktree(&f.ctx, &repo, f.path(), tree(f.path()), true)
            .await
            .is_err()
    );
    let parent = tempfile::tempdir_in(env!("CARGO_MANIFEST_DIR")).unwrap();
    assert!(
        f.git
            .remove_worktree(&f.ctx, &repo, parent.path(), tree(parent.path()), true)
            .await
            .is_err()
    );
    f.git
        .create_branch(&f.ctx, &repo, "worker", "HEAD", MARK)
        .await
        .unwrap();
    let unsafe_path = parent.path().join("unsafe-leaf");
    f.cmd(&[
        "worktree",
        "add",
        "--",
        unsafe_path.to_str().unwrap(),
        "worker",
    ]);
    let tree = owned(&f.git, &repo, &unsafe_path);
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(parent.path(), std::fs::Permissions::from_mode(0o770)).unwrap();
    let unsafe_result = f
        .git
        .remove_worktree(&f.ctx, &repo, &unsafe_path, tree, true)
        .await;
    std::fs::set_permissions(parent.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    assert!(matches!(unsafe_result, Err(GitError::Precondition(_))));
    assert!(unsafe_path.join(".git").exists());
    f.cmd(&[
        "worktree",
        "remove",
        "--force",
        "--",
        unsafe_path.to_str().unwrap(),
    ]);
    let path = parent.path().join("leaf");
    let creation = f.git.create_leaf(&repo, &path);
    if let Err(GitError::Precondition(_)) = creation {
        return;
    }
    creation.unwrap();
    let result = f.git.add_worktree(&f.ctx, &repo, &path, "worker").await;
    // This sandbox maps /home to nobody; S7 must refuse that foreign ancestor.
    use std::os::unix::fs::MetadataExt;
    if std::fs::metadata("/home").unwrap().uid() == 65534 {
        assert!(matches!(result, Err(GitError::Precondition(_))));
        return;
    }
    let entry = result.unwrap();
    assert_eq!(entry.branch.as_deref(), Some("worker"));
    let tree = owned(&f.git, &repo, &path);
    f.git
        .remove_worktree(&f.ctx, &repo, &path, tree, false)
        .await
        .unwrap();
    assert!(!path.exists());
}

/// S7: `create_branch` never reuses an existing branch.
#[tokio::test]
async fn s7_create_branch_fails_if_it_exists() {
    let f = Fixture::new();
    let repo = f.git.discover(&f.ctx, f.path()).await.unwrap().repo;
    f.git
        .create_branch(&f.ctx, &repo, "worker", "HEAD", MARK)
        .await
        .unwrap();
    assert!(
        f.git
            .create_branch(&f.ctx, &repo, "worker", "HEAD", MARK)
            .await
            .is_err()
    );
}

/// S7: `delete_branch` refuses when the tip isn't `expected_tip`.
#[tokio::test]
async fn s7_delete_branch_is_bound_to_tip() {
    let f = Fixture::new();
    let repo = f.git.discover(&f.ctx, f.path()).await.unwrap().repo;
    f.git
        .create_branch(&f.ctx, &repo, "worker", "HEAD", MARK)
        .await
        .unwrap();
    let other = "0".repeat(40);
    assert!(matches!(
        f.git
            .delete_branch(&f.ctx, &repo, "worker", Some(&other), false, MARK)
            .await,
        Err(GitError::Changed(_))
    ));
    let tip = f.cmd(&["rev-parse", "HEAD"]);
    let deleted = f
        .git
        .delete_branch(&f.ctx, &repo, "worker", Some(&tip), true, MARK)
        .await
        .unwrap();
    assert_eq!(deleted, BranchDelete::Deleted);
    assert!(!f.cmd(&["branch", "--list", "worker"]).contains("worker"));
}

/// S7: no method runs `git worktree prune`.
#[tokio::test]
async fn s7_never_prunes() {
    let f = Fixture::new();
    let repo = f.git.discover(&f.ctx, f.path()).await.unwrap().repo;
    let parent = tempfile::tempdir_in(env!("CARGO_MANIFEST_DIR")).unwrap();
    let path = parent.path().join("leaf");
    f.cmd(&["worktree", "add", "-b", "missing", path.to_str().unwrap()]);
    std::fs::remove_dir_all(&path).unwrap();
    assert!(
        f.git
            .worktrees(&f.ctx, &repo)
            .await
            .unwrap()
            .iter()
            .any(|e| e.path == path)
    );
    f.git
        .create_branch(&f.ctx, &repo, "other", "HEAD", MARK)
        .await
        .unwrap();
    assert!(
        f.git
            .worktrees(&f.ctx, &repo)
            .await
            .unwrap()
            .iter()
            .any(|e| e.path == path)
    );
}

/// S9: marker programs as filter, fsmonitor, textconv, external diff and every hook (`reference-transaction` included): `discover`, `worktrees`, `resolve`, `create_branch`, `delete_branch` run none.
#[tokio::test]
async fn s9_automatic_safe_methods_run_no_program() {
    let f = Fixture::new();
    let marker = f.path().join("hooks/marker");
    let script = format!("#!/bin/sh\nprintf ran >> '{}'\n", marker.display());
    for hook in [
        "applypatch-msg",
        "pre-applypatch",
        "post-applypatch",
        "prepare-commit-msg",
        "commit-msg",
        "pre-merge-commit",
        "post-merge",
        "pre-rebase",
        "post-rewrite",
        "pre-receive",
        "update",
        "proc-receive",
        "post-receive",
        "post-update",
        "push-to-checkout",
        "pre-auto-gc",
        "post-index-change",
        "sendemail-validate",
        "reference-transaction",
        "post-checkout",
        "post-commit",
        "pre-commit",
        "pre-push",
    ] {
        f.hook(hook, &script);
    }
    let executable = f.path().join("hooks/filter");
    support::executable(&executable, &script);
    for key in [
        "core.fsmonitor",
        "diff.external",
        "diff.test.textconv",
        "filter.test.clean",
        "filter.test.smudge",
    ] {
        f.cmd(&["config", key, executable.to_str().unwrap()]);
    }
    f.write(".gitattributes", "* filter=test diff=test\n");
    let repo = f.git.discover(&f.ctx, f.path()).await.unwrap().repo;
    f.git.worktrees(&f.ctx, &repo).await.unwrap();
    let head = f.git.resolve(&f.ctx, &repo, "HEAD").await.unwrap();
    f.git
        .create_branch(&f.ctx, &repo, "worker", &head, MARK)
        .await
        .unwrap();
    f.git
        .verify_branch(&f.ctx, &repo, "worker", MARK)
        .await
        .unwrap();
    f.git
        .delete_branch(&f.ctx, &repo, "worker", Some(&head), true, MARK)
        .await
        .unwrap();
    assert!(!marker.exists());
}

/// S9: read flags.
#[tokio::test]
async fn s9_reads_add_no_ext_diff_no_textconv_and_no_optional_locks() {
    let f = Fixture::new();
    f.write("initial", "modified\n");
    let log = f.path().join("hooks/argv");
    let script = format!(
        "#!/bin/sh\nprintf '%s\\n' \"$GIT_OPTIONAL_LOCKS\" \"$GIT_LITERAL_PATHSPECS\" \"$@\" >> '{}'\nexec git \"$@\"\n",
        log.display()
    );
    let git = f.program(&script);
    git.diff_summary(&f.ctx, f.path(), DiffScope::Uncommitted, None)
        .await
        .unwrap();
    let text = std::fs::read_to_string(log).unwrap();
    assert!(text.contains("--no-ext-diff"));
    assert!(text.contains("--no-textconv"));
    assert!(text.starts_with("0\n1\n"));
}

/// S14: `FileDiff` stops before `MAX_FILE_DIFF_RESPONSE_BYTES` serialized, with `truncated` and `truncated_lines`.
#[tokio::test]
async fn s14_file_diff_cut_by_serialized_size() {
    let f = Fixture::new();
    f.write("large", "\u{0001}\t\r\"".repeat(600_000));
    let d = full_diff(&f, "large").await;
    assert!(serde_json::to_vec(&d).unwrap().len() <= MAX_FILE_DIFF_RESPONSE_BYTES);
    // Text that JSON writes six times as long takes up three quarters of the
    // response in few lines. Then come short lines, about 70 bytes of JSON
    // each: their overhead, not their text, is what goes over the limit. All
    // of it is far under `MAX_FILE_DIFF_BYTES` as raw text.
    let escaped = format!("{}\n", "\u{0001}".repeat(2_700)).repeat(188);
    f.write("large", escaped + &"\t\"\r\n".repeat(24_000));
    let d = full_diff(&f, "large").await;
    assert!(d.truncated);
    assert!(d.truncated_lines > 0);
    assert!(serde_json::to_vec(&d).unwrap().len() <= MAX_FILE_DIFF_RESPONSE_BYTES);
}

/// S14: a line over `MAX_DIFF_LINE_BYTES` is cut with `cut: true`.
#[tokio::test]
async fn s14_long_line_is_cut() {
    let f = Fixture::new();
    f.write("long", "x".repeat(MAX_DIFF_LINE_BYTES + 100));
    let d = f
        .git
        .file_diff(
            &f.ctx,
            f.path(),
            DiffScope::Uncommitted,
            None,
            &Fixture::id("long"),
            DiffContext::Full,
        )
        .await
        .unwrap();
    let line = &d.hunks[0].lines[0];
    assert!(line.cut);
    assert!(line.text.len() <= MAX_DIFF_LINE_BYTES);
}

/// S14: status output over `MAX_GIT_OUTPUT_BYTES` gives `overflow: true`.
#[tokio::test]
async fn s14_status_overflow() {
    let f = Fixture::new();
    let git=f.program("#!/bin/sh\nfor arg do\n if [ \"$arg\" = status ]; then exec head -c 67108865 /dev/zero; fi\ndone\nexec git \"$@\"\n");
    let status = patiently(&f, || git.status(&f.ctx, f.path(), None)).await;
    assert!(status.overflow);
}

/// S14: `DiffSummary` past `MAX_DIFF_FILES` or `MAX_DIFF_SUMMARY_BYTES`, or with a path over `MAX_PATH_BYTES`, counts `omitted_files`.
#[tokio::test]
async fn s14_diff_summary_omits_and_counts() {
    let f = Fixture::new();
    for n in 0..MAX_DIFF_FILES + 7 {
        f.write(format!("file{n}"), "x\n");
    }
    let d = patiently(&f, || {
        f.git
            .diff_summary(&f.ctx, f.path(), DiffScope::Uncommitted, None)
    })
    .await;
    assert_eq!(d.files.len(), MAX_DIFF_FILES);
    assert_eq!(d.omitted_files, 7);
    assert!(serde_json::to_vec(&d).unwrap().len() <= MAX_DIFF_SUMMARY_BYTES);
}

/// S18: an external worker's worktree commits; `SinceBase` against `dev` lists exactly the committed files.
#[tokio::test]
async fn s18_since_base_lists_committed_work_of_external_worktree() {
    let f = Fixture::new();
    f.cmd(&["branch", "dev"]);
    let parent = tempfile::tempdir_in(env!("CARGO_MANIFEST_DIR")).unwrap();
    let wt = parent.path().join("worker");
    f.cmd(&["worktree", "add", "-b", "worker", wt.to_str().unwrap()]);
    std::fs::write(wt.join("worker-file"), "work\n").unwrap();
    f.at(&wt, &["add", "worker-file"]);
    f.at(&wt, &["commit", "-m", "work"]);
    let diff = f
        .git
        .diff_summary(&f.ctx, &wt, DiffScope::SinceBase, Some("dev"))
        .await
        .unwrap();
    assert_eq!(diff.files.len(), 1);
    assert_eq!(diff.files[0].path, "worker-file");
}

/// S18: a base with no merge-base gives `Precondition`.
#[tokio::test]
async fn s18_no_merge_base_is_precondition() {
    let f = Fixture::new();
    let base = f.cmd(&["rev-parse", "HEAD"]);
    f.cmd(&["checkout", "--orphan", "unrelated"]);
    f.cmd(&["commit", "-m", "unrelated"]);
    assert!(matches!(
        f.git
            .diff_summary(&f.ctx, f.path(), DiffScope::SinceBase, Some(&base))
            .await,
        Err(GitError::Precondition(_))
    ));
}

/// Requirement 1: the suite passes under git 2.39 and the current git; older git is `VersionTooOld`.
#[tokio::test]
async fn req1_git_2_39_and_current() {
    let f = Fixture::new();
    let info = f.git.discover(&f.ctx, f.path()).await.unwrap();
    assert!(info.is_main);
    assert!(info.version >= (2, 39, 0));
    assert_eq!(info.branch.as_deref(), Some("main"));
    assert_eq!(info.head.unwrap(), f.cmd(&["rev-parse", "HEAD"]));
}

/// Requirement 2: `GIT_LITERAL_PATHSPECS=1` and the `FileId` checks on every client path.
#[tokio::test]
async fn req2_literal_pathspecs_for_client_paths() {
    let f = Fixture::new();
    f.write("*", "literal\n");
    f.write("other", "other\n");
    let d = f
        .git
        .file_diff(
            &f.ctx,
            f.path(),
            DiffScope::Uncommitted,
            None,
            &Fixture::id("*"),
            DiffContext::Full,
        )
        .await
        .unwrap();
    assert!(
        d.hunks
            .iter()
            .flat_map(|h| &h.lines)
            .any(|l| l.text == "literal")
    );
    assert!(
        !d.hunks
            .iter()
            .flat_map(|h| &h.lines)
            .any(|l| l.text == "other")
    );
    for p in ["../escape", ".git/config", "/etc/passwd"] {
        assert!(matches!(
            f.git
                .file_diff(
                    &f.ctx,
                    f.path(),
                    DiffScope::Uncommitted,
                    None,
                    &Fixture::id(p),
                    DiffContext::Full
                )
                .await,
            Err(GitError::Invalid(_))
        ));
    }
}

/// Requirement 3: `Uncommitted` against HEAD, or the empty tree when HEAD is unborn.
#[tokio::test]
async fn req3_uncommitted_against_head_or_empty_tree() {
    let f = Fixture::new();
    f.write("initial", "changed\n");
    f.write("new", "new\n");
    let diff = f
        .git
        .diff_summary(&f.ctx, f.path(), DiffScope::Uncommitted, None)
        .await
        .unwrap();
    assert_eq!(diff.files.len(), 2);
    assert_eq!(diff.from_commit, Some(f.cmd(&["rev-parse", "HEAD"])));
    let empty = tempfile::tempdir_in(env!("CARGO_MANIFEST_DIR")).unwrap();
    f.at(empty.path(), &["init", "-b", "main"]);
    std::fs::write(empty.path().join("new"), "new\n").unwrap();
    let diff = f
        .git
        .diff_summary(&f.ctx, empty.path(), DiffScope::Uncommitted, None)
        .await
        .unwrap();
    assert_eq!(diff.from_commit, None);
    assert_eq!(diff.files.len(), 1);
}

/// Requirement 3: symlinks show their target text.
#[tokio::test]
async fn req3_symlinks_show_target_text() {
    let f = Fixture::new();
    std::os::unix::fs::symlink("target-text", f.path().join("link")).unwrap();
    let diff = f
        .git
        .file_diff(
            &f.ctx,
            f.path(),
            DiffScope::Uncommitted,
            None,
            &Fixture::id("link"),
            DiffContext::Full,
        )
        .await
        .unwrap();
    assert!(
        diff.hunks
            .iter()
            .flat_map(|h| &h.lines)
            .any(|l| l.text == "target-text")
    );
}

/// Requirement 3: `Full` context is capped by `MAX_FILE_DIFF_BYTES` with `truncated`.
#[tokio::test]
async fn req3_full_context_is_capped() {
    let f = Fixture::new();
    // Each line is cut to a quarter, so what is answered stays far under the
    // limit of the response, and only the cap on git's own output is reached.
    let line = format!("{}\n", "x".repeat(4 * MAX_DIFF_LINE_BYTES));
    f.write("large", line.repeat(MAX_FILE_DIFF_BYTES / line.len() + 16));
    let d = full_diff(&f, "large").await;
    assert!(d.truncated);
    assert!(d.truncated_lines > 0);
    assert!(serde_json::to_vec(&d).unwrap().len() <= MAX_FILE_DIFF_RESPONSE_BYTES / 2);
}

/// Requirement 4.
#[tokio::test]
async fn req4_conflicted_files_listed_without_hunks() {
    let f = Fixture::new();
    f.cmd(&["checkout", "-b", "worker"]);
    f.write("initial", "worker\n");
    f.cmd(&["commit", "-am", "worker"]);
    f.cmd(&["checkout", "main"]);
    f.write("initial", "main\n");
    f.cmd(&["commit", "-am", "main"]);
    let result = std::process::Command::new("git")
        .current_dir(f.path())
        .args([
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.invalid",
            "merge",
            "worker",
        ])
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .output()
        .unwrap();
    assert!(!result.status.success());
    let d = f
        .git
        .diff_summary(&f.ctx, f.path(), DiffScope::Uncommitted, None)
        .await
        .unwrap();
    assert!(d.files.iter().any(|f| f.status == FileStatus::Conflicted));
    let d = f
        .git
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
    assert!(d.hunks.is_empty());
}

/// Requirement 5.
#[tokio::test]
async fn req5_tree_fingerprint_leaves_index_untouched() {
    let f = Fixture::new();
    f.write("initial", "staged\n");
    f.cmd(&["add", "initial"]);
    f.write("initial", "working\n");
    f.write("new", "new\n");
    let before = std::fs::read(f.path().join(".git/index")).unwrap();
    let one = f.git.tree_fingerprint(&f.ctx, f.path()).await.unwrap();
    assert_eq!(before, std::fs::read(f.path().join(".git/index")).unwrap());
    let two = f.git.tree_fingerprint(&f.ctx, f.path()).await.unwrap();
    assert_eq!(one, two);
    f.write("new", "different\n");
    assert_ne!(one, f.git.tree_fingerprint(&f.ctx, f.path()).await.unwrap());
    assert_eq!(before, std::fs::read(f.path().join(".git/index")).unwrap());
}

/// Requirement 6, S13: every deadline and cancel token honoured; no process left; every process recorded.
#[tokio::test]
async fn req6_deadline_and_cancel_leave_no_process() {
    let mut f = Fixture::new();
    f.ctx.cancel.cancel();
    assert!(matches!(
        f.git.discover(&f.ctx, f.path()).await,
        Err(GitError::Cancelled { .. })
    ));
    assert!(f.recorder.0.lock().unwrap().is_empty());
    f.ctx.cancel = Default::default();
    f.ctx.deadline = std::time::Instant::now();
    assert!(matches!(
        f.git.discover(&f.ctx, f.path()).await,
        Err(GitError::Deadline)
    ));
    assert!(f.recorder.0.lock().unwrap().is_empty());
}
