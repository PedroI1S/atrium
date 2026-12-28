//! The mark that says Atrium made a worktree (S7): a file with its id in git's
//! own folder for exactly this checkout, which goes when git removes the
//! worktree. All of it is read and written without git, and no link is followed
//! in any part of the way.

use crate::{
    Git, GitError, OwnedTree, Repo,
    repository::shown,
    worktree::{refuse, validate_path},
};
use atrium_protocol::limits::MAX_PATH_BYTES;
use rustix::{
    fs::{AtFlags, FileType, Mode, OFlags, RenameFlags, openat, statat},
    io::Errno,
};
use std::{
    ffi::OsStr,
    fs::File,
    io::{Read, Write},
    os::unix::{ffi::OsStrExt, fs::MetadataExt},
    path::{Component, Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};

const MARK: &str = "atrium";
/// Of an id, which is far shorter.
const MAX_MARK_BYTES: usize = 256;
/// `.git` and `gitdir` hold one path, `.git` after `gitdir: `.
const MAX_LINK_BYTES: usize = 4 * MAX_PATH_BYTES;

pub(crate) fn check_mark(mark: &str) -> Result<(), GitError> {
    if mark.is_empty() || mark.len() > MAX_MARK_BYTES || !mark.bytes().all(|b| b.is_ascii_graphic())
    {
        return Err(GitError::Invalid("invalid mark".into()));
    }
    Ok(())
}

enum Unopened {
    /// Nothing has this path, and nothing on the way leaves that open.
    Nothing,
    Unclear(String),
}

/// Opens a folder part by part, and never through a link. So the path without
/// its `..` (`plain`) names the same folder.
fn walk(from: &File, path: &Path) -> Result<File, Unopened> {
    let unclear = |error: std::io::Error| Unopened::Unclear(error.to_string());
    let mut folder = from.try_clone().map_err(unclear)?;
    let mut parts = path.components().peekable();
    while let Some(part) = parts.next() {
        let name = match part {
            Component::RootDir => {
                folder = File::open("/").map_err(unclear)?;
                continue;
            }
            Component::Prefix(_) | Component::CurDir => continue,
            Component::ParentDir => OsStr::new(".."),
            Component::Normal(name) => name,
        };
        let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
        let error = match openat(&folder, name, flags, Mode::empty()) {
            Ok(opened) => {
                folder = opened.into();
                continue;
            }
            Err(Errno::NOENT) => return Err(Unopened::Nothing),
            Err(error) => error,
        };
        let shown = shown(name.as_bytes());
        let kind = statat(&folder, name, AtFlags::SYMLINK_NOFOLLOW)
            .map(|stat| FileType::from_raw_mode(stat.st_mode));
        return Err(match kind {
            Ok(FileType::Symlink) => Unopened::Unclear(format!("{shown} is a link")),
            // Nothing can be inside something that isn't a folder.
            Ok(kind) if kind != FileType::Directory && parts.peek().is_some() => Unopened::Nothing,
            Ok(kind) if kind != FileType::Directory => {
                Unopened::Unclear(format!("{shown} isn't a folder"))
            }
            _ => Unopened::Unclear(format!("{shown}: {}", std::io::Error::from(error))),
        });
    }
    Ok(folder)
}
/// The path without `.` and `..`, by its text alone.
fn plain(path: &Path) -> PathBuf {
    let mut plain = PathBuf::new();
    for part in path.components() {
        match part {
            Component::CurDir => (),
            Component::ParentDir => {
                plain.pop();
            }
            part => plain.push(part),
        }
    }
    plain
}

/// A regular file of at most `limit` bytes. `None` if there is none.
fn read_file(folder: &File, name: &str, limit: usize) -> Result<Option<Vec<u8>>, String> {
    // Without waiting for the other end of a pipe.
    let flags = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC;
    let file: File = match openat(folder, name, flags, Mode::empty()) {
        Ok(file) => file.into(),
        Err(Errno::NOENT) => return Ok(None),
        Err(Errno::LOOP) => return Err(format!("its `{name}` is a link")),
        Err(error) => return Err(format!("its `{name}` can't be read: {error}")),
    };
    let failed = |error: std::io::Error| format!("its `{name}` can't be read: {error}");
    if !file.metadata().map_err(failed)?.is_file() {
        return Err(format!("its `{name}` isn't a file"));
    }
    let mut content = Vec::new();
    file.take(limit as u64 + 1)
        .read_to_end(&mut content)
        .map_err(failed)?;
    if content.len() > limit {
        return Err(format!("its `{name}` is too large"));
    }
    Ok(Some(content))
}
/// The path in `.git` or `gitdir`, as git reads it.
fn read_link(folder: &File, name: &str, prefix: &[u8]) -> Result<PathBuf, String> {
    let content =
        read_file(folder, name, MAX_LINK_BYTES)?.ok_or_else(|| format!("it has no `{name}`"))?;
    let end = content
        .iter()
        .rposition(|b| !matches!(b, b'\n' | b'\r'))
        .map_or(0, |last| last + 1);
    match content[..end].strip_prefix(prefix) {
        Some(path) if !path.is_empty() => Ok(Path::new(OsStr::from_bytes(path)).into()),
        _ => Err(format!("its `{name}` names no folder")),
    }
}

/// A linked worktree and git's folder for it, each of which names the other.
struct Linked {
    ino: u64,
    admin: File,
}
/// `None` if nothing is at `path`.
fn linked(repo: &Repo, path: &Path) -> Result<Option<Linked>, GitError> {
    validate_path(path)?;
    let at = shown(path.as_os_str().as_bytes());
    let root = File::open("/").map_err(GitError::Spawn)?;
    let folder = match walk(&root, path) {
        Ok(folder) => folder,
        Err(Unopened::Nothing) => return Ok(None),
        Err(Unopened::Unclear(why)) => {
            return Err(refuse(&format!(
                "can't tell what is at {at}, so it was left alone: {why}"
            )));
        }
    };
    let admin = admin_of(repo, path, &folder).map_err(|why| {
        refuse(&format!(
            "{at} isn't a worktree of this repository as git made it: {why}"
        ))
    })?;
    let ino = folder.metadata().map_err(GitError::Spawn)?.ino();
    Ok(Some(Linked { ino, admin }))
}
fn admin_of(repo: &Repo, path: &Path, folder: &File) -> Result<File, String> {
    let opened = |name: &str, result| match result {
        Ok(folder) => Ok(folder),
        Err(Unopened::Nothing) => Err(format!("its `{name}` names a folder that is gone")),
        Err(Unopened::Unclear(why)) => Err(format!("on the way that its `{name}` names, {why}")),
    };
    let target = read_link(folder, ".git", b"gitdir: ")?;
    let admin = opened(".git", walk(folder, &target))?;
    let admin_path = plain(&path.join(target));
    if admin_path.parent() != Some(&repo.common_dir.join("worktrees")) {
        return Err("its `.git` names another repository's folder".into());
    }
    let back = read_link(&admin, "gitdir", b"")?;
    let parent = back.parent().unwrap_or(Path::new(""));
    opened("gitdir", walk(&admin, parent))?;
    if plain(&admin_path.join(back)) != path.join(".git") {
        return Err("git's folder for it belongs to a worktree at another path".into());
    }
    Ok(admin)
}

impl Linked {
    /// `None` if there is no mark at all.
    fn mark(&self) -> Result<Option<Vec<u8>>, GitError> {
        read_file(&self.admin, MARK, MAX_MARK_BYTES).map_err(|why| {
            refuse(&format!(
                "can't tell whether Atrium made this worktree: in git's folder for it, {why}"
            ))
        })
    }
    fn write_mark(&self, mark: &str) -> std::io::Result<()> {
        static WRITTEN: AtomicU64 = AtomicU64::new(0);
        let flags =
            OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC;
        // One that a crash left is never written to again. It goes with the
        // folder.
        let (name, mut file) = loop {
            let n = WRITTEN.fetch_add(1, Ordering::Relaxed);
            let name = format!("{MARK}.{}.{n}", std::process::id());
            match openat(&self.admin, name.as_str(), flags, Mode::RUSR | Mode::WUSR) {
                Ok(file) => break (name, File::from(file)),
                Err(Errno::EXIST) => (),
                Err(error) => return Err(error.into()),
            }
        };
        let written = file
            .write_all(mark.as_bytes())
            // macOS has file systems without the stronger flush.
            .and_then(|()| file.sync_all().or_else(|_| Ok(rustix::fs::fsync(&file)?)))
            .and_then(|()| Ok(publish(&self.admin, &name)?));
        // After a rename there is nothing left to remove.
        let _ = rustix::fs::unlinkat(&self.admin, name.as_str(), AtFlags::empty());
        written?;
        // If this is lost in a crash, recovery finds no mark, and not a wrong one.
        let _ = rustix::fs::fsync(&self.admin);
        Ok(())
    }
}
/// Gives a complete file its name, unless something has it. Each of the two ways
/// is missing on some file systems.
fn publish(folder: &File, name: &str) -> rustix::io::Result<()> {
    // Two of these are the same number on Linux.
    let missing = [Errno::INVAL, Errno::NOSYS, Errno::NOTSUP, Errno::OPNOTSUPP];
    match rustix::fs::renameat_with(folder, name, folder, MARK, RenameFlags::NOREPLACE) {
        Err(error) if missing.contains(&error) => {
            rustix::fs::linkat(folder, name, folder, MARK, AtFlags::empty())
        }
        result => result,
    }
}

/// Whether the folder at `path` is the one that Atrium made. `false` if nothing
/// is there.
pub(crate) fn is_owned(repo: &Repo, path: &Path, ino: u64, mark: &str) -> Result<bool, GitError> {
    match verify(repo, path, mark)? {
        None => Ok(false),
        Some(now) if now == ino => Ok(true),
        Some(_) => Err(another_folder(path)),
    }
}
fn verify(repo: &Repo, path: &Path, mark: &str) -> Result<Option<u64>, GitError> {
    check_mark(mark)?;
    let Some(linked) = linked(repo, path)? else {
        return Ok(None);
    };
    match linked.mark()? {
        Some(found) if found == mark.as_bytes() => Ok(Some(linked.ino)),
        found => Err(refuse(&format!(
            "{} isn't the worktree that Atrium made there: it has {} mark",
            shown(path.as_os_str().as_bytes()),
            if found.is_some() { "another" } else { "no" }
        ))),
    }
}
fn another_folder(path: &Path) -> GitError {
    refuse(&format!(
        "the folder at {} isn't the one that Atrium made there",
        shown(path.as_os_str().as_bytes())
    ))
}

impl Git {
    /// **W**, automatic-safe (no git). S7. Marks a complete worktree as the one
    /// that Atrium made. Ok if it has this mark already; `Precondition` if it
    /// has another one, the folder has another inode, or git's folder for it
    /// has no `index` yet (the checkout isn't finished).
    pub fn mark_worktree(
        &self,
        repo: &Repo,
        path: &Path,
        owned: OwnedTree<'_>,
    ) -> Result<(), GitError> {
        check_mark(owned.mark)?;
        let at = shown(path.as_os_str().as_bytes());
        let linked =
            linked(repo, path)?.ok_or_else(|| refuse(&format!("there is no worktree at {at}")))?;
        if linked.ino != owned.ino {
            return Err(another_folder(path));
        }
        match linked.mark()? {
            Some(found) if found == owned.mark.as_bytes() => return Ok(()),
            Some(_) => return Err(refuse(&format!("{at} already has another mark"))),
            None => (),
        }
        let finished = statat(&linked.admin, "index", AtFlags::SYMLINK_NOFOLLOW)
            .is_ok_and(|stat| FileType::from_raw_mode(stat.st_mode) == FileType::RegularFile);
        if !finished {
            return Err(refuse(&format!("the checkout at {at} isn't finished")));
        }
        linked.write_mark(owned.mark).map_err(|error| {
            if error.kind() == std::io::ErrorKind::AlreadyExists {
                refuse(&format!("{at} already has another mark"))
            } else {
                GitError::Spawn(error)
            }
        })
    }

    /// Automatic-safe (no git). S7. The inode of the folder at `path` if that is
    /// the worktree with this mark. `None`: nothing is at `path`, and no link or
    /// unreadable folder on the way leaves that open. Otherwise `Precondition`,
    /// and why.
    pub fn verify_worktree(
        &self,
        repo: &Repo,
        path: &Path,
        mark: &str,
    ) -> Result<Option<u64>, GitError> {
        verify(repo, path, mark)
    }
}
