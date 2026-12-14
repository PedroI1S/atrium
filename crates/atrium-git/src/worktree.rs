use crate::{Git, GitCtx, GitError, Repo, WorktreeEntry, runner::args};
use rustix::fs::{Mode, OFlags, mkdirat, openat};
use std::{
    ffi::CString,
    fs::File,
    os::unix::{ffi::OsStrExt, fs::MetadataExt},
    path::{Component, Path},
};

fn refuse(message: &str) -> GitError {
    GitError::Precondition(message.into())
}

fn create_leaf(parent: &File, name: &std::ffi::OsStr) -> Result<(), GitError> {
    let name = CString::new(name.as_bytes()).map_err(|_| refuse("NUL in leaf"))?;
    mkdirat(parent, name.as_c_str(), Mode::RWXU).map_err(|error| GitError::Spawn(error.into()))?;
    Ok(())
}

pub(crate) fn safe_walk(path: &Path, create: bool) -> Result<Vec<File>, GitError> {
    validate_path(path)?;
    walk_from(File::open("/").map_err(GitError::Spawn)?, path, create)
}
fn validate_path(path: &Path) -> Result<(), GitError> {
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
    pub fn create_leaf(&self, repo: &Repo, path: &Path) -> Result<(u64, u64), GitError> {
        validate_path(path)?;
        self.leaf_location(repo, path)?;
        let parents = safe_walk(path.parent().ok_or_else(|| refuse("missing parent"))?, true)?;
        create_leaf(
            parents.last().expect("parent"),
            path.file_name().ok_or_else(|| refuse("missing leaf"))?,
        )?;
        let opened = safe_walk(path, false)?;
        let m = opened
            .last()
            .expect("leaf")
            .metadata()
            .map_err(GitError::Spawn)?;
        Ok((m.dev(), m.ino()))
    }
    pub fn remove_empty_leaf(&self, path: &Path, leaf: (u64, u64)) -> Result<bool, GitError> {
        let opened = match safe_walk(path, false) {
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
        self.check_branch(ctx, &repo.main, branch).await?;
        let reference = format!("refs/heads/{branch}");
        self.resolve_at(ctx, &repo.main, &reference)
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
        let _leaf = safe_walk(path, false)?;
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
        // Unlike revision arguments, worktree's branch operand must be short:
        // a refs/heads/... operand explicitly creates a detached worktree.
        let mut argv = args(&["worktree", "add", "--no-guess-remote", "--"]);
        argv.push(path.into());
        argv.push(branch.into());
        let result = self.run(ctx, &repo.main, &argv, true, None, &[]).await;
        let cleanup = crate::commit::cleanup_ctx(ctx);
        let entry = self
            .worktrees(&cleanup, repo)
            .await?
            .into_iter()
            .find(|w| w.path == path && w.branch.as_deref() == Some(branch));
        if let Some(entry) = entry {
            return Ok(entry);
        }
        result?;
        Err(refuse(
            "created worktree not registered on requested branch",
        ))
    }
    pub(crate) async fn remove_worktree_impl(
        &self,
        ctx: &GitCtx,
        repo: &Repo,
        path: &Path,
        discard: bool,
    ) -> Result<(), GitError> {
        let _opened = safe_walk(path, false)?;
        let entry = self
            .worktrees(ctx, repo)
            .await?
            .into_iter()
            .find(|w| w.path == path)
            .ok_or_else(|| refuse("not a registered worktree"))?;
        if path == repo.main || entry.bare || entry.locked {
            return Err(refuse("not a removable linked worktree"));
        }
        let info = self.discover(ctx, path).await?;
        if info.is_main || info.repo.common_dir != repo.common_dir {
            return Err(refuse("worktree registration mismatch"));
        }
        let mut argv = args(&["worktree", "remove"]);
        if discard {
            argv.push("--force".into());
        }
        argv.push("--".into());
        argv.push(path.into());
        self.run(ctx, &repo.main, &argv, false, None, &[]).await?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;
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
