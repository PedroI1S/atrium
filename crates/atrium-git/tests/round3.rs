mod support;
use atrium_git::GitError;
use atrium_protocol::git::{CommitRequest, DiffContext, DiffScope, MergeMode};
use support::Fixture;

fn request(f: &Fixture, files: &[&str]) -> CommitRequest {
    CommitRequest {
        files: files.iter().map(Fixture::id).collect(),
        message: "selected".into(),
        expected_head: Some(f.cmd(&["rev-parse", "HEAD"])),
    }
}
async fn wait(path: &std::path::Path) {
    tokio::time::timeout(std::time::Duration::from_secs(40), async {
        while !path.exists() {
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("wrapper reached marker");
}

#[tokio::test]
async fn successful_commit_with_unrelated_head_is_unknown() {
    let f = Fixture::new();
    f.write("initial", "changed");
    f.hook("post-commit", "#!/bin/sh\nnew=$(git commit-tree HEAD^{tree} -m unrelated)\ngit update-ref HEAD \"$new\"\n");
    assert!(matches!(
        f.git
            .commit(&f.ctx, f.path(), &request(&f, &["initial"]))
            .await,
        Err(GitError::Unknown(_))
    ));
}

#[tokio::test]
async fn dropped_read_keeps_private_directory_until_child_cleanup() {
    let f = Fixture::new();
    f.write("new", "content");
    let g = f.program("#!/bin/sh\ncase \"$*\" in *'add --ignore-errors'*)\ntrap 'test -d \"$(dirname \"$GIT_INDEX_FILE\")\" && touch hooks/temp-alive; exit 1' TERM\nprintf '%s' \"$GIT_INDEX_FILE\" > hooks/read-started\nwhile :; do sleep 0.05; done ;; esac\nexec git \"$@\"\n");
    let started = f.path().join("hooks/read-started");
    tokio::select! { r = g.tree_fingerprint(&f.ctx, f.path()) => panic!("unexpected finish {r:?}"), () = wait(&started) => {} }
    let index = std::path::PathBuf::from(std::fs::read_to_string(started).unwrap());
    wait(&f.path().join("hooks/temp-alive")).await;
    tokio::time::timeout(std::time::Duration::from_secs(40), async {
        while index.parent().unwrap().exists() {
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("owned read removed private directory");
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn failed_hook_retains_stderr_when_detached_child_holds_pipe() {
    let f = Fixture::new();
    f.write("initial", "changed");
    f.write("hooks/hold", "");
    f.hook("pre-commit", "#!/bin/sh\nsetsid sh -c 'touch hooks/held; while [ -e hooks/hold ]; do sleep 0.05; done; touch hooks/detached-done' &\nwhile [ ! -e hooks/held ]; do sleep 0.01; done\necho 'lint: unused variable' >&2\nexit 1\n");
    let result = f
        .git
        .commit(&f.ctx, f.path(), &request(&f, &["initial"]))
        .await;
    std::fs::remove_file(f.path().join("hooks/hold")).unwrap();
    wait(&f.path().join("hooks/detached-done")).await;
    assert!(
        matches!(result, Err(GitError::Failed { stderr_tail, .. }) if stderr_tail.contains("lint: unused variable"))
    );
}

struct GatedRecorder {
    entered: tokio::sync::Notify,
    release: tokio::sync::Notify,
    cleared: tokio::sync::Notify,
}
impl atrium_host::supervise::ProcessRecorder for GatedRecorder {
    fn intent(
        &self,
        _: &atrium_host::supervise::ProcessOwner,
    ) -> atrium_host::BoxFuture<'_, Result<atrium_host::supervise::ProcessId, String>> {
        Box::pin(async {
            self.entered.notify_one();
            self.release.notified().await;
            Ok(atrium_host::supervise::ProcessId(1))
        })
    }
    fn start(
        &self,
        _: atrium_host::supervise::ProcessId,
        _: bool,
        spawn: &mut dyn FnMut(),
    ) -> bool {
        spawn();
        true
    }
    fn confirm(
        &self,
        _: atrium_host::supervise::ProcessId,
        _: &atrium_host::supervise::ProcessIdentity,
    ) -> atrium_host::BoxFuture<'_, Result<(), String>> {
        Box::pin(async { panic!("must not spawn after abandoned intent") })
    }
    fn clear(&self, _: atrium_host::supervise::ProcessId) -> atrium_host::BoxFuture<'_, ()> {
        Box::pin(async {
            self.cleared.notify_one();
        })
    }
    fn unverified(
        &self,
        _: atrium_host::supervise::ProcessId,
        _: &str,
    ) -> atrium_host::BoxFuture<'_, ()> {
        Box::pin(async { panic!("no process started") })
    }
}
#[tokio::test]
async fn deadline_and_cancel_answer_while_intent_is_blocked_then_clear() {
    for cancel in [false, true] {
        let f = Fixture::new();
        let recorder = std::sync::Arc::new(GatedRecorder {
            entered: Default::default(),
            release: Default::default(),
            cleared: Default::default(),
        });
        let g = atrium_git::Git::new(
            Some("/does-not-exist-atrium".into()),
            vec![],
            f.path().join("hooks"),
            recorder.clone(),
        );
        let mut ctx = f.ctx.clone();
        ctx.deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
        let repo = atrium_git::Repo {
            main: f.path().into(),
            common_dir: f.path().join(".git"),
        };
        let run = g.resolve(&ctx, &repo, "HEAD");
        tokio::pin!(run);
        tokio::select! { r = &mut run => panic!("returned before intent: {r:?}"), () = recorder.entered.notified() => {} }
        if cancel {
            ctx.cancel.cancel();
        }
        let result = tokio::time::timeout(std::time::Duration::from_secs(30), &mut run).await;
        recorder.release.notify_one();
        tokio::time::timeout(
            std::time::Duration::from_secs(30),
            recorder.cleared.notified(),
        )
        .await
        .expect("eventual clear");
        let result = result.expect("answer without waiting for recorder release");
        assert!(
            if cancel {
                matches!(result, Err(GitError::Cancelled { cleaned: true }))
            } else {
                matches!(result, Err(GitError::Deadline))
            },
            "{result:?}"
        );
    }
}

// Round-2 reproductions r4 d01/d17/d03/d22/d05, made deterministic
// by doing the foreign write inside the Git wrapper at the race point.
#[tokio::test]
async fn precommit_head_race_is_not_our_commit() {
    let f = Fixture::new();
    f.write("new", "mine");
    f.write("other", "agent");
    let g = f.program("#!/bin/sh\ncase \"$*\" in *--intent-to-add*) git add other; git commit -qm agent ;; esac\nexec git \"$@\"\n");
    let result = g.commit(&f.ctx, f.path(), &request(&f, &["new"])).await;
    assert!(matches!(result, Err(GitError::HeadMoved)), "{result:?}");
    assert_eq!(f.cmd(&["log", "-1", "--format=%s"]), "agent");
}
#[tokio::test]
async fn failed_commit_cannot_claim_foreign_child() {
    let f = Fixture::new();
    f.write("initial", "mine");
    f.write("other", "agent");
    let g = f.program("#!/bin/sh\nif [ \"$1\" = commit ]; then git add other; git commit -qm agent; exit 1; fi\nexec git \"$@\"\n");
    assert!(matches!(
        g.commit(&f.ctx, f.path(), &request(&f, &["initial"])).await,
        Err(GitError::Failed { cleaned: false, .. })
    ));
}
#[tokio::test]
async fn interrupted_commit_requires_both_selected_paths_and_message() {
    for (file, message) in [("other", "selected"), ("initial", "foreign message")] {
        let f = Fixture::new();
        f.write("initial", "mine");
        f.write("other", "agent");
        let g = f.program(&format!("#!/bin/sh\nif [ \"$1\" = commit ]; then git add {file}; git commit -qm '{message}'; kill -KILL $$; fi\nexec git \"$@\"\n"));
        assert!(matches!(
            g.commit(&f.ctx, f.path(), &request(&f, &["initial"])).await,
            Err(GitError::Unknown(_))
        ));
    }
}
#[tokio::test]
async fn unreadable_message_is_not_proof_of_an_empty_message() {
    let f = Fixture::new();
    f.write("initial", "changed");
    let g = f.program("#!/bin/sh\nif [ \"$1\" = commit ]; then git commit --only --allow-empty-message -qm '' -- initial; kill -KILL $$; fi\ncase \"$*\" in *'cat-file commit'*) : > hooks/asked; exit 1 ;; esac\nexec git \"$@\"\n");
    let mut req = request(&f, &["initial"]);
    req.message.clear();
    assert!(matches!(
        g.commit(&f.ctx, f.path(), &req).await,
        Err(GitError::Unknown(_))
    ));
    assert!(f.path().join("hooks/asked").exists());
}
#[tokio::test]
async fn branch_creation_race_is_failure_even_at_same_tip() {
    let f = Fixture::new();
    let repo = f.git.discover(&f.ctx, f.path()).await.unwrap().repo;
    let g = f.program("#!/bin/sh\ncase \"$*\" in *'update-ref --no-deref -m '*' refs/heads/feature '*) git branch feature ;; esac\nexec git \"$@\"\n");
    assert!(matches!(
        g.create_branch(&f.ctx, &repo, "feature", "HEAD", support::MARK)
            .await,
        Err(GitError::Failed { .. })
    ));
}
#[tokio::test]
async fn branch_deletion_failure_cannot_claim_foreign_deletion() {
    let f = Fixture::new();
    f.cmd(&["branch", "feature"]);
    f.mark("feature");
    let repo = f.git.discover(&f.ctx, f.path()).await.unwrap().repo;
    let tip = f.cmd(&["rev-parse", "HEAD"]);
    let g = f.program("#!/bin/sh\ncase \"$*\" in *'update-ref --no-deref -d refs/heads/feature'*) git update-ref -d refs/heads/feature; exit 1 ;; esac\nexec git \"$@\"\n");
    assert!(matches!(
        g.delete_branch(&f.ctx, &repo, "feature", Some(&tip), false, support::MARK)
            .await,
        Err(GitError::Failed { .. })
    ));
}
#[tokio::test]
async fn merge_checks_checkout_and_exact_parents() {
    for action in [
        "git checkout -q worker",
        "git commit -q --allow-empty -m agent",
    ] {
        let f = Fixture::new();
        f.cmd(&["checkout", "-qb", "worker"]);
        f.write("worker", "w");
        f.cmd(&["add", "worker"]);
        f.cmd(&["commit", "-qm", "worker"]);
        f.cmd(&["checkout", "-q", "main"]);
        let spec = f
            .git
            .merge_spec(&f.ctx, f.path(), "worker", "main", MergeMode::NoFf)
            .await
            .unwrap();
        let g = f.program(&format!(
            "#!/bin/sh\n[ \"$1\" = merge ] && {{ {action}; }}\nexec git \"$@\"\n"
        ));
        assert!(matches!(
            g.merge(&f.ctx, f.path(), &spec).await,
            Err(GitError::Unknown(_))
        ));
    }
}
#[tokio::test]
async fn nonzero_merge_is_not_success_even_if_already_merged() {
    let f = Fixture::new();
    f.cmd(&["checkout", "-qb", "worker"]);
    f.cmd(&["commit", "-q", "--allow-empty", "-m", "worker"]);
    f.cmd(&["checkout", "-q", "main"]);
    let spec = f
        .git
        .merge_spec(&f.ctx, f.path(), "worker", "main", MergeMode::FfOnly)
        .await
        .unwrap();
    let g = f.program("#!/bin/sh\n[ \"$1\" = merge ] && { git merge -q --ff-only worker; exit 128; }\nexec git \"$@\"\n");
    assert!(matches!(
        g.merge(&f.ctx, f.path(), &spec).await,
        Err(GitError::Failed {
            code: Some(128),
            ..
        })
    ));
    assert_eq!(f.cmd(&["rev-parse", "HEAD"]), spec.branch_commit);
}
#[tokio::test]
async fn successful_commit_returns_its_child_before_post_hook_commit() {
    let f = Fixture::new();
    f.write("initial", "mine");
    f.hook(
        "post-commit",
        "#!/bin/sh\n[ -n \"$N\" ] && exit 0\nN=1 git commit -q --allow-empty -m bump\n",
    );
    let made = f
        .git
        .commit(&f.ctx, f.path(), &request(&f, &["initial"]))
        .await
        .unwrap();
    assert_eq!(made, f.cmd(&["rev-parse", "HEAD^"]));
    assert_eq!(f.cmd(&["show", "-s", "--format=%s", &made]), "selected");
}
#[tokio::test]
async fn directory_replaced_by_symlink_commits_with_deletions() {
    for selected in [vec!["initial"], vec!["dir", "dir/a", "dir/b"]] {
        let f = Fixture::new();
        std::fs::create_dir(f.path().join("dir")).unwrap();
        f.write("dir/a", "a");
        f.write("dir/b", "b");
        f.cmd(&["add", "dir"]);
        f.cmd(&["commit", "-qm", "directory"]);
        std::fs::remove_dir_all(f.path().join("dir")).unwrap();
        std::os::unix::fs::symlink("initial", f.path().join("dir")).unwrap();
        f.write("initial", "changed");
        f.git
            .commit(&f.ctx, f.path(), &request(&f, &selected))
            .await
            .unwrap();
    }
}
#[tokio::test]
async fn large_unselected_deletions_use_stdin() {
    let f = Fixture::new();
    std::fs::create_dir(f.path().join("dir")).unwrap();
    for i in 0..2000 {
        f.write(format!("dir/{i:04}-{}", "x".repeat(100)), "");
    }
    f.cmd(&["add", "dir"]);
    f.cmd(&["commit", "-qm", "directory"]);
    std::fs::remove_dir_all(f.path().join("dir")).unwrap();
    f.write("initial", "changed");
    let g = f.program("#!/bin/sh\ncase \"$*\" in *'update-index --force-remove -z --stdin'*) : > hooks/removed-via-stdin ;; esac\nexec git \"$@\"\n");
    g.commit(&f.ctx, f.path(), &request(&f, &["initial"]))
        .await
        .unwrap();
    assert!(f.path().join("hooks/removed-via-stdin").exists());
}
#[tokio::test]
async fn one_fatal_filter_has_logarithmic_process_cost() {
    let f = Fixture::new();
    for i in 0..1000 {
        f.write(format!("good{i:04}"), "good");
    }
    f.write("bad", "unavailable");
    f.write(".gitattributes", "bad filter=broken\n");
    f.cmd(&["config", "filter.broken.clean", "false"]);
    f.cmd(&["config", "filter.broken.required", "true"]);
    let before = f.recorder.0.lock().unwrap().len();
    f.git
        .diff_summary(&f.ctx, f.path(), DiffScope::Uncommitted, None)
        .await
        .unwrap();
    let count = (f.recorder.0.lock().unwrap().len() - before) / 3;
    assert!(count < 60, "{count} processes for one bad path");
}
#[tokio::test]
async fn stash_headers_are_not_files() {
    let f = Fixture::new();
    f.write("initial", "stash");
    f.cmd(&["stash", "-q"]);
    f.cmd(&["config", "status.showStash", "true"]);
    assert_eq!(
        f.git
            .status(&f.ctx, f.path(), None)
            .await
            .unwrap()
            .changed_files,
        0
    );
}
#[tokio::test]
async fn replaced_directory_patch_contains_only_exact_file() {
    let f = Fixture::new();
    std::fs::create_dir(f.path().join("dir")).unwrap();
    f.write("dir/a", "from a\n");
    f.write("dir/b", "from b\n");
    f.cmd(&["add", "dir"]);
    f.cmd(&["commit", "-qm", "directory"]);
    std::fs::remove_dir_all(f.path().join("dir")).unwrap();
    f.write("dir", "new file\n");
    let d = f
        .git
        .file_diff(
            &f.ctx,
            f.path(),
            DiffScope::Uncommitted,
            None,
            &Fixture::id("dir"),
            DiffContext::Lines { n: 3 },
        )
        .await
        .unwrap();
    assert_eq!(d.hunks.len(), 1);
    assert_eq!(d.truncated_lines, 0);
    assert!(d.hunks[0].lines.iter().all(|l| !l.text.contains("from ")));
}
#[tokio::test]
async fn inherited_pathspec_controls_do_not_reach_hooks() {
    let f = Fixture::new();
    f.write("initial", "changed");
    f.hook("pre-commit", "#!/bin/sh\ntest -z \"$GIT_LITERAL_PATHSPECS$GIT_GLOB_PATHSPECS$GIT_NOGLOB_PATHSPECS$GIT_ICASE_PATHSPECS\"\n");
    // Set inherited variables in a wrapper: no process-global environment race.
    let g = f.program("#!/bin/sh\nexec git \"$@\"\n");
    // The public base environment represents daemon-provided environment too.
    let mut env = f.base_env();
    env.insert(0, ("GIT_ICASE_PATHSPECS".into(), "1".into()));
    env.insert(0, ("GIT_LITERAL_PATHSPECS".into(), "1".into()));
    let _ = g;
    let g = atrium_git::Git::new(None, env, f.path().join("hooks"), f.recorder.clone());
    g.commit(&f.ctx, f.path(), &request(&f, &["initial"]))
        .await
        .unwrap();
}

#[tokio::test]
async fn partial_clone_fetches_required_blobs_once_into_real_store() {
    let f = Fixture::new();
    f.cmd(&["config", "uploadpack.allowFilter", "true"]);
    f.cmd(&["config", "uploadpack.allowAnySHA1InWant", "true"]);
    f.write("initial", "one\ntwo\n");
    f.cmd(&["commit", "-qam", "second"]);
    let clone = f.path().join("hooks/clone");
    f.cmd(&[
        "clone",
        "-q",
        "--filter=blob:none",
        "--no-checkout",
        &format!("file://{}", f.path().display()),
        clone.to_str().unwrap(),
    ]);
    f.at(&clone, &["reset", "-q"]);
    std::fs::write(clone.join("initial"), "one\nthree\n").unwrap();
    let index_before = std::fs::read(clone.join(".git/index")).unwrap();
    let new_blob = f.at(&clone, &["hash-object", "initial"]);
    let oid = f.cmd(&["rev-parse", "HEAD:initial"]);
    // `--batch-all-objects` inspects only local loose/packed objects without
    // triggering a promisor lazy fetch (supported on Git 2.39.0+).
    let local_objects = || {
        f.at(
            &clone,
            &[
                "cat-file",
                "--batch-all-objects",
                "--batch-check=%(objectname)",
            ],
        )
    };
    assert!(
        !local_objects().lines().any(|line| line == oid),
        "blob {oid} should not be present locally before diff_summary"
    );
    f.git
        .diff_summary(&f.ctx, &clone, DiffScope::Uncommitted, None)
        .await
        .unwrap();
    assert_eq!(
        std::fs::read(clone.join(".git/index")).unwrap(),
        index_before
    );
    let after = local_objects();
    assert!(
        after.lines().any(|line| line == oid),
        "required blob {oid} should be fetched into real store"
    );
    assert!(
        !after.lines().any(|line| line == new_blob),
        "snapshot must not write working-tree blob into real store"
    );
    // Remove the remote: another read can only succeed using persisted objects.
    f.at(
        &clone,
        &["remote", "set-url", "origin", "/does-not-exist-atrium"],
    );
    assert_eq!(f.at(&clone, &["cat-file", "-t", &oid]), "blob");
    f.git
        .diff_summary(&f.ctx, &clone, DiffScope::Uncommitted, None)
        .await
        .unwrap();
}

#[tokio::test]
async fn push_and_merge_hooks_keep_normal_git_environment() {
    for merge in [false, true] {
        let f = Fixture::new();
        let script = "#!/bin/sh\nprintf '%s' \"$LC_ALL\" > hooks/locale\nprintf '%s' \"$GIT_LITERAL_PATHSPECS$GIT_OPTIONAL_LOCKS\" > hooks/controls\ntest -z \"$GIT_LITERAL_PATHSPECS$GIT_OPTIONAL_LOCKS\"\n";
        if merge {
            f.cmd(&["checkout", "-qb", "worker"]);
            f.write("worker", "w");
            f.cmd(&["add", "worker"]);
            f.cmd(&["commit", "-qm", "worker"]);
            f.cmd(&["checkout", "-q", "main"]);
            f.hook("pre-merge-commit", script);
            let spec = f
                .git
                .merge_spec(&f.ctx, f.path(), "worker", "main", MergeMode::NoFf)
                .await
                .unwrap();
            f.git.merge(&f.ctx, f.path(), &spec).await.unwrap();
        } else {
            let remote = f.path().join("hooks/remote");
            f.cmd(&["init", "-q", "--bare", remote.to_str().unwrap()]);
            f.cmd(&["remote", "add", "origin", remote.to_str().unwrap()]);
            f.hook("pre-push", script);
            let spec = f.git.push_spec(&f.ctx, f.path(), None).await.unwrap();
            f.git.push(&f.ctx, f.path(), &spec).await.unwrap();
        }
        use std::os::unix::ffi::OsStrExt;
        assert!(
            std::fs::read(f.path().join("hooks/controls"))
                .unwrap()
                .is_empty()
        );
        assert_eq!(
            std::fs::read(f.path().join("hooks/locale")).unwrap(),
            std::env::var_os("LC_ALL").unwrap_or_default().as_bytes()
        );
    }
}

#[tokio::test]
async fn submodule_linked_discovery_uses_core_worktree() {
    let f = Fixture::new();
    let superproject = f.path().join("hooks/super");
    std::fs::create_dir(&superproject).unwrap();
    f.at(&superproject, &["init", "-q", "-b", "main"]);
    f.at(
        &superproject,
        &[
            "-c",
            "protocol.file.allow=always",
            "submodule",
            "add",
            "-q",
            f.path().to_str().unwrap(),
            "sub",
        ],
    );
    let sub = superproject.join("sub");
    let linked = f.path().join("hooks/linked");
    f.at(&sub, &["worktree", "add", "-q", linked.to_str().unwrap()]);
    for path in [&sub, &linked] {
        let info = f.git.discover(&f.ctx, path).await.unwrap();
        assert_eq!(info.repo.main, sub);
        assert_eq!(
            f.git.worktrees(&f.ctx, &info.repo).await.unwrap()[0].path,
            sub
        );
    }
}

#[tokio::test]
async fn linked_separate_git_dir_without_core_worktree_is_explained() {
    let f = Fixture::new();
    let main = f.path().join("hooks/main");
    std::fs::create_dir(&main).unwrap();
    let metadata = f.path().join("hooks/metadata");
    f.at(
        &main,
        &[
            "init",
            "-q",
            "--separate-git-dir",
            metadata.to_str().unwrap(),
        ],
    );
    f.at(&main, &["commit", "-q", "--allow-empty", "-m", "initial"]);
    let linked = f.path().join("hooks/linked");
    f.at(&main, &["worktree", "add", "-q", linked.to_str().unwrap()]);
    assert!(
        matches!(f.git.discover(&f.ctx, &linked).await, Err(GitError::Precondition(s)) if s.contains("core.worktree"))
    );
    let info = f.git.discover(&f.ctx, &main).await.unwrap();
    assert_eq!(
        f.git.worktrees(&f.ctx, &info.repo).await.unwrap()[0].path,
        main
    );
}
