mod support;
use atrium_git::{Git, GitError};
use atrium_protocol::{git::*, limits::*};
use support::Fixture;

#[tokio::test]
async fn staged_deletion_and_committed_deletion_can_be_diffed() {
    let f = Fixture::new();
    let base = f.cmd(&["rev-parse", "HEAD"]);
    f.cmd(&["rm", "initial"]);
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
    assert!(!d.hunks.is_empty());
    f.cmd(&["commit", "-m", "delete"]);
    let d = f
        .git
        .file_diff(
            &f.ctx,
            f.path(),
            DiffScope::SinceBase,
            Some(&base),
            &Fixture::id("initial"),
            DiffContext::Full,
        )
        .await
        .unwrap();
    assert!(!d.hunks.is_empty());
}

#[tokio::test]
async fn tracked_ignored_addition_is_in_the_snapshot() {
    let f = Fixture::new();
    f.write(
        ".git/info/exclude",
        "ignored\n/hooks/\n/home/\n/template/\n",
    );
    f.write("ignored", "tracked\n");
    f.cmd(&["add", "-f", "ignored"]);
    let d = f
        .git
        .diff_summary(&f.ctx, f.path(), DiffScope::Uncommitted, None)
        .await
        .unwrap();
    assert!(d.files.iter().any(|f| f.path == "ignored"));
}

#[tokio::test]
async fn commit_head_precondition_and_unborn_head() {
    let f = Fixture::new();
    f.write("initial", "changed");
    let req = CommitRequest {
        files: vec![Fixture::id("initial")],
        message: "commit".into(),
        expected_head: Some(f.cmd(&["rev-parse", "HEAD"])),
    };
    f.git.commit(&f.ctx, f.path(), &req).await.unwrap();
    assert!(matches!(
        f.git.commit(&f.ctx, f.path(), &req).await,
        Err(GitError::HeadMoved)
    ));
    let empty = tempfile::tempdir().unwrap();
    f.at(empty.path(), &["init", "-b", "main"]);
    std::fs::write(empty.path().join("first"), "first").unwrap();
    let req = CommitRequest {
        files: vec![Fixture::id("first")],
        message: "first".into(),
        expected_head: None,
    };
    f.git.commit(&f.ctx, empty.path(), &req).await.unwrap();
}

#[tokio::test]
async fn tracked_deletion_is_committable() {
    let f = Fixture::new();
    f.cmd(&["rm", "initial"]);
    let req = CommitRequest {
        files: vec![Fixture::id("initial")],
        message: "delete".into(),
        expected_head: Some(f.cmd(&["rev-parse", "HEAD"])),
    };
    f.git.commit(&f.ctx, f.path(), &req).await.unwrap();
    assert!(f.cmd(&["ls-tree", "--name-only", "HEAD"]).is_empty());
}

#[tokio::test]
async fn merge_fast_forward_and_no_ff_succeed() {
    for mode in [MergeMode::FfOnly, MergeMode::NoFf] {
        let f = Fixture::new();
        f.cmd(&["checkout", "-b", "worker"]);
        f.write("initial", "worker");
        f.cmd(&["commit", "-am", "worker"]);
        let worker = f.cmd(&["rev-parse", "HEAD"]);
        f.cmd(&["checkout", "main"]);
        let spec = f
            .git
            .merge_spec(&f.ctx, f.path(), "worker", "main", mode)
            .await
            .unwrap();
        assert!(spec.blockers.is_empty());
        let head = f.git.merge(&f.ctx, f.path(), &spec).await.unwrap();
        assert_eq!(f.cmd(&["show", "HEAD:initial"]), "worker");
        if mode == MergeMode::FfOnly {
            assert_eq!(head, worker);
        } else {
            assert_ne!(head, worker);
        }
    }
}

#[tokio::test]
async fn mirror_remote_and_moved_push_are_refused() {
    let f = Fixture::new();
    f.cmd(&["remote", "add", "origin", "file:///unused"]);
    let spec = f.git.push_spec(&f.ctx, f.path(), None).await.unwrap();
    f.cmd(&["config", "remote.origin.mirror", "true"]);
    assert!(matches!(
        f.git.push_spec(&f.ctx, f.path(), None).await,
        Err(GitError::Precondition(_))
    ));
    f.cmd(&["config", "remote.origin.mirror", "false"]);
    f.write("initial", "moved");
    f.cmd(&["commit", "-am", "moved"]);
    assert!(matches!(
        f.git.push(&f.ctx, f.path(), &spec).await,
        Err(GitError::Changed(_))
    ));
}

#[tokio::test]
async fn pr_limits_and_exact_argv_with_fake_gh() {
    let f = Fixture::new();
    let req = PullRequestRequest {
        base: "main".into(),
        title: "title".into(),
        body: "body".into(),
        draft: true,
    };
    let mut big = req.clone();
    big.title = "x".repeat(MAX_PR_TITLE_BYTES + 1);
    assert!(matches!(
        f.git.create_pr(&f.ctx, f.path(), &big).await,
        Err(GitError::Invalid(_))
    ));
    big = req.clone();
    big.body = "x".repeat(MAX_PR_BODY_BYTES + 1);
    assert!(matches!(
        f.git.create_pr(&f.ctx, f.path(), &big).await,
        Err(GitError::Invalid(_))
    ));
    let executable = f.path().join("hooks/gh");
    let log = f.path().join("hooks/gh-args");
    support::executable(
        &executable,
        format!(
            "#!/bin/sh\nprintf '%s\\n' \"$@\" > '{}'\nprintf 'https://example.invalid/pull/1\\n'\n",
            log.display()
        ),
    );
    let path = std::env::join_paths(
        std::iter::once(f.path().join("hooks"))
            .chain(std::env::split_paths(&std::env::var_os("PATH").unwrap())),
    )
    .unwrap();
    let mut env = f.base_env();
    env.push(("PATH".into(), path));
    let git = Git::new(None, env, f.path().join("hooks/empty"), f.recorder.clone());
    assert_eq!(
        git.create_pr(&f.ctx, f.path(), &req).await.unwrap(),
        "https://example.invalid/pull/1"
    );
    assert_eq!(
        std::fs::read_to_string(log).unwrap(),
        "pr\ncreate\n--base\nmain\n--head\nmain\n--title\ntitle\n--body\nbody\n--draft\n"
    );
}

#[tokio::test]
async fn old_git_is_refused_and_non_repository_is_reported() {
    let f = Fixture::new();
    let git = f.program("#!/bin/sh\nprintf 'git version 2.38.5\\n'\n");
    let old = git.discover(&f.ctx, f.path()).await;
    assert!(
        matches!(old, Err(GitError::VersionTooOld((2, 38, 5)))),
        "{:?}",
        old.err()
    );
    let empty = tempfile::tempdir().unwrap();
    assert!(matches!(
        f.git.discover(&f.ctx, empty.path()).await,
        Err(GitError::NotARepository)
    ));
}

#[tokio::test]
async fn symlink_parent_and_over_limit_context_refused() {
    let f = Fixture::new();
    let outside = tempfile::tempdir().unwrap();
    std::fs::write(outside.path().join("secret"), "secret").unwrap();
    std::os::unix::fs::symlink(outside.path(), f.path().join("link")).unwrap();
    assert!(matches!(
        f.git
            .file_diff(
                &f.ctx,
                f.path(),
                DiffScope::Uncommitted,
                None,
                &Fixture::id("link/secret"),
                DiffContext::Full
            )
            .await,
        Err(GitError::Invalid(_))
    ));
    assert!(matches!(
        f.git
            .file_diff(
                &f.ctx,
                f.path(),
                DiffScope::Uncommitted,
                None,
                &Fixture::id("initial"),
                DiffContext::Lines { n: 101 }
            )
            .await,
        Err(GitError::Invalid(_))
    ));
}

#[tokio::test]
async fn rename_binary_and_missing_newline() {
    let f = Fixture::new();
    f.cmd(&["mv", "initial", "renamed"]);
    f.write("binary", [0u8, 1, 2, 0]);
    f.write("no-newline", "text");
    let d = f
        .git
        .diff_summary(&f.ctx, f.path(), DiffScope::Uncommitted, None)
        .await
        .unwrap();
    let rename = d.files.iter().find(|p| p.path == "renamed").unwrap();
    assert_eq!(rename.status, FileStatus::Renamed);
    assert_eq!(rename.old_id, Some(Fixture::id("initial")));
    assert!(d.files.iter().find(|p| p.path == "binary").unwrap().binary);
    let d = f
        .git
        .file_diff(
            &f.ctx,
            f.path(),
            DiffScope::Uncommitted,
            None,
            &Fixture::id("no-newline"),
            DiffContext::Full,
        )
        .await
        .unwrap();
    assert!(
        d.hunks
            .iter()
            .flat_map(|h| &h.lines)
            .any(|l| l.kind == LineKind::NoNewlineMarker)
    );
}

#[tokio::test]
async fn long_output_path_is_omitted_and_counted() {
    // 1. Real git diff with a >MAX_PATH_BYTES path via git tree objects
    //    (works on every platform, including macOS where OS PATH_MAX == 1024).
    {
        let f = Fixture::new();
        let initial_tree = f.cmd(&["rev-parse", "HEAD^{tree}"]);
        let initial_blob = f.cmd(&["rev-parse", "HEAD:initial"]);
        let mktree = |input: &str| {
            let mut child = std::process::Command::new("git")
                .current_dir(f.path())
                .args(["mktree"])
                .envs(f.base_env())
                .stdin(std::process::Stdio::piped())
                .stdout(std::process::Stdio::piped())
                .stderr(std::process::Stdio::piped())
                .spawn()
                .unwrap();
            use std::io::Write;
            child
                .stdin
                .take()
                .unwrap()
                .write_all(input.as_bytes())
                .unwrap();
            let out = child.wait_with_output().unwrap();
            assert!(
                out.status.success(),
                "mktree failed: {}",
                String::from_utf8_lossy(&out.stderr)
            );
            String::from_utf8(out.stdout).unwrap().trim().to_owned()
        };
        let mut tree = mktree(&format!("100644 blob {initial_blob}\tfile\n"));
        let segment = "p".repeat(180);
        for _ in 0..6 {
            tree = mktree(&format!("040000 tree {tree}\t{segment}\n"));
        }
        let root_tree = mktree(&format!(
            "100644 blob {initial_blob}\tinitial\n040000 tree {tree}\tdeep\n"
        ));
        let base_commit = f.cmd(&["commit-tree", &root_tree, "-m", "deep-tree"]);
        let child_commit = f.cmd(&[
            "commit-tree",
            &initial_tree,
            "-p",
            &base_commit,
            "-m",
            "drop-deep-tree",
        ]);
        f.cmd(&["reset", "--hard", &child_commit]);
        let d = f
            .git
            .diff_summary(&f.ctx, f.path(), DiffScope::SinceBase, Some(&base_commit))
            .await
            .unwrap();
        assert!(
            d.files.is_empty(),
            "expected >MAX_PATH_BYTES omitted: {d:?}"
        );
        assert_eq!(d.omitted_files, 1);
    }

    // 2. When the OS filesystem allows paths > MAX_PATH_BYTES (e.g. Linux),
    //    also test an untracked working-tree file exceeding MAX_PATH_BYTES.
    let f = Fixture::new();
    let mut parent = f.path().to_path_buf();
    let mut created = true;
    for _ in 0..6 {
        parent.push("p".repeat(180));
        match std::fs::create_dir(&parent) {
            Ok(()) => (),
            Err(e) if e.kind() == std::io::ErrorKind::InvalidFilename => {
                created = false;
                break;
            }
            Err(e) => panic!("unexpected create_dir error at {}: {e}", parent.display()),
        }
    }
    if created && std::fs::write(parent.join("file"), "x").is_ok() {
        let d = f
            .git
            .diff_summary(&f.ctx, f.path(), DiffScope::Uncommitted, None)
            .await
            .unwrap();
        assert!(d.files.is_empty());
        assert_eq!(d.omitted_files, 1);
    }
}

#[tokio::test]
async fn summary_serialized_budget_counts_escaped_paths() {
    let f = Fixture::new();
    let mut parent = f.path().to_path_buf();
    for _ in 0..4 {
        parent.push("\u{0001}".repeat(180));
        std::fs::create_dir(&parent).unwrap();
    }
    for n in 0..MAX_DIFF_FILES {
        std::fs::write(parent.join(format!("{}-{n}", "\u{0002}".repeat(170))), "x").unwrap();
    }
    let d = f
        .git
        .diff_summary(&f.ctx, f.path(), DiffScope::Uncommitted, None)
        .await
        .unwrap();
    assert!(d.omitted_files > 0);
    assert_eq!(d.files.len() + d.omitted_files as usize, MAX_DIFF_FILES);
    assert!(serde_json::to_vec(&d).unwrap().len() <= MAX_DIFF_SUMMARY_BYTES);
}

#[tokio::test]
async fn hook_index_mutation_is_not_reported_clean() {
    let f = Fixture::new();
    f.write("initial", "working");
    let req = CommitRequest {
        files: vec![Fixture::id("initial")],
        message: "fail".into(),
        expected_head: Some(f.cmd(&["rev-parse", "HEAD"])),
    };
    // commit --only uses a temporary index in its hook. A hook explicitly
    // touching the real index is detected by the post-failure comparison.
    f.hook("pre-commit","#!/bin/sh\nprintf hook > initial\ncp .git/index .git/alternate\nGIT_INDEX_FILE=.git/alternate git add -- initial\nmv .git/alternate .git/index\nexit 1\n");
    assert!(matches!(
        f.git.commit(&f.ctx, f.path(), &req).await,
        Err(GitError::Failed { cleaned: false, .. })
    ));
}

#[tokio::test]
async fn read_deadline_cancels_large_repository_work() {
    let mut f = Fixture::new();
    let file = std::fs::File::create(f.path().join("large")).unwrap();
    file.set_len(1_000_000_000).unwrap();
    // Under load the first deadline can pass before anything was started.
    for millis in [30, 300, 3000] {
        f.ctx.deadline = std::time::Instant::now() + std::time::Duration::from_millis(millis);
        let result = f
            .git
            .diff_summary(&f.ctx, f.path(), DiffScope::Uncommitted, None)
            .await;
        assert!(matches!(
            result,
            Err(GitError::Deadline) | Err(GitError::Timeout { .. })
        ));
        if !f.recorder.0.lock().unwrap().is_empty() {
            break;
        }
    }
    assert_eq!(
        f.recorder.0.lock().unwrap().last().map(String::as_str),
        Some("clear")
    );
}

#[tokio::test]
async fn push_cancel_after_spawn_is_unknown_and_does_not_install_upstream() {
    let f = Fixture::new();
    let remote = tempfile::tempdir().unwrap();
    f.at(remote.path(), &["init", "--bare"]);
    f.cmd(&[
        "remote",
        "add",
        "origin",
        &format!("file://{}", remote.path().display()),
    ]);
    f.hook(
        "pre-push",
        "#!/bin/sh\nprintf started > hooks/started\nexec sleep 30\n",
    );
    let spec = f.git.push_spec(&f.ctx, f.path(), None).await.unwrap();
    let started = f.path().join("hooks/started");
    let push = f.git.push(&f.ctx, f.path(), &spec);
    tokio::pin!(push);
    let result = tokio::select! {
        result = &mut push => panic!("push ended before pre-push marker: {result:?}"),
        () = support::wait_for(&started) => {
            f.ctx.cancel.cancel();
            push.await
        }
    };
    assert!(matches!(result, Err(GitError::Unknown(_))), "{result:?}");
    assert!(
        f.cmd(&["for-each-ref", "refs/remotes/origin/main"])
            .is_empty()
    );
}

#[tokio::test]
async fn commit_info_reports_local_identity_and_unborn_head() {
    let f = Fixture::new();
    let info = f.git.commit_info(&f.ctx, f.path()).await.unwrap();
    assert!(info.author.starts_with("Test <test@example.invalid>"));
    assert_eq!(info.branch.as_deref(), Some("main"));
    assert_eq!(info.operation, None);
    let empty = tempfile::tempdir().unwrap();
    f.at(empty.path(), &["init", "-b", "main"]);
    let info = f.git.commit_info(&f.ctx, empty.path()).await.unwrap();
    assert_eq!(info.head, None);
}

#[tokio::test]
async fn over_limit_refs_remotes_paths_and_pr_bases_are_invalid() {
    let f = Fixture::new();
    let repo = f.git.discover(&f.ctx, f.path()).await.unwrap().repo;
    assert!(matches!(
        f.git
            .resolve(&f.ctx, &repo, &"r".repeat(MAX_REF_BYTES + 1))
            .await,
        Err(GitError::Invalid(_))
    ));
    assert!(matches!(
        f.git
            .create_branch(
                &f.ctx,
                &repo,
                &"r".repeat(MAX_REF_BYTES + 1),
                "HEAD",
                support::MARK
            )
            .await,
        Err(GitError::Invalid(_))
    ));
    assert!(matches!(
        f.git
            .push_spec(
                &f.ctx,
                f.path(),
                Some(&"r".repeat(MAX_REMOTE_NAME_BYTES + 1))
            )
            .await,
        Err(GitError::Invalid(_))
    ));
    let path = std::path::PathBuf::from(format!("/{}", "p".repeat(MAX_PATH_BYTES)));
    assert!(matches!(
        f.git.discover(&f.ctx, &path).await,
        Err(GitError::Invalid(_))
    ));
    let req = PullRequestRequest {
        base: "r".repeat(MAX_REF_BYTES + 1),
        title: "title".into(),
        body: "body".into(),
        draft: false,
    };
    assert!(matches!(
        f.git.create_pr(&f.ctx, f.path(), &req).await,
        Err(GitError::Invalid(_))
    ));
}

#[tokio::test]
async fn hook_intent_to_add_flag_mutation_is_detected() {
    let f = Fixture::new();
    f.write("empty", "");
    f.cmd(&["add", "empty"]);
    f.write("initial", "changed");
    f.hook("pre-commit","#!/bin/sh\ncp .git/index .git/alternate\nGIT_INDEX_FILE=.git/alternate git update-index --force-remove -- empty\nGIT_INDEX_FILE=.git/alternate git add -N -- empty\nmv .git/alternate .git/index\nexit 1\n");
    let req = CommitRequest {
        files: vec![Fixture::id("initial")],
        message: "failure".into(),
        expected_head: Some(f.cmd(&["rev-parse", "HEAD"])),
    };
    assert!(matches!(
        f.git.commit(&f.ctx, f.path(), &req).await,
        Err(GitError::Failed { cleaned: false, .. })
    ));
}

#[tokio::test]
async fn trailing_newline_and_unicode_controls_in_push_urls_are_refused() {
    for url in ["file:///unused\n", "file:///unused\u{0085}"] {
        let f = Fixture::new();
        f.cmd(&["remote", "add", "origin", url]);
        assert!(matches!(
            f.git.push_spec(&f.ctx, f.path(), None).await,
            Err(GitError::Precondition(_))
        ));
    }
}

#[tokio::test]
async fn linked_discovery_and_porcelain_keep_non_utf8_paths_losslessly() {
    use std::os::unix::ffi::{OsStrExt, OsStringExt};
    let f = Fixture::new();
    let main_info = f.git.discover(&f.ctx, f.path()).await.unwrap();
    let head = f.cmd(&["rev-parse", "HEAD"]);

    // 1. Byte-level porcelain `-z` decoding preserves arbitrary non-UTF-8 path
    //    bytes on every platform, including filesystems like APFS.
    let synthetic_raw = b"/synthetic/worker \n\xff";
    let synthetic = f.program(&format!(
        "#!/bin/sh\nprintf 'worktree %s\\000HEAD %s\\000branch refs/heads/main\\000\\000worktree /synthetic/worker \\n\\377\\000HEAD %s\\000branch refs/heads/worker\\000\\000' '{}' '{}' '{}'\n",
        f.path().display(),
        head,
        head
    ));
    let list = synthetic.worktrees(&f.ctx, &main_info.repo).await.unwrap();
    assert!(
        list.iter()
            .any(|e| e.path.as_os_str().as_bytes() == synthetic_raw
                && e.branch.as_deref() == Some("worker")),
        "porcelain must keep raw non-UTF-8 path bytes losslessly: {list:?}"
    );

    // 2. Real git linked worktree with space, newline, and non-ASCII UTF-8
    //    (works on both Linux and macOS APFS).
    let parent = tempfile::tempdir().unwrap();
    let parent_dir = std::fs::canonicalize(parent.path()).unwrap();
    let wt_utf8 = parent_dir.join("worker \ncafé");
    let out = std::process::Command::new("git")
        .current_dir(f.path())
        .args([
            std::ffi::OsStr::new("worktree"),
            std::ffi::OsStr::new("add"),
            std::ffi::OsStr::new("-b"),
            std::ffi::OsStr::new("worker-utf8"),
            wt_utf8.as_os_str(),
        ])
        .envs(f.base_env())
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "worktree add utf8 failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let info = f.git.discover(&f.ctx, &wt_utf8).await.unwrap();
    assert!(!info.is_main);
    assert_eq!(info.repo.main, f.path());
    assert_eq!(info.branch.as_deref(), Some("worker-utf8"));
    let list = f.git.worktrees(&f.ctx, &info.repo).await.unwrap();
    assert!(list.iter().any(|e| e.path == wt_utf8), "{list:?}");

    // 3. On byte-transparent filesystems, also exercise real git with a raw
    //    non-UTF-8 worktree directory name.
    if support::supports_non_utf8_filenames(&parent_dir) {
        let wt = parent_dir.join(std::ffi::OsString::from_vec(b"worker \n\xff".to_vec()));
        let out = std::process::Command::new("git")
            .current_dir(f.path())
            .args([
                std::ffi::OsStr::new("worktree"),
                std::ffi::OsStr::new("add"),
                std::ffi::OsStr::new("-b"),
                std::ffi::OsStr::new("worker"),
                wt.as_os_str(),
            ])
            .envs(f.base_env())
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "worktree add non-utf8 failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        let info = f.git.discover(&f.ctx, &wt).await.unwrap();
        assert!(!info.is_main);
        assert_eq!(info.repo.main, f.path());
        assert_eq!(info.branch.as_deref(), Some("worker"));
        let list = f.git.worktrees(&f.ctx, &info.repo).await.unwrap();
        assert!(list.iter().any(|e| e.path == wt), "{list:?}");
    }
}

#[tokio::test]
async fn display_lines_obey_serialized_limits_with_control_characters() {
    let f = Fixture::new();
    f.write(
        "escaped",
        format!("{}\n", "\u{0001}".repeat(MAX_DIFF_LINE_BYTES)),
    );
    let d = f
        .git
        .file_diff(
            &f.ctx,
            f.path(),
            DiffScope::Uncommitted,
            None,
            &Fixture::id("escaped"),
            DiffContext::Full,
        )
        .await
        .unwrap();
    let line = &d.hunks[0].lines[0];
    assert!(line.cut);
    assert!(serde_json::to_vec(&line.text).unwrap().len() <= MAX_DIFF_LINE_BYTES);
}
