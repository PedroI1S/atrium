use crate::{Git, GitCtx, GitError, Repo, WorktreeEntry, runner::args};
use std::{
    ffi::CString,
    fs::File,
    os::{
        fd::{AsRawFd, FromRawFd},
        unix::{ffi::OsStrExt, fs::MetadataExt},
    },
    path::{Component, Path},
};

fn refuse(message: &str) -> GitError {
    GitError::Precondition(message.into())
}

#[allow(unsafe_code)]
fn create_leaf(parent: &File, name: &std::ffi::OsStr) -> Result<(), GitError> {
    let name = CString::new(name.as_bytes()).map_err(|_| refuse("NUL in leaf"))?;
    // SAFETY: the parent is held open and the NUL-terminated name is a single
    // leaf component. mkdirat exclusively creates it and never follows links.
    if unsafe { libc::mkdirat(parent.as_raw_fd(), name.as_ptr(), 0o700) } != 0 {
        return Err(GitError::Spawn(std::io::Error::last_os_error()));
    }
    Ok(())
}

#[allow(unsafe_code)]
pub(crate) fn safe_walk(path: &Path, create: bool) -> Result<Vec<File>, GitError> {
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
    walk_from(File::open("/").map_err(GitError::Spawn)?, path, create)
}

fn owner_and_mode_allowed(owner: u32, uid: u32, mode: u32) -> bool {
    (owner == 0 || owner == uid) && mode & 0o022 == 0
}

#[allow(unsafe_code)]
fn walk_from(start: File, path: &Path, create: bool) -> Result<Vec<File>, GitError> {
    let mut opened = vec![start];
    // SAFETY: geteuid has no preconditions.
    let uid = unsafe { libc::geteuid() };
    let root = opened[0].metadata().map_err(GitError::Spawn)?;
    if !owner_and_mode_allowed(root.uid(), uid, root.mode()) {
        return Err(refuse("unsafe root ancestor"));
    }
    for part in path.components() {
        let Component::Normal(name) = part else {
            continue;
        };
        let name = CString::new(name.as_bytes()).map_err(|_| refuse("NUL in path"))?;
        let parent = opened.last().expect("root").as_raw_fd();
        // SAFETY: parent is held open; name is a NUL-terminated single component.
        let mut fd = unsafe {
            libc::openat(
                parent,
                name.as_ptr(),
                libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
            )
        };
        if fd < 0
            && create
            && std::io::Error::last_os_error().kind() == std::io::ErrorKind::NotFound
        {
            // SAFETY: same held directory and single component, no symlink traversal.
            if unsafe { libc::mkdirat(parent, name.as_ptr(), 0o700) } != 0 {
                return Err(GitError::Spawn(std::io::Error::last_os_error()));
            }
            // SAFETY: as above; O_NOFOLLOW refuses a raced replacement.
            fd = unsafe {
                libc::openat(
                    parent,
                    name.as_ptr(),
                    libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
                )
            };
        }
        if fd < 0 {
            return Err(refuse("worktree ancestor is missing or unsafe"));
        }
        // SAFETY: successful openat returned an owned descriptor.
        let file = unsafe { File::from_raw_fd(fd) };
        let meta = file.metadata().map_err(GitError::Spawn)?;
        if !owner_and_mode_allowed(meta.uid(), uid, meta.mode()) {
            return Err(refuse("unsafe ancestor owner or permissions"));
        }
        opened.push(file);
    }
    Ok(opened)
}

impl Git {
    pub(crate) async fn add_worktree_impl(
        &self,
        ctx: &GitCtx,
        repo: &Repo,
        path: &Path,
        branch: &str,
    ) -> Result<WorktreeEntry, GitError> {
        self.check_branch(ctx, &repo.main, branch).await?;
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
        if std::fs::symlink_metadata(path).is_ok() {
            return Err(refuse("worktree leaf already exists"));
        }
        let parents = safe_walk(path.parent().ok_or_else(|| refuse("missing parent"))?, true)?;
        create_leaf(
            parents.last().expect("parent"),
            path.file_name().ok_or_else(|| refuse("missing leaf"))?,
        )?;
        let _leaf = safe_walk(path, false)?;
        let mut argv = args(&["worktree", "add", "--"]);
        argv.push(path.into());
        argv.push(branch.into());
        self.run(ctx, &repo.main, &argv, true, None, &[]).await?;
        self.worktrees(ctx, repo)
            .await?
            .into_iter()
            .find(|w| w.path == path)
            .ok_or_else(|| refuse("created worktree not registered"))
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
