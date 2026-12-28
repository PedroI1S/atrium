use crate::{
    Git, GitCtx, GitError, OwnedTree, Repo, WorktreeEntry,
    commit::cleaned,
    marks::is_owned,
    outcome::End,
    runner::{Input, args},
};
use rustix::fs::{Mode, OFlags, mkdirat, openat};
use std::{
    ffi::CString,
    fs::File,
    os::unix::{ffi::OsStrExt, fs::MetadataExt},
    path::{Component, Path},
};

pub(crate) fn refuse(message: &str) -> GitError {
    GitError::Precondition(message.into())
}

fn create_leaf(parent: &File, name: &std::ffi::OsStr) -> Result<(), GitError> {
    let name = CString::new(name.as_bytes()).map_err(|_| refuse("NUL in leaf"))?;
    mkdirat(parent, name.as_c_str(), Mode::RWXU).map_err(|error| {
        if error == rustix::io::Errno::EXIST {
            refuse("worktree leaf already exists")
        } else {
            GitError::Spawn(error.into())
        }
    })?;
    Ok(())
}

pub(crate) fn safe_walk(path: &Path, create: bool) -> Result<Vec<File>, GitError> {
    validate_path(path)?;
    walk_from(File::open("/").map_err(GitError::Spawn)?, path, create)
}
pub(crate) fn validate_path(path: &Path) -> Result<(), GitError> {
    if path.as_os_str().len() > atrium_protocol::limits::MAX_PATH_BYTES {
        return Err(GitError::Invalid("worktree path too large".into()));
    }
    if !path.is_absolute()
        || path.as_os_str().len() > atrium_protocol::limits::MAX_PATH_BYTES
        || path
            .as_os_str()
            .as_bytes()
            .split(|b| *b == b'/')
            .any(|c| c == b".." || c == b".")
    {
        return Err(refuse("unsafe worktree path"));
    }
    Ok(())
}

fn owner_and_mode_allowed(owner: u32, uid: u32, mode: u32) -> bool {
    (owner == 0 || owner == uid) && mode & 0o022 == 0
}

fn walk_from(start: File, path: &Path, create: bool) -> Result<Vec<File>, GitError> {
    let mut opened = vec![start];
    let uid = rustix::process::geteuid().as_raw();
    let root = opened[0].metadata().map_err(GitError::Spawn)?;
    if !owner_and_mode_allowed(root.uid(), uid, root.mode()) {
        return Err(refuse("unsafe root ancestor"));
    }
    for part in path.components() {
        let Component::Normal(name) = part else {
            continue;
        };
        let name = CString::new(name.as_bytes()).map_err(|_| refuse("NUL in path"))?;
        let parent = opened.last().expect("root");
        let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
        let mut fd = openat(parent, name.as_c_str(), flags, Mode::empty());
        if create && matches!(fd, Err(rustix::io::Errno::NOENT)) {
            mkdirat(parent, name.as_c_str(), Mode::RWXU)
                .map_err(|error| GitError::Spawn(error.into()))?;
            fd = openat(parent, name.as_c_str(), flags, Mode::empty());
        }
        let file = File::from(fd.map_err(|_| refuse("worktree ancestor is missing or unsafe"))?);
        let meta = file.metadata().map_err(GitError::Spawn)?;
        if !owner_and_mode_allowed(meta.uid(), uid, meta.mode()) {
            return Err(refuse("unsafe ancestor owner or permissions"));
        }
        opened.push(file);
    }
    Ok(opened)
}

impl Git {
    /// **W**. Hold the root lock until return; cancel and await asynchronous W calls, never drop them.
    pub fn create_leaf(&self, repo: &Repo, path: &Path) -> Result<(u64, u64), GitError> {
        self.create_leaf_at(repo, path, safe_walk)
    }
    fn create_leaf_at(
        &self,
        repo: &Repo,
        path: &Path,
        walk: impl Fn(&Path, bool) -> Result<Vec<File>, GitError>,
    ) -> Result<(u64, u64), GitError> {
        validate_path(path)?;
        self.leaf_location(repo, path)?;
        let parents = walk(path.parent().ok_or_else(|| refuse("missing parent"))?, true)?;
        create_leaf(
            parents.last().expect("parent"),
            path.file_name().ok_or_else(|| refuse("missing leaf"))?,
        )?;
        let opened = walk(path, false)?;
        let m = opened
            .last()
            .expect("leaf")
            .metadata()
            .map_err(GitError::Spawn)?;
        Ok((m.dev(), m.ino()))
    }
    /// **W**. Hold the root lock until return; cancel and await asynchronous W calls, never drop them.
    pub fn remove_empty_leaf(&self, path: &Path, leaf: (u64, u64)) -> Result<bool, GitError> {
        self.remove_empty_leaf_at(path, leaf, safe_walk)
    }
    fn remove_empty_leaf_at(
        &self,
        path: &Path,
        leaf: (u64, u64),
        walk: impl Fn(&Path, bool) -> Result<Vec<File>, GitError>,
    ) -> Result<bool, GitError> {
        let opened = match walk(path, false) {
            Ok(opened) => opened,
            Err(_) => return Ok(false),
        };
        if opened.len() < 2 {
            return Ok(false);
        }
        let m = opened
            .last()
            .expect("leaf")
            .metadata()
            .map_err(GitError::Spawn)?;
        if (m.dev(), m.ino()) != leaf || m.uid() != rustix::process::geteuid().as_raw() {
            return Ok(false);
        }
        let parent = &opened[opened.len() - 2];
        match rustix::fs::unlinkat(
            parent,
            path.file_name().ok_or_else(|| refuse("missing leaf"))?,
            rustix::fs::AtFlags::REMOVEDIR,
        ) {
            Ok(()) => Ok(true),
            Err(
                rustix::io::Errno::NOTEMPTY | rustix::io::Errno::EXIST | rustix::io::Errno::NOENT,
            ) => Ok(false),
            Err(e) => Err(GitError::Spawn(e.into())),
        }
    }
    fn leaf_location(&self, repo: &Repo, path: &Path) -> Result<(), GitError> {
        if path.starts_with(&repo.main)
            || path.starts_with(&repo.common_dir)
            || self
                .empty_hooks
                .parent()
                .is_some_and(|p| path.starts_with(p))
        {
            return Err(refuse(
                "worktree must be outside repository and Atrium data",
            ));
        }
        Ok(())
    }
    pub(crate) async fn add_worktree_impl(
        &self,
        ctx: &GitCtx,
        repo: &Repo,
        path: &Path,
        branch: &str,
    ) -> Result<WorktreeEntry, GitError> {
        self.add_worktree_at(ctx, repo, path, branch, safe_walk)
            .await
    }
    async fn add_worktree_at(
        &self,
        ctx: &GitCtx,
        repo: &Repo,
        path: &Path,
        branch: &str,
        walk: impl Fn(&Path, bool) -> Result<Vec<File>, GitError>,
    ) -> Result<WorktreeEntry, GitError> {
        self.check_branch(ctx, &repo.main, branch).await?;
        let reference = format!("refs/heads/{branch}");
        // Every commit in the worktree would move the branch it points to.
        self.refuse_symbolic(ctx, &repo.main, &reference).await?;
        self.branch_tip(ctx, &repo.main, branch)
            .await
            .map_err(|e| match e {
                GitError::Failed { .. } => refuse("worktree requires an existing local branch"),
                e => e,
            })?;
        if path.starts_with(&repo.main) || path.starts_with(&repo.common_dir) {
            return Err(refuse("worktree must be outside repository"));
        }
        if self
            .empty_hooks
            .parent()
            .is_some_and(|data_dir| path.starts_with(data_dir))
        {
            return Err(refuse("worktree must be outside Atrium data"));
        }
        let _leaf = walk(path, false)?;
        let metadata = _leaf
            .last()
            .expect("leaf")
            .metadata()
            .map_err(GitError::Spawn)?;
        if metadata.uid() != rustix::process::geteuid().as_raw()
            || std::fs::read_dir(path)
                .map_err(GitError::Spawn)?
                .next()
                .is_some()
        {
            return Err(refuse("worktree leaf must be owned and empty"));
        }
        if self
            .worktrees(ctx, repo)
            .await?
            .iter()
            .any(|w| w.path == path)
        {
            return Err(refuse(
                "worktree path already registered; prune stale registration manually",
            ));
        }
        // Unlike revision arguments, worktree's branch operand must be short:
        // a refs/heads/... operand explicitly creates a detached worktree.
        let mut argv = args(&["worktree", "add", "--no-guess-remote", "--"]);
        argv.push(path.into());
        argv.push(branch.into());
        let (_, result) = self
            .run_write(ctx, &repo.main, &argv, true, Default::default())
            .await?;
        let (git, cleanup) = self.cleaning(ctx);
        // The leaf was empty and not registered, so a complete worktree is
        // this call's, however git ended: it also passes on the status of a
        // failing post-checkout hook, which runs last.
        let complete = git.complete_worktree(&cleanup, repo, path, branch).await;
        if let Ok(Some(entry)) = complete {
            return Ok(entry);
        }
        result?;
        // Nothing cancels a look but the recorder's refusal.
        if let Err(refused @ GitError::Cancelled { .. }) = complete {
            return Err(cleaned(refused, false));
        }
        Err(GitError::Unknown("created worktree isn't complete".into()))
    }
    /// The registered worktree, if it is this repository's, on this branch,
    /// and its checkout was finished: git unlocks it then, and writes the index
    /// only after every file. The caller's `Repo` is compared directly, as a
    /// worktree doesn't always know the main checkout (`--separate-git-dir`).
    async fn complete_worktree(
        &self,
        ctx: &GitCtx,
        repo: &Repo,
        path: &Path,
        branch: &str,
    ) -> Result<Option<WorktreeEntry>, GitError> {
        let mut entries = self.worktrees(ctx, repo).await?.into_iter();
        let Some(entry) = entries.find(|w| w.path == path) else {
            return Ok(None);
        };
        let complete = !entry.locked
            && !entry.prunable
            && entry.branch.as_deref() == Some(branch)
            && self.common_dir(ctx, path).await? == repo.common_dir
            && self.branch(ctx, path).await?.as_deref() == Some(branch)
            && self.git_path(ctx, path, "index").await?.is_file();
        Ok(complete.then_some(entry))
    }
    pub(crate) async fn remove_worktree_impl(
        &self,
        ctx: &GitCtx,
        repo: &Repo,
        path: &Path,
        owned: OwnedTree<'_>,
        discard: bool,
    ) -> Result<(), GitError> {
        // Without git, and before it: nothing at the path is nothing to do.
        if !is_owned(repo, path, owned.ino, owned.mark)? {
            return Ok(());
        }
        let checks = async {
            let opened = safe_walk(path, false)?;
            let entry = self
                .worktrees(ctx, repo)
                .await?
                .into_iter()
                .find(|w| w.path == path)
                .ok_or_else(|| refuse("not a registered worktree"))?;
            if path == repo.main || entry.bare || entry.locked {
                return Err(refuse("not a removable linked worktree"));
            }
            if self.common_dir(ctx, path).await? != repo.common_dir {
                return Err(refuse("worktree registration mismatch"));
            }
            Ok(opened)
        };
        let _opened = checks.await.map_err(|e| cleaned(e, true))?;
        let mut argv = args(&["worktree", "remove"]);
        if discard {
            argv.push("--force".into());
        }
        argv.push("--".into());
        argv.push(path.into());
        // The folder can be replaced during all of the above, and while the
        // process is recorded.
        let (at, there, mark) = (repo.clone(), path.to_owned(), owned.mark.to_owned());
        let ino = owned.ino;
        let input = Input {
            check: Some(Box::new(move || {
                if is_owned(&at, &there, ino, &mark)? {
                    return Ok(());
                }
                Err(refuse("the worktree's folder is gone"))
            })),
            ..Input::default()
        };
        let error = match self.run_write(ctx, &repo.main, &argv, false, input).await {
            Ok((End::Zero, _)) | Ok((_, Ok(_))) => return Ok(()),
            Ok((_, Err(error))) | Err(error) => error,
        };
        // Gone by now, by git or somebody else: then this step is done. Not if a
        // git may still be at work there.
        if !matches!(error, GitError::Unknown(_))
            && matches!(is_owned(repo, path, owned.ino, owned.mark), Ok(false))
        {
            return Ok(());
        }
        Err(error)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;
    mod support {
        pub fn executable(path: &std::path::Path, body: &str) {
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent).unwrap();
            }
            let source = path.with_extension("source");
            std::fs::write(&source, body).unwrap();
            assert!(
                std::process::Command::new("install")
                    .args(["-m", "700"])
                    .args([&source, path])
                    .status()
                    .unwrap()
                    .success()
            );
            std::fs::remove_file(source).unwrap();
        }
    }
    struct Recorder;
    impl atrium_host::supervise::ProcessRecorder for Recorder {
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
            Box::pin(async {})
        }
        fn unverified(
            &self,
            _: atrium_host::supervise::ProcessId,
            message: &str,
        ) -> atrium_host::BoxFuture<'_, ()> {
            let message = message.to_owned();
            Box::pin(async move { panic!("unverified: {message}") })
        }
    }
    struct Fixture {
        _dir: tempfile::TempDir,
        base: std::path::PathBuf,
        repo: Repo,
        git: Git,
        ctx: GitCtx,
    }
    impl Fixture {
        fn new() -> Self {
            let dir = tempfile::tempdir().unwrap();
            let base = std::fs::canonicalize(dir.path()).unwrap();
            let root = base.join("repo");
            std::fs::create_dir(&root).unwrap();
            std::fs::create_dir(base.join("data")).unwrap();
            let empty_hooks = base.join("data/empty-hooks");
            std::fs::create_dir(&empty_hooks).unwrap();
            let empty_template = base.join("data/empty-template");
            std::fs::create_dir_all(empty_template.join("hooks")).unwrap();
            std::fs::create_dir_all(empty_template.join("info")).unwrap();
            let env = vec![
                ("GIT_CONFIG_GLOBAL".into(), "/dev/null".into()),
                ("GIT_CONFIG_NOSYSTEM".into(), "1".into()),
                ("GIT_TEMPLATE_DIR".into(), empty_template.into_os_string()),
                ("HOME".into(), base.clone().into_os_string()),
                ("GIT_AUTHOR_NAME".into(), "Test".into()),
                ("GIT_AUTHOR_EMAIL".into(), "test@example.invalid".into()),
                ("GIT_COMMITTER_NAME".into(), "Test".into()),
                ("GIT_COMMITTER_EMAIL".into(), "test@example.invalid".into()),
            ];
            let git = Git::new(None, env, empty_hooks, std::sync::Arc::new(Recorder));
            let ctx = GitCtx {
                owner: atrium_host::supervise::ProcessOwner::Git {
                    op: None,
                    root: None,
                    worktree: None,
                    path: root.clone(),
                },
                deadline: std::time::Instant::now() + std::time::Duration::from_secs(120),
                cancel: Default::default(),
            };
            Self {
                repo: Repo {
                    main: root.clone(),
                    common_dir: root.join(".git"),
                },
                _dir: dir,
                base,
                git,
                ctx,
            }
        }
        async fn command(&self, argv: &[&str]) {
            self.git
                .run(&self.ctx, &self.repo.main, &args(argv), false, None, &[])
                .await
                .unwrap();
        }
        async fn initialize(&self) {
            self.command(&["init", "-q", "-b", "main"]).await;
            self.command(&["commit", "--allow-empty", "-qm", "initial"])
                .await;
            self.command(&["branch", "worker"]).await;
        }
        // Inject only the starting descriptor, so the very same ancestor walk
        // and operation checks run even when the sandbox remaps /'s ownership.
        fn walk(&self, path: &Path, create: bool) -> Result<Vec<File>, GitError> {
            walk_from(
                File::open(&self.base).unwrap(),
                path.strip_prefix(&self.base).unwrap(),
                create,
            )
        }
    }
    #[test]
    fn leaf_removal_and_location_are_enforced() {
        let f = Fixture::new();
        let leaf = f.base.join("leaf");
        let id = f
            .git
            .create_leaf_at(&f.repo, &leaf, |p, c| f.walk(p, c))
            .unwrap();
        assert!(matches!(
            f.git.create_leaf_at(&f.repo, &leaf, |p, c| f.walk(p, c)),
            Err(GitError::Precondition(_))
        ));
        assert!(
            f.git
                .remove_empty_leaf_at(&leaf, id, |p, c| f.walk(p, c))
                .unwrap()
        );
        assert!(!leaf.exists());
        for forbidden in [
            f.repo.main.join("inside"),
            f.repo.common_dir.join("inside"),
            f.base.join("data/inside"),
        ] {
            assert!(matches!(
                f.git
                    .create_leaf_at(&f.repo, &forbidden, |p, c| f.walk(p, c)),
                Err(GitError::Precondition(_))
            ));
            assert!(!forbidden.exists());
        }
    }
    #[tokio::test]
    async fn worktree_requires_empty_leaf_and_safe_ancestors() {
        let f = Fixture::new();
        f.initialize().await;
        let parent = f.base.join("parent");
        let leaf = parent.join("leaf");
        f.git
            .create_leaf_at(&f.repo, &leaf, |p, c| f.walk(p, c))
            .unwrap();
        std::fs::write(leaf.join("foreign"), "foreign").unwrap();
        assert!(
            matches!(f.git.add_worktree_at(&f.ctx, &f.repo, &leaf, "worker", |p,c| f.walk(p,c)).await, Err(GitError::Precondition(s)) if s.contains("empty"))
        );
        std::fs::remove_file(leaf.join("foreign")).unwrap();
        std::fs::set_permissions(&parent, std::fs::Permissions::from_mode(0o770)).unwrap();
        assert!(
            matches!(f.git.add_worktree_at(&f.ctx, &f.repo, &leaf, "worker", |p,c| f.walk(p,c)).await, Err(GitError::Precondition(s)) if s.contains("ancestor"))
        );
        std::fs::set_permissions(&parent, std::fs::Permissions::from_mode(0o700)).unwrap();
        let entry = f
            .git
            .add_worktree_at(&f.ctx, &f.repo, &leaf, "worker", |p, c| f.walk(p, c))
            .await
            .unwrap();
        assert!(!entry.locked && !entry.prunable);
    }
    #[tokio::test]
    async fn stale_registration_is_refused_before_git_runs() {
        let f = Fixture::new();
        f.initialize().await;
        let leaf = f.base.join("leaf");
        f.git
            .create_leaf_at(&f.repo, &leaf, |p, c| f.walk(p, c))
            .unwrap();
        f.git
            .add_worktree_at(&f.ctx, &f.repo, &leaf, "worker", |p, c| f.walk(p, c))
            .await
            .unwrap();
        std::fs::remove_dir_all(&leaf).unwrap();
        f.git
            .create_leaf_at(&f.repo, &leaf, |p, c| f.walk(p, c))
            .unwrap();
        assert!(
            matches!(f.git.add_worktree_at(&f.ctx, &f.repo, &leaf, "worker", |p,c| f.walk(p,c)).await, Err(GitError::Precondition(s)) if s.contains("prune"))
        );
        assert!(!leaf.join(".git").exists());
    }
    #[tokio::test]
    async fn killed_checkout_is_not_a_complete_worktree() {
        let f = Fixture::new();
        f.initialize().await;
        std::fs::write(f.repo.main.join(".gitattributes"), "m* filter=kill\n").unwrap();
        std::fs::write(f.repo.main.join("missing"), "content").unwrap();
        f.command(&["add", "."]).await;
        f.command(&["commit", "-qm", "filtered"]).await;
        f.command(&["branch", "-f", "worker", "HEAD"]).await;
        f.command(&["config", "filter.kill.smudge", "kill -KILL 0"])
            .await;
        let leaf = f.base.join("leaf");
        f.git
            .create_leaf_at(&f.repo, &leaf, |p, c| f.walk(p, c))
            .unwrap();
        assert!(
            f.git
                .add_worktree_at(&f.ctx, &f.repo, &leaf, "worker", |p, c| f.walk(p, c))
                .await
                .is_err()
        );
    }
    /// Git LFS's hook without `git-lfs`: git passes its status on, after the
    /// worktree is complete. A checkout that failed isn't that.
    #[tokio::test]
    async fn a_failing_post_checkout_hook_leaves_a_worktree_but_a_failed_checkout_does_not() {
        for complete in [true, false] {
            let f = Fixture::new();
            f.initialize().await;
            std::fs::write(f.repo.main.join(".gitattributes"), "*.bin filter=lfs\n").unwrap();
            std::fs::write(f.repo.main.join("a.bin"), "content").unwrap();
            f.command(&["add", "."]).await;
            f.command(&["commit", "-qm", "files"]).await;
            f.command(&["branch", "-f", "worker", "HEAD"]).await;
            if complete {
                support::executable(
                    &f.repo.main.join(".git/hooks/post-checkout"),
                    "#!/bin/sh\necho 'git-lfs was not found' >&2\nexit 2\n",
                );
            } else {
                f.command(&["config", "filter.lfs.smudge", "false"]).await;
                f.command(&["config", "filter.lfs.required", "true"]).await;
            }
            let leaf = f.base.join("leaf");
            f.git
                .create_leaf_at(&f.repo, &leaf, |p, c| f.walk(p, c))
                .unwrap();
            let result = f
                .git
                .add_worktree_at(&f.ctx, &f.repo, &leaf, "worker", |p, c| f.walk(p, c))
                .await;
            if complete {
                assert_eq!(result.unwrap().branch.as_deref(), Some("worker"));
                assert!(leaf.join("a.bin").exists());
            } else {
                assert!(matches!(result, Err(GitError::Failed { .. })), "{result:?}");
            }
        }
    }
    /// The entry of a checkout that was killed while git removed it again can
    /// look complete; its index was never written.
    #[tokio::test]
    async fn a_worktree_without_an_index_is_not_complete() {
        let f = Fixture::new();
        f.initialize().await;
        let leaf = f.base.join("leaf");
        f.git
            .create_leaf_at(&f.repo, &leaf, |p, c| f.walk(p, c))
            .unwrap();
        support::executable(
            &f.repo.main.join(".git/hooks/post-checkout"),
            "#!/bin/sh\nrm \"$(git rev-parse --git-path index)\"\nkill -KILL $PPID\n",
        );
        let result = f
            .git
            .add_worktree_at(&f.ctx, &f.repo, &leaf, "worker", |p, c| f.walk(p, c))
            .await;
        assert!(result.is_err(), "{result:?}");
    }
    #[tokio::test]
    async fn worktree_hook_keeps_normal_git_environment() {
        let f = Fixture::new();
        f.initialize().await;
        let locale = f.base.join("locale");
        let controls = f.base.join("controls");
        support::executable(
            &f.repo.main.join(".git/hooks/post-checkout"),
            &format!(
                "#!/bin/sh\nprintf '%s' \"$LC_ALL\" > '{}'\nprintf '%s' \"$GIT_LITERAL_PATHSPECS$GIT_OPTIONAL_LOCKS\" > '{}'\ntest -z \"$GIT_LITERAL_PATHSPECS$GIT_OPTIONAL_LOCKS\"\n",
                locale.display(),
                controls.display()
            ),
        );
        let leaf = f.base.join("leaf");
        f.git
            .create_leaf_at(&f.repo, &leaf, |p, c| f.walk(p, c))
            .unwrap();
        f.git
            .add_worktree_at(&f.ctx, &f.repo, &leaf, "worker", |p, c| f.walk(p, c))
            .await
            .unwrap();
        assert!(std::fs::read(controls).unwrap().is_empty());
        assert_eq!(
            std::fs::read(locale).unwrap(),
            std::env::var_os("LC_ALL").unwrap_or_default().as_bytes()
        );
    }
    #[test]
    fn nofollow_walk_creates_private_directories_and_refuses_symlinks() {
        let dir = tempfile::tempdir().unwrap();
        walk_from(File::open(dir.path()).unwrap(), Path::new("one/two"), true).unwrap();
        assert_eq!(
            std::fs::metadata(dir.path().join("one/two"))
                .unwrap()
                .mode()
                & 0o777,
            0o700
        );
        std::os::unix::fs::symlink("one", dir.path().join("link")).unwrap();
        assert!(
            walk_from(
                File::open(dir.path()).unwrap(),
                Path::new("link/two"),
                false
            )
            .is_err()
        );
        std::fs::set_permissions(
            dir.path().join("one"),
            std::fs::Permissions::from_mode(0o770),
        )
        .unwrap();
        assert!(walk_from(File::open(dir.path()).unwrap(), Path::new("one/two"), false).is_err());
    }
    #[test]
    fn foreign_owner_and_writable_modes_are_refused() {
        assert!(owner_and_mode_allowed(0, 1000, 0o755));
        assert!(owner_and_mode_allowed(1000, 1000, 0o700));
        assert!(!owner_and_mode_allowed(1001, 1000, 0o700));
        for mode in [0o777, 0o775, 0o702] {
            assert!(!owner_and_mode_allowed(1000, 1000, mode));
        }
    }
}
