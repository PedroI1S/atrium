//! Round 4 review findings (1–3) and cross-platform / Git 2.39 regressions.
mod support;
use atrium_git::GitError;
use atrium_protocol::git::{DiffScope, FileStatus};
use support::{Fixture, changed_lines, executable};

// ---- Finding 1: foreign replacement commit must not be claimed as ours ----

#[tokio::test]
async fn foreign_replacement_commit_is_unknown() {
    // 1. Exact reproduction: our commit runs, then another process resets to
    //    its parent and commits only `other` with message `foreign`.
    for (label, replacement) in [
        (
            "hard-reset-other",
            "git reset --hard -q HEAD^; git add other; git commit -qm foreign",
        ),
        (
            "soft-reset-other",
            "git reset --soft -q HEAD^; git add other; git commit -qm foreign",
        ),
        (
            "soft-reset-same-tree",
            "git reset --soft -q HEAD^; git commit -qm foreign",
        ),
        (
            "update-ref-other",
            "parent=$(git rev-parse HEAD^); git update-ref HEAD \"$parent\"; git reset -q; git add other; git commit -qm foreign",
        ),
    ] {
        let f = Fixture::new();
        f.write("initial", "mine\n");
        f.write("other", "foreign\n");
        let g = f.program(&format!(
            "#!/bin/sh\nif [ \"$1\" = commit ]; then git \"$@\"; rc=$?; {replacement}; exit $rc; fi\nexec git \"$@\"\n"
        ));
        let req = f.request(&["initial"], "selected");
        let result = g.commit(&f.ctx, f.path(), &req).await;
        assert!(
            matches!(result, Err(GitError::Unknown(_))),
            "{label}: expected Unknown, got {result:?}"
        );
    }
}

#[tokio::test]
async fn indistinguishable_amending_hook_returns_unknown_with_or_without_reflog() {
    // Under amended S5, when git's named commit has disappeared from HEAD's
    // first-parent history without proof of attribution, even a genuine
    // post-commit hook amendment returns Unknown and leaves the replacement
    // and index intact.
    {
        let f = Fixture::new();
        f.write("initial", "mine\n");
        f.hook(
            "post-commit",
            "#!/bin/sh\n[ -n \"$N\" ] && exit 0\nprintf 'gen\\n' > generated\nN=1 git add generated\nN=1 git commit -q --amend --no-edit\n",
        );
        let req = f.request(&["initial"], "selected");
        let result = f.git.commit(&f.ctx, f.path(), &req).await;
        let Err(GitError::Unknown(message)) = result else {
            panic!("expected Unknown for hook amendment with extra file, got {result:?}");
        };
        assert!(message.contains("may have landed"), "{message}");
        assert_eq!(f.cmd(&["show", "HEAD:generated"]), "gen");
        assert_eq!(f.cmd(&["show", "HEAD:initial"]), "mine");
    }

    {
        let f = Fixture::new();
        f.cmd(&["config", "core.logAllRefUpdates", "false"]);
        let _ = std::fs::remove_dir_all(f.path().join(".git/logs"));
        f.write("initial", "mine\n");
        f.hook(
            "post-commit",
            "#!/bin/sh\n[ -n \"$N\" ] && exit 0\nN=1 git commit -q --amend -m amended\n",
        );
        let req = f.request(&["initial"], "selected");
        let result = f.git.commit(&f.ctx, f.path(), &req).await;
        let Err(GitError::Unknown(message)) = result else {
            panic!("expected Unknown for no-reflog hook amendment, got {result:?}");
        };
        assert!(message.contains("may have landed"), "{message}");
        assert_eq!(f.cmd(&["show", "-s", "--format=%s", "HEAD"]), "amended");
        assert_eq!(f.cmd(&["show", "HEAD:initial"]), "mine");
    }

    {
        let f = Fixture::new();
        f.cmd(&["config", "core.logAllRefUpdates", "false"]);
        let _ = std::fs::remove_dir_all(f.path().join(".git/logs"));
        f.write("initial", "mine\n");
        f.write("other", "foreign\n");
        let g = f.program(
            "#!/bin/sh\nif [ \"$1\" = commit ]; then git \"$@\"; rc=$?; git reset --hard -q HEAD^; git add other; git commit -qm foreign; exit $rc; fi\nexec git \"$@\"\n",
        );
        let req = f.request(&["initial"], "selected");
        let result = g.commit(&f.ctx, f.path(), &req).await;
        assert!(
            matches!(result, Err(GitError::Unknown(_))),
            "no-reflog foreign replacement: {result:?}"
        );
        assert_eq!(f.cmd(&["show", "-s", "--format=%s", "HEAD"]), "foreign");
        assert_eq!(f.cmd(&["show", "HEAD:other"]), "foreign");
    }
}

// ---- Finding 2: mixed successes and failures in the same required filter group ----

#[tokio::test]
async fn same_filter_group_preserves_readable_files_past_sixteen_failures() {
    let f = Fixture::new();
    executable(
        &f.path().join("hooks/mixed-filter"),
        "#!/bin/sh\ncase \"$1\" in bad*) exit 1 ;; *) cat ;; esac\n",
    );
    f.write(".gitattributes", "*.dat filter=mixed\n");
    f.cmd(&["config", "filter.mixed.clean", "./hooks/mixed-filter %f"]);
    f.cmd(&["config", "filter.mixed.required", "true"]);
    for n in 0..32 {
        f.write(format!("bad{n:02}.dat"), "fail\n");
    }
    f.write("zz-good.dat", "good line\n");

    let summary = f.summary().await;
    let good = summary
        .files
        .iter()
        .find(|file| file.path == "zz-good.dat")
        .expect("zz-good.dat listed");
    assert_eq!(good.status, FileStatus::Untracked);
    assert_eq!(good.additions, 1, "readable file must not be +0 -0");
    assert_eq!(good.deletions, 0);

    let diff = f.diff("zz-good.dat").await.unwrap();
    assert!(!diff.truncated);
    assert_eq!(changed_lines(&diff), (vec!["good line".to_owned()], vec![]));

    // Failing files remain listed as unavailable (+0 -0, no hunks).
    let bad = summary
        .files
        .iter()
        .find(|file| file.path == "bad00.dat")
        .expect("bad00.dat listed");
    assert_eq!((bad.additions, bad.deletions), (0, 0));
    assert!(f.diff("bad00.dat").await.unwrap().hunks.is_empty());
}

#[tokio::test]
async fn fatal_filter_exceeding_budget_returns_explicit_error_instead_of_empty_diff() {
    let f = Fixture::new();
    executable(
        &f.path().join("hooks/mixed-filter"),
        "#!/bin/sh\ncase \"$1\" in bad*) exit 1 ;; *) cat ;; esac\n",
    );
    f.write(".gitattributes", "*.dat filter=mixed\n");
    f.cmd(&["config", "filter.mixed.clean", "./hooks/mixed-filter %f"]);
    f.cmd(&["config", "filter.mixed.required", "true"]);
    for n in 0..100 {
        f.write(format!("bad{n:03}.dat"), "fail\n");
    }
    f.write("zz-good.dat", "good line\n");

    let before = f.processes();
    let result = f
        .git
        .diff_summary(&f.ctx, f.path(), DiffScope::Uncommitted, None)
        .await;
    let count = f.processes() - before;
    assert!(count < 90, "process count must stay bounded: {count}");
    assert!(
        matches!(result, Err(GitError::Precondition(_))),
        "exceeding budget with untried files must error, not report empty diff: {result:?}"
    );
}

#[tokio::test]
async fn same_encoding_group_bisects_and_preserves_valid_files() {
    let f = Fixture::new();
    f.write(".gitattributes", "*.u16 working-tree-encoding=UTF-16\n");
    // Invalid UTF-16 (odd byte count without BOM) triggers a fatal encoding error.
    for n in 0..4 {
        f.write(format!("bad{n}.u16"), b"odd");
    }
    // Valid UTF-16LE with BOM: "ok\n".
    let valid_u16: &[u8] = &[0xff, 0xfe, b'o', 0, b'k', 0, b'\n', 0];
    f.write("zz-good.u16", valid_u16);

    let summary = f.summary().await;
    let good = summary
        .files
        .iter()
        .find(|file| file.path == "zz-good.u16")
        .expect("zz-good.u16 listed");
    assert_eq!(good.additions, 1);
    let diff = f.diff("zz-good.u16").await.unwrap();
    assert_eq!(changed_lines(&diff).0, ["ok"]);
}

// ---- Finding 3: output draining honors deadline and cancel after leader exit ----

#[cfg(target_os = "linux")]
#[tokio::test]
async fn post_leader_output_drain_honors_deadline_and_cancel_while_preserving_writes() {
    use std::time::{Duration, Instant};

    // 1. Read (`resolve`) with a short deadline must not wait for a detached
    //    pipe holder or the 5-second OUTPUT_CLOSE_TIMEOUT.
    {
        let f = Fixture::new();
        let repo = f.git.discover(&f.ctx, f.path()).await.unwrap().repo;
        let hold = f.path().join("hooks/hold");
        std::fs::write(&hold, "").unwrap();
        let g = f.program(&format!(
            "#!/bin/sh\nsetsid sh -c ': > \"{}\"; while [ -e \"{}\" ]; do sleep 0.05; done' &\nwhile [ ! -e \"{}\" ]; do sleep 0.01; done\nexec git \"$@\"\n",
            f.path().join("hooks/held").display(),
            hold.display(),
            f.path().join("hooks/held").display(),
        ));
        let mut ctx = f.ctx.clone();
        ctx.deadline = Instant::now() + Duration::from_millis(200);
        let started = Instant::now();
        let result = g.resolve(&ctx, &repo, "HEAD").await;
        let elapsed = started.elapsed();
        let _ = std::fs::remove_file(&hold);
        assert!(
            matches!(result, Err(GitError::Timeout { .. } | GitError::Deadline)),
            "expected timeout/deadline, got {result:?}"
        );
        assert!(
            elapsed < Duration::from_millis(1200),
            "resolve ignored deadline while draining open pipe: {elapsed:?}"
        );
    }

    // 2. Read (`resolve`) cancelled while draining an open pipe stops promptly.
    {
        let f = Fixture::new();
        let repo = f.git.discover(&f.ctx, f.path()).await.unwrap().repo;
        let hold = f.path().join("hooks/hold");
        let held = f.path().join("hooks/held");
        std::fs::write(&hold, "").unwrap();
        let g = f.program(&format!(
            "#!/bin/sh\nsetsid sh -c ': > \"{}\"; while [ -e \"{}\" ]; do sleep 0.05; done' &\nwhile [ ! -e \"{}\" ]; do sleep 0.01; done\nexec git \"$@\"\n",
            held.display(),
            hold.display(),
            held.display(),
        ));
        let ctx = f.ctx.clone();
        let cancel = ctx.cancel.clone();
        let started = Instant::now();
        let trigger = async move {
            support::wait_for(&held).await;
            tokio::time::sleep(Duration::from_millis(80)).await;
            cancel.cancel();
        };
        let (result, ()) = tokio::join!(g.resolve(&ctx, &repo, "HEAD"), trigger);
        let elapsed = started.elapsed();
        let _ = std::fs::remove_file(&hold);
        assert!(
            matches!(result, Err(GitError::Cancelled { .. })),
            "expected Cancelled, got {result:?}"
        );
        assert!(
            elapsed < Duration::from_millis(1200),
            "resolve ignored cancel while draining open pipe: {elapsed:?}"
        );
    }

    // 3. Authoritative write (`commit`) whose leader already exited 0 still
    //    succeeds promptly when deadline passes during post-leader pipe drain.
    {
        let f = Fixture::new();
        let hold = f.path().join("hooks/hold");
        let held = f.path().join("hooks/held");
        std::fs::write(&hold, "").unwrap();
        f.write("initial", "committed\n");
        f.hook(
            "post-commit",
            &format!(
                "#!/bin/sh\nsetsid sh -c ': > \"{}\"; while [ -e \"{}\" ]; do sleep 0.05; done' &\nwhile [ ! -e \"{}\" ]; do sleep 0.01; done\n",
                held.display(),
                hold.display(),
                held.display(),
            ),
        );
        let req = f.request(&["initial"], "landed-with-open-pipe");
        let mut ctx = f.ctx.clone();
        ctx.deadline = Instant::now() + Duration::from_millis(400);
        let started = Instant::now();
        let result = f.git.commit(&ctx, f.path(), &req).await;
        let elapsed = started.elapsed();
        let _ = std::fs::remove_file(&hold);
        assert_eq!(
            result.unwrap(),
            f.cmd(&["rev-parse", "HEAD"]),
            "authoritative exit-0 commit must be preserved"
        );
        assert!(
            elapsed < Duration::from_millis(2000),
            "commit waited for 5s pipe timeout instead of deadline: {elapsed:?}"
        );
    }
}
