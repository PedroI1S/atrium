mod support;
use atrium_git::GitError;
use atrium_protocol::git::{DiffContext, DiffScope};
use support::Fixture;

struct CancelAfterClear {
    marker: std::path::PathBuf,
    cancel: atrium_host::supervise::CancelToken,
}
impl atrium_host::supervise::ProcessRecorder for CancelAfterClear {
    fn intent(
        &self,
        _: &atrium_host::supervise::ProcessOwner,
    ) -> atrium_host::BoxFuture<'_, Result<atrium_host::supervise::ProcessId, String>> {
        Box::pin(async { Ok(atrium_host::supervise::ProcessId(1)) })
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
        Box::pin(async { Ok(()) })
    }
    fn clear(&self, _: atrium_host::supervise::ProcessId) -> atrium_host::BoxFuture<'_, ()> {
        Box::pin(async {
            if self.marker.exists() {
                self.cancel.cancel();
            }
        })
    }
    fn unverified(
        &self,
        _: atrium_host::supervise::ProcessId,
        _: &str,
    ) -> atrium_host::BoxFuture<'_, ()> {
        Box::pin(async {})
    }
}
fn recorded_git(
    f: &Fixture,
    rec: std::sync::Arc<dyn atrium_host::supervise::ProcessRecorder>,
) -> atrium_git::Git {
    atrium_git::Git::new(None, f.base_env(), f.path().join("hooks"), rec)
}

#[tokio::test]
async fn expanded_url_cannot_name_a_remote() {
    let f = Fixture::new();
    f.cmd(&["remote", "add", "origin", "file:///previewed"]);
    f.cmd(&[
        "config",
        "remote.file:///previewed.url",
        "file:///elsewhere",
    ]);
    assert!(matches!(
        f.git.push_spec(&f.ctx, f.path(), None).await,
        Err(GitError::Precondition(_))
    ));
}
#[tokio::test]
async fn expanded_url_cannot_name_a_legacy_remote() {
    for directory in ["remotes", "branches"] {
        let f = Fixture::new();
        f.cmd(&["remote", "add", "origin", "target"]);
        std::fs::create_dir_all(f.path().join(".git").join(directory)).unwrap();
        f.write(
            format!(".git/{directory}/target"),
            "URL: file:///elsewhere\n",
        );
        assert!(matches!(
            f.git.push_spec(&f.ctx, f.path(), None).await,
            Err(GitError::Precondition(_))
        ));
    }
}
#[tokio::test]
async fn valueless_mirror_is_true() {
    let f = Fixture::new();
    f.cmd(&["remote", "add", "origin", "file:///previewed"]);
    let p = f.path().join(".git/config");
    let mut config = std::fs::read(p.clone()).unwrap();
    config.extend_from_slice(b"\n[remote \"origin\"]\nmirror\n");
    std::fs::write(p, config).unwrap();
    assert!(matches!(
        f.git.push_spec(&f.ctx, f.path(), None).await,
        Err(GitError::Precondition(_))
    ));
}
#[tokio::test]
async fn deleted_directory_is_not_a_file_id() {
    let f = Fixture::new();
    std::fs::create_dir(f.path().join("dir")).unwrap();
    f.write("dir/a", "a");
    f.cmd(&["add", "dir"]);
    f.cmd(&["commit", "-m", "dir"]);
    std::fs::remove_dir_all(f.path().join("dir")).unwrap();
    assert!(matches!(
        f.git
            .file_diff(
                &f.ctx,
                f.path(),
                DiffScope::Uncommitted,
                None,
                &Fixture::id("dir"),
                DiffContext::Lines { n: 3 }
            )
            .await,
        Err(GitError::Invalid(_))
    ));
}
#[tokio::test]
async fn diff_ignores_color_and_blank_suppression() {
    let f = Fixture::new();
    f.write("initial", "one\n\ntwo\n");
    f.cmd(&["add", "initial"]);
    f.cmd(&["commit", "-m", "blank"]);
    f.write("initial", "one\n\nthree\n");
    let id = Fixture::id("initial");
    let read = || {
        f.git.file_diff(
            &f.ctx,
            f.path(),
            DiffScope::Uncommitted,
            None,
            &id,
            DiffContext::Lines { n: 3 },
        )
    };
    let expected = read().await.unwrap();
    f.cmd(&["config", "color.ui", "always"]);
    f.cmd(&["config", "diff.suppressBlankEmpty", "true"]);
    assert_eq!(expected, read().await.unwrap());
}
#[tokio::test]
async fn author_has_no_timestamp() {
    let f = Fixture::new();
    assert_eq!(
        f.git.commit_info(&f.ctx, f.path()).await.unwrap().author,
        "Test <test@example.invalid>"
    );
}

#[tokio::test]
async fn hook_receives_normal_git_environment() {
    let f = Fixture::new();
    f.write("initial", "changed\n");
    f.hook(
        "pre-commit",
        "#!/bin/sh\nprintf '%s' \"$LC_ALL\" > hooks/hook-locale\ntest -z \"$GIT_LITERAL_PATHSPECS$GIT_OPTIONAL_LOCKS\" || exit 1\n",
    );
    let req = atrium_protocol::git::CommitRequest {
        files: vec![Fixture::id("initial")],
        message: "change".into(),
        expected_head: Some(f.cmd(&["rev-parse", "HEAD"])),
    };
    f.git.commit(&f.ctx, f.path(), &req).await.unwrap();
    use std::os::unix::ffi::OsStrExt;
    assert_eq!(
        std::fs::read(f.path().join("hooks/hook-locale")).unwrap(),
        std::env::var_os("LC_ALL").unwrap_or_default().as_bytes()
    );
}

#[tokio::test]
async fn post_commit_failure_does_not_remove_landed_file() {
    let f = Fixture::new();
    f.write("new", "new\n");
    // A hook may fail after git has already updated HEAD.
    f.hook("post-commit", "#!/bin/sh\nexit 1\n");
    let req = atrium_protocol::git::CommitRequest {
        files: vec![Fixture::id("new")],
        message: "new".into(),
        expected_head: Some(f.cmd(&["rev-parse", "HEAD"])),
    };
    let head = f.git.commit(&f.ctx, f.path(), &req).await.unwrap();
    assert_eq!(head, f.cmd(&["rev-parse", "HEAD"]));
    assert!(f.cmd(&["status", "--porcelain"]).is_empty());
}

#[tokio::test]
async fn separate_git_dir_preserves_main_checkout() {
    let f = Fixture::new();
    let work = f.path().join("separate");
    std::fs::create_dir(&work).unwrap();
    let gitdir = f.path().join("metadata");
    f.at(
        &work,
        &["init", "--separate-git-dir", gitdir.to_str().unwrap()],
    );
    let info = f.git.discover(&f.ctx, &work).await.unwrap();
    assert!(info.is_main);
    assert_eq!(info.repo.main, work);
}

#[tokio::test]
async fn snapshot_does_not_write_user_objects() {
    let f = Fixture::new();
    f.write("initial", "unique content for private snapshot\n");
    let count = || f.cmd(&["count-objects", "-v"]);
    let before = count();
    f.git.tree_fingerprint(&f.ctx, f.path()).await.unwrap();
    assert_eq!(before, count());
}

#[tokio::test]
async fn unrelated_nested_repo_does_not_block_commit_or_status() {
    let f = Fixture::new();
    let nested = f.path().join("nested");
    std::fs::create_dir(&nested).unwrap();
    f.at(&nested, &["init"]);
    f.write("initial", "changed\n");
    let status = f.git.status(&f.ctx, f.path(), None).await.unwrap();
    assert_eq!((status.changed_files, status.untracked), (2, 1));
    let req = atrium_protocol::git::CommitRequest {
        files: vec![Fixture::id("initial")],
        message: "change".into(),
        expected_head: Some(f.cmd(&["rev-parse", "HEAD"])),
    };
    f.git.commit(&f.ctx, f.path(), &req).await.unwrap();
}

#[tokio::test]
async fn fifo_index_is_refused_without_opening_it() {
    if std::env::var_os("ATRIUM_FIFO_PROBE").is_none() {
        let mut child = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "fifo_index_is_refused_without_opening_it"])
            .env("ATRIUM_FIFO_PROBE", "1")
            .spawn()
            .unwrap();
        let started = std::time::Instant::now();
        let status = loop {
            if let Some(status) = child.try_wait().unwrap() {
                break status;
            }
            if started.elapsed() > std::time::Duration::from_secs(30) {
                child.kill().unwrap();
                break child.wait().unwrap();
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        };
        assert!(
            status.success(),
            "FIFO probe must fail promptly, never hang: {status}"
        );
        return;
    }
    let f = Fixture::new();
    let index = f.path().join(".git/index");
    std::fs::remove_file(&index).unwrap();
    assert!(
        std::process::Command::new("mkfifo")
            .arg(&index)
            .status()
            .unwrap()
            .success()
    );
    let result = tokio::time::timeout(
        std::time::Duration::from_secs(20),
        f.git.tree_fingerprint(&f.ctx, f.path()),
    )
    .await;
    assert!(
        matches!(result.expect("nonblocking index open"), Err(GitError::Precondition(s)) if s.contains("regular file"))
    );
}

#[tokio::test]
async fn commit_does_not_hash_unselected_files() {
    let f = Fixture::new();
    f.write("initial", "changed\n");
    f.write("unselected.bin", "unavailable\n");
    f.write(".gitattributes", "*.bin filter=missing\n");
    support::executable(
        &f.path().join("hooks/filter"),
        "#!/bin/sh\n: > hooks/unselected-was-read\ncat\n",
    );
    f.cmd(&["config", "filter.missing.clean", "./hooks/filter"]);
    let req = atrium_protocol::git::CommitRequest {
        files: vec![Fixture::id("initial")],
        message: "selected".into(),
        expected_head: Some(f.cmd(&["rev-parse", "HEAD"])),
    };
    let before = f.recorder.0.lock().unwrap().len();
    f.git.commit(&f.ctx, f.path(), &req).await.unwrap();
    assert!(!f.path().join("hooks/unselected-was-read").exists());
    assert!(
        f.recorder.0.lock().unwrap().len() - before < 60,
        "no fallback per unselected file"
    );
}
#[tokio::test]
async fn unavailable_filter_content_has_a_metadata_fingerprint() {
    let f = Fixture::new();
    f.write(".gitattributes", "*.bin filter=missing\n");
    f.cmd(&["config", "filter.missing.clean", "does-not-exist-atrium"]);
    f.cmd(&["config", "filter.missing.required", "true"]);
    f.write("unavailable.bin", "x");
    let before = f.git.tree_fingerprint(&f.ctx, f.path()).await.unwrap();
    let summary = f
        .git
        .diff_summary(&f.ctx, f.path(), DiffScope::Uncommitted, None)
        .await
        .unwrap();
    assert!(
        summary
            .files
            .iter()
            .any(|file| file.id == Fixture::id("unavailable.bin") && file.additions == 0)
    );
    f.write("unavailable.bin", "different size");
    assert_ne!(
        before,
        f.git.tree_fingerprint(&f.ctx, f.path()).await.unwrap()
    );
}

#[tokio::test]
async fn thousand_file_commit_uses_bounded_process_count() {
    let f = Fixture::new();
    let files = (0..1000)
        .map(|i| {
            let p = format!("file{i}");
            f.write(&p, "x\n");
            Fixture::id(p)
        })
        .collect();
    let req = atrium_protocol::git::CommitRequest {
        files,
        message: "batch".into(),
        expected_head: Some(f.cmd(&["rev-parse", "HEAD"])),
    };
    f.git.commit(&f.ctx, f.path(), &req).await.unwrap();
    assert!(
        f.recorder
            .0
            .lock()
            .unwrap()
            .iter()
            .filter(|s| *s == "intent")
            .count()
            < 40
    );
}

#[tokio::test]
async fn directory_replacement_requires_removed_ids() {
    let f = Fixture::new();
    std::fs::create_dir(f.path().join("dir")).unwrap();
    f.write("dir/a", "a\n");
    f.cmd(&["add", "dir"]);
    f.cmd(&["commit", "-m", "dir"]);
    std::fs::remove_dir_all(f.path().join("dir")).unwrap();
    f.write("dir", "replacement\n");
    let mut req = atrium_protocol::git::CommitRequest {
        files: vec![Fixture::id("dir")],
        message: "replace".into(),
        expected_head: Some(f.cmd(&["rev-parse", "HEAD"])),
    };
    assert!(matches!(
        f.git.commit(&f.ctx, f.path(), &req).await,
        Err(GitError::Invalid(_))
    ));
    f.git
        .file_diff(
            &f.ctx,
            f.path(),
            DiffScope::Uncommitted,
            None,
            &Fixture::id("dir/a"),
            DiffContext::Lines { n: 3 },
        )
        .await
        .unwrap();
    req.files.push(Fixture::id("dir/a"));
    f.git.commit(&f.ctx, f.path(), &req).await.unwrap();
    assert_eq!(f.cmd(&["ls-tree", "--name-only", "HEAD"]), "dir\ninitial");
}

#[tokio::test]
async fn type_change_does_not_show_patch_headers_as_content() {
    let f = Fixture::new();
    std::fs::remove_file(f.path().join("initial")).unwrap();
    std::os::unix::fs::symlink("target", f.path().join("initial")).unwrap();
    let diff = f
        .git
        .file_diff(
            &f.ctx,
            f.path(),
            DiffScope::Uncommitted,
            None,
            &Fixture::id("initial"),
            DiffContext::Lines { n: 3 },
        )
        .await
        .unwrap();
    let lines: Vec<_> = diff
        .hunks
        .iter()
        .flat_map(|h| &h.lines)
        .map(|l| l.text.as_str())
        .collect();
    assert!(
        !lines
            .iter()
            .any(|l| l.starts_with("-- ") || l.starts_with("++ "))
    );
}

#[tokio::test]
async fn rename_diff_matches_summary() {
    let f = Fixture::new();
    f.write(
        "initial",
        (0..50).map(|n| format!("line {n}\n")).collect::<String>(),
    );
    f.cmd(&["add", "initial"]);
    f.cmd(&["commit", "-m", "lines"]);
    f.cmd(&["mv", "initial", "renamed"]);
    f.write(
        "renamed",
        (0..50)
            .map(|n| {
                if n == 25 {
                    "changed\n".into()
                } else {
                    format!("line {n}\n")
                }
            })
            .collect::<String>(),
    );
    let diff = f
        .git
        .file_diff(
            &f.ctx,
            f.path(),
            DiffScope::Uncommitted,
            None,
            &Fixture::id("renamed"),
            DiffContext::Lines { n: 3 },
        )
        .await
        .unwrap();
    let removed = diff
        .hunks
        .iter()
        .flat_map(|h| &h.lines)
        .filter(|l| l.kind == atrium_protocol::git::LineKind::Removed)
        .count();
    assert_eq!(removed, 1);
}

#[tokio::test]
async fn non_utf8_worktree_branch_does_not_disable_discovery() {
    let f = Fixture::new();
    let info = f.git.discover(&f.ctx, f.path()).await.unwrap();
    let head = f.cmd(&["rev-parse", "HEAD"]);
    // Byte-level porcelain decoding of a non-UTF-8 branch name works everywhere,
    // including filesystems (like macOS APFS) that reject invalid UTF-8 loose refs.
    let wt_fake = f.path().join("synthetic-linked");
    let synthetic = f.program(&format!(
        "#!/bin/sh\nprintf 'worktree %s\\000HEAD %s\\000branch refs/heads/main\\000\\000worktree %s\\000HEAD %s\\000branch refs/heads/b\\377\\000\\000' '{}' '{}' '{}' '{}'\n",
        f.path().display(),
        head,
        wt_fake.display(),
        head
    ));
    let entries = synthetic.worktrees(&f.ctx, &info.repo).await.unwrap();
    assert!(
        entries
            .iter()
            .any(|w| w.path == wt_fake && w.branch.is_none()),
        "non-UTF-8 branch must decode as None without failing discovery: {entries:?}"
    );
    // Valid non-ASCII UTF-8 branch discovery via real git runs on every platform.
    let wt_utf8 = f.path().join("linked-utf8");
    f.cmd(&["branch", "b-café"]);
    f.cmd(&["worktree", "add", wt_utf8.to_str().unwrap(), "b-café"]);
    assert!(
        f.git
            .worktrees(&f.ctx, &info.repo)
            .await
            .unwrap()
            .iter()
            .any(|w| w.path == wt_utf8 && w.branch.as_deref() == Some("b-café"))
    );
    // On byte-transparent filesystems, also exercise real git with a raw non-UTF-8 branch ref.
    if support::supports_non_utf8_filenames(f.path()) {
        use std::os::unix::ffi::OsStringExt;
        let branch = std::ffi::OsString::from_vec(b"b\xff".to_vec());
        let out = std::process::Command::new("git")
            .current_dir(f.path())
            .args(["branch"])
            .arg(&branch)
            .envs(f.base_env())
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "git branch failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        let wt = f.path().join("linked");
        let out = std::process::Command::new("git")
            .current_dir(f.path())
            .args(["worktree", "add"])
            .arg(&wt)
            .arg(branch)
            .envs(f.base_env())
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "git worktree add failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        let info = f.git.discover(&f.ctx, f.path()).await.unwrap();
        assert!(
            f.git
                .worktrees(&f.ctx, &info.repo)
                .await
                .unwrap()
                .iter()
                .any(|w| w.path == wt && w.branch.is_none())
        );
    }
}

#[tokio::test]
async fn worktree_leaf_api_and_exact_branch() {
    let f = Fixture::new();
    let repo = f.git.discover(&f.ctx, f.path()).await.unwrap().repo;
    f.cmd(&["branch", "worker"]);
    let parent = tempfile::tempdir_in(env!("CARGO_MANIFEST_DIR")).unwrap();
    let path = parent.path().join("leaf");
    let leaf = match f.git.create_leaf(&repo, &path) {
        Ok(leaf) => leaf,
        Err(GitError::Precondition(_)) => return, // This sandbox's /home is foreign-owned.
        Err(e) => panic!("{e:?}"),
    };
    assert!(f.git.create_leaf(&repo, &path).is_err());
    assert!(
        !f.git
            .remove_empty_leaf(&path, (leaf.0, leaf.1 + 1))
            .unwrap()
    );
    f.write("unused", "unused");
    std::fs::write(path.join("foreign"), "foreign").unwrap();
    assert!(!f.git.remove_empty_leaf(&path, leaf).unwrap());
    std::fs::remove_file(path.join("foreign")).unwrap();
    let entry = f
        .git
        .add_worktree(&f.ctx, &repo, &path, "worker")
        .await
        .unwrap();
    assert_eq!(entry.branch.as_deref(), Some("worker"));
    f.git
        .remove_worktree(
            &f.ctx,
            &repo,
            &path,
            support::owned(&f.git, &repo, &path),
            true,
        )
        .await
        .unwrap();
}
#[tokio::test]
async fn worktree_refuses_remote_dwim_and_hash_operands() {
    let f = Fixture::new();
    let repo = f.git.discover(&f.ctx, f.path()).await.unwrap().repo;
    f.cmd(&["update-ref", "refs/remotes/origin/feature", "HEAD"]);
    let parent = tempfile::tempdir_in(env!("CARGO_MANIFEST_DIR")).unwrap();
    let path = parent.path().join("leaf");
    std::fs::create_dir(&path).unwrap();
    for branch in ["feature".to_owned(), f.cmd(&["rev-parse", "HEAD"])] {
        assert!(
            matches!(f.git.add_worktree(&f.ctx,&repo,&path,&branch).await,Err(GitError::Precondition(s)) if s.contains("existing local branch"))
        );
        assert!(std::fs::read_dir(&path).unwrap().next().is_none());
    }
    assert!(!f.cmd(&["branch", "--list"]).contains("feature"));
}
#[test]
fn git_full_branch_ref_worktree_semantics() {
    let f = Fixture::new();
    f.cmd(&["branch", "worker"]);
    let path = f.path().join("linked");
    f.cmd(&[
        "worktree",
        "add",
        "--",
        path.to_str().unwrap(),
        "refs/heads/worker",
    ]);
    assert_eq!(f.at(&path, &["branch", "--show-current"]), "");
}

async fn wait_for(path: &std::path::Path) {
    tokio::time::timeout(std::time::Duration::from_secs(30), async {
        while !path.exists() {
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn dropped_commit_cancels_with_cleanup_and_closes_record() {
    let f = Fixture::new();
    f.write("initial", "changed\n");
    f.hook(
        "pre-commit",
        "#!/bin/sh\ntrap 'exit 1' TERM\nprintf ready > hooks/ready\nwhile :; do sleep 0.05; done\n",
    );
    let req = atrium_protocol::git::CommitRequest {
        files: vec![Fixture::id("initial")],
        message: "drop".into(),
        expected_head: Some(f.cmd(&["rev-parse", "HEAD"])),
    };
    let ready = f.path().join("hooks/ready");
    tokio::select! {
        result=f.git.commit(&f.ctx,f.path(),&req)=>panic!("ended before drop: {result:?}"),
        _=wait_for(&ready)=>(),
    }
    tokio::time::timeout(std::time::Duration::from_secs(30), async {
        loop {
            let log = f.recorder.0.lock().unwrap().clone();
            if log.last().is_some_and(|s| s == "clear")
                && !f.path().join(".git/index.lock").exists()
            {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    assert_eq!(f.cmd(&["rev-parse", "HEAD"]), req.expected_head.unwrap());
}

#[tokio::test]
async fn cancel_after_commit_lands_keeps_the_new_index() {
    let f = Fixture::new();
    f.write("new", "new\n");
    f.hook("post-commit","#!/bin/sh\ntrap 'exit 0' TERM\nprintf ready > hooks/landed\nwhile :; do sleep 0.05; done\n");
    let req = atrium_protocol::git::CommitRequest {
        files: vec![Fixture::id("new")],
        message: "landed".into(),
        expected_head: Some(f.cmd(&["rev-parse", "HEAD"])),
    };
    let landed = f.path().join("hooks/landed");
    let commit = f.git.commit(&f.ctx, f.path(), &req);
    tokio::pin!(commit);
    let result = tokio::select! {
        result = &mut commit => panic!("commit ended before post-commit marker: {result:?}"),
        () = wait_for(&landed) => {
            f.ctx.cancel.cancel();
            commit.await
        }
    };
    assert_eq!(result.unwrap(), f.cmd(&["rev-parse", "HEAD"]));
    assert!(f.cmd(&["status", "--porcelain"]).is_empty());
}
#[tokio::test]
async fn unreadable_postwrite_head_never_triggers_index_cleanup() {
    let f = Fixture::new();
    f.write("new", "new\n");
    f.hook("post-commit", "#!/bin/sh\n: > hooks/landed\n");
    let req = atrium_protocol::git::CommitRequest {
        files: vec![Fixture::id("new")],
        message: "landed".into(),
        expected_head: Some(f.cmd(&["rev-parse", "HEAD"])),
    };
    let g = f.program("#!/bin/sh\ncase \"$*\" in *'rev-parse --verify HEAD'*|*'symbolic-ref --quiet HEAD'*|*'rev-list'*) [ -e hooks/landed ] && exit 1 ;; *'update-index --force-remove'*) : > hooks/cleanup-attempt ;; esac\nexec git \"$@\"\n");
    assert!(g.commit(&f.ctx, f.path(), &req).await.is_err());
    assert!(!f.path().join("hooks/cleanup-attempt").exists());
    assert_eq!(f.cmd(&["show", "HEAD:new"]), "new");
    assert!(f.cmd(&["status", "--porcelain"]).is_empty());
}

#[tokio::test]
async fn merge_no_commit_config_cannot_report_old_head_as_merged() {
    let f = Fixture::new();
    f.cmd(&["checkout", "-b", "worker"]);
    f.write("new", "new");
    f.cmd(&["add", "new"]);
    f.cmd(&["commit", "-m", "worker"]);
    f.cmd(&["checkout", "main"]);
    f.cmd(&["config", "branch.main.mergeOptions", "--no-commit"]);
    let spec = f
        .git
        .merge_spec(
            &f.ctx,
            f.path(),
            "worker",
            "main",
            atrium_protocol::git::MergeMode::NoFf,
        )
        .await
        .unwrap();
    assert!(f.git.merge(&f.ctx, f.path(), &spec).await.is_err());
    assert!(!f.path().join(".git/MERGE_HEAD").exists());
    assert_eq!(f.cmd(&["rev-parse", "HEAD"]), spec.into_commit);
}

#[tokio::test]
async fn landed_merge_survives_cancel_at_record_clear() {
    let f = Fixture::new();
    f.cmd(&["checkout", "-b", "worker"]);
    f.write("new", "new");
    f.cmd(&["add", "new"]);
    f.cmd(&["commit", "-m", "worker"]);
    f.cmd(&["checkout", "main"]);
    f.hook("post-merge", "#!/bin/sh\nprintf landed > hooks/merged\n");
    let spec = f
        .git
        .merge_spec(
            &f.ctx,
            f.path(),
            "worker",
            "main",
            atrium_protocol::git::MergeMode::FfOnly,
        )
        .await
        .unwrap();
    let git = recorded_git(
        &f,
        std::sync::Arc::new(CancelAfterClear {
            marker: f.path().join("hooks/merged"),
            cancel: f.ctx.cancel.clone(),
        }),
    );
    assert_eq!(
        git.merge(&f.ctx, f.path(), &spec).await.unwrap(),
        spec.branch_commit
    );
    assert!(f.ctx.cancel.is_cancelled());
}

#[tokio::test]
async fn prewrite_cancel_reports_cleaned() {
    for merge in [false, true] {
        let f = Fixture::new();
        f.cmd(&["branch", "worker"]);
        let spec = f
            .git
            .merge_spec(
                &f.ctx,
                f.path(),
                "worker",
                "main",
                atrium_protocol::git::MergeMode::NoFf,
            )
            .await
            .unwrap();
        let req = atrium_protocol::git::CommitRequest {
            files: vec![Fixture::id("initial")],
            message: "cancel".into(),
            expected_head: Some(f.cmd(&["rev-parse", "HEAD"])),
        };
        let g = f.program("#!/bin/sh\n: > hooks/preflight-started\nexec sleep 60\n");
        let marker = f.path().join("hooks/preflight-started");
        let operation = async {
            if merge {
                g.merge(&f.ctx, f.path(), &spec).await
            } else {
                g.commit(&f.ctx, f.path(), &req).await
            }
        };
        tokio::pin!(operation);
        let result = tokio::select! {
            result = &mut operation => panic!("operation ended before preflight marker: {result:?}"),
            () = wait_for(&marker) => {
                f.ctx.cancel.cancel();
                operation.await
            }
        };
        assert!(
            matches!(result, Err(GitError::Cancelled { cleaned: true })),
            "{result:?}"
        );
    }
}
