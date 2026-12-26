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
mod drain {
    use super::support::Fixture;
    use atrium_git::GitError;
    use atrium_protocol::limits::COMMAND_DEADLINE;
    use std::{
        future::Future,
        path::{Path, PathBuf},
        time::{Duration, Instant},
    };

    /// How long the product waits for a command's output to close once the
    /// command has ended (`OUTPUT_CLOSE_TIMEOUT` in `src/runner.rs`). In these
    /// tests the output never closes. So an answer sooner than this after the
    /// command's end shows that the deadline or the cancel ended the wait; a
    /// later one shows nothing, on a slow machine.
    const OUTPUT_CLOSE: Duration = Duration::from_secs(5);
    /// How long a test tries again on a busy machine.
    const TRYING: Duration = Duration::from_secs(120);

    /// The start of a script that leaves a process in a session of its own,
    /// which holds the script's output open for as long as there is a `Try`.
    fn hold_output(f: &Fixture) -> String {
        format!(
            "#!/bin/sh\nsetsid sh -c ': > \"{0}/held\"; while [ -e \"{0}/hold\" ]; do sleep 0.05; done' &\nwhile [ ! -e \"{0}/held\" ]; do sleep 0.01; done\n",
            f.path().join("hooks").display()
        )
    }

    /// One try. When it drops, the process that holds the output ends by
    /// itself, and nothing of the try is left.
    struct Try {
        hooks: PathBuf,
    }

    impl Try {
        fn new(f: &Fixture) -> Self {
            let hooks = f.path().join("hooks");
            std::fs::write(hooks.join("hold"), "").unwrap();
            Self { hooks }
        }

        /// Whether a process has the file `hold` of this fixture in its
        /// command line: only the one that holds the output does.
        fn is_held(&self) -> bool {
            let hold = self.hooks.join("hold").display().to_string();
            std::fs::read_dir("/proc")
                .into_iter()
                .flatten()
                .flatten()
                .any(|entry| {
                    std::fs::read(entry.path().join("cmdline"))
                        .is_ok_and(|line| String::from_utf8_lossy(&line).contains(&hold))
                })
        }
    }

    impl Drop for Try {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(self.hooks.join("hold"));
            let end = Instant::now() + Duration::from_secs(10);
            while self.is_held() && Instant::now() < end {
                std::thread::sleep(Duration::from_millis(10));
            }
            for name in ["held", "ending"] {
                let _ = std::fs::remove_file(self.hooks.join(name));
            }
        }
    }

    /// Where a script writes the pid of the command the product started, as
    /// the last thing before that command ends.
    fn ending(f: &Fixture) -> PathBuf {
        f.path().join("hooks/ending")
    }

    /// Waits until the command is gone (the product has reaped it, and only
    /// waits for the output). Returns the last moment, from `before` on, at
    /// which it is known to have been there still.
    async fn gone(ending: &Path, mut before: Instant) -> Instant {
        loop {
            let now = Instant::now();
            if let Ok(pid) = std::fs::read_to_string(ending)
                && let Ok(pid) = pid.trim().parse::<u32>()
                && !Path::new("/proc").join(pid.to_string()).exists()
            {
                return before;
            }
            before = now;
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }

    /// The answer of `op`, and how long before it the command ended, or a
    /// little more: `None` if it was not seen to end before `deadline`, so that
    /// the product may not have waited for the output at all. `then` runs once
    /// it is gone.
    async fn answer<T>(
        op: impl Future<Output = T>,
        ending: &Path,
        deadline: Instant,
        then: impl FnOnce(),
    ) -> (T, Option<Duration>) {
        let before = Instant::now();
        let op = async {
            tokio::time::timeout(TRYING, op)
                .await
                .expect("a command whose output stays open never answered")
        };
        tokio::pin!(op);
        let ended = tokio::select! {
            biased;
            answer = &mut op => return (answer, None),
            at = gone(ending, before) => at,
        };
        let in_time = Instant::now() < deadline;
        then();
        let answer = op.await;
        (answer, in_time.then(|| ended.elapsed()))
    }

    /// A git that leaves its output open.
    fn git_with_open_output(f: &Fixture) -> atrium_git::Git {
        f.program(&format!(
            "{}git \"$@\"\ncode=$?\necho $$ > \"{}\"\nexit $code\n",
            hold_output(f),
            ending(f).display()
        ))
    }

    #[tokio::test]
    async fn post_leader_output_drain_honors_deadline_and_cancel_while_preserving_writes() {
        // 1. Read (`resolve`) with a short deadline must not wait for a detached
        //    pipe holder or the 5-second OUTPUT_CLOSE_TIMEOUT.
        {
            let f = Fixture::new();
            let repo = f.git.discover(&f.ctx, f.path()).await.unwrap().repo;
            let g = git_with_open_output(&f);
            let trying = Instant::now();
            let mut patience = Duration::from_millis(250);
            loop {
                let _try = Try::new(&f);
                let mut ctx = f.ctx.clone();
                ctx.deadline = Instant::now() + patience;
                let op = g.resolve(&ctx, &repo, "HEAD");
                let (result, open) = answer(op, &ending(&f), ctx.deadline, || ()).await;
                assert!(
                    matches!(result, Err(GitError::Timeout { .. } | GitError::Deadline)),
                    "expected timeout/deadline, got {result:?}"
                );
                if open.is_some_and(|open| open < OUTPUT_CLOSE) {
                    break;
                }
                assert!(
                    trying.elapsed() < TRYING,
                    "with a deadline of {patience:?} resolve answered {open:?} after git's end \
                     (None: git had not ended by the deadline)"
                );
                // Never as long as OUTPUT_CLOSE, or the two look the same.
                patience = (patience * 2).min(Duration::from_secs(4));
            }
        }

        // 2. Read (`resolve`) cancelled while draining an open pipe stops promptly.
        {
            let f = Fixture::new();
            let repo = f.git.discover(&f.ctx, f.path()).await.unwrap().repo;
            let g = git_with_open_output(&f);
            let trying = Instant::now();
            loop {
                let _try = Try::new(&f);
                let started = Instant::now();
                let mut ctx = f.ctx.clone();
                ctx.cancel = Default::default();
                ctx.deadline = started + TRYING;
                let cancel = ctx.cancel.clone();
                let op = g.resolve(&ctx, &repo, "HEAD");
                // The product ends a command after COMMAND_DEADLINE in any case.
                let deadline = started + COMMAND_DEADLINE;
                let (result, open) = answer(op, &ending(&f), deadline, || cancel.cancel()).await;
                if open.is_some_and(|open| open < OUTPUT_CLOSE) && Instant::now() < deadline {
                    assert!(
                        matches!(result, Err(GitError::Cancelled { .. })),
                        "expected Cancelled, got {result:?}"
                    );
                    break;
                }
                assert!(
                    trying.elapsed() < TRYING,
                    "a cancelled resolve answered {open:?} after git's end (None: git had not \
                     ended by the deadline): {result:?}"
                );
            }
        }

        // 3. Authoritative write (`commit`) whose leader already exited 0 still
        //    succeeds promptly when deadline passes during post-leader pipe drain.
        let trying = Instant::now();
        let mut patience = Duration::from_millis(500);
        loop {
            let f = Fixture::new();
            let _try = Try::new(&f);
            f.write("initial", "committed\n");
            // The hook's parent is the `git commit` that the product started.
            f.hook(
                "post-commit",
                &format!(
                    "{}echo $PPID > \"{}\"\n",
                    hold_output(&f),
                    ending(&f).display()
                ),
            );
            let req = f.request(&["initial"], "landed-with-open-pipe");
            let mut ctx = f.ctx.clone();
            let started = Instant::now();
            ctx.deadline = started + patience;
            let op = f.git.commit(&ctx, f.path(), &req);
            let (result, open) = answer(op, &ending(&f), ctx.deadline, || ()).await;
            let took = started.elapsed();
            if open.is_some_and(|open| open < OUTPUT_CLOSE) {
                assert_eq!(
                    result.unwrap(),
                    f.cmd(&["rev-parse", "HEAD"]),
                    "authoritative exit-0 commit must be preserved"
                );
                break;
            }
            assert!(
                trying.elapsed() < TRYING,
                "with a deadline of {patience:?} commit answered {open:?} after git's end \
                 (None: git had not ended by the deadline): {result:?}"
            );
            // A deadline soon after the commit's end, as long as this one took.
            patience = match open {
                Some(open) => took.saturating_sub(open) + Duration::from_secs(1),
                None => patience * 2,
            };
        }
    }
}
