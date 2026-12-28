//! The daemon's own folders, walked one name at a time from an open folder.
//! A link anywhere below the first folder is an error, never followed.
use std::ffi::{OsStr, OsString};
use std::fs::{File, Metadata};
use std::io;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::path::{Component, Path};

use rustix::fs::{AtFlags, Dir, Mode, OFlags, openat, unlinkat};
use rustix::io::Errno;

const LINKLESS: OFlags = OFlags::DIRECTORY
    .union(OFlags::NOFOLLOW)
    .union(OFlags::CLOEXEC);

const FOLDER: OFlags = LINKLESS.union(OFlags::RDONLY);

/// Opens a folder only to go on from it. As when a path is used, that asks for
/// the permission to enter the folder, not to list it.
#[cfg(target_os = "linux")]
const ENTER: OFlags = LINKLESS.union(OFlags::PATH);
#[cfg(target_os = "macos")]
const ENTER: OFlags = LINKLESS.union(OFlags::from_bits_retain(libc::O_SEARCH as _));

/// `path` itself must not be a link. Links before it are followed.
pub(super) fn folder(path: &Path) -> io::Result<File> {
    Ok(rustix::fs::open(path, FOLDER, Mode::empty())?.into())
}

/// The folder at an absolute path, with no link anywhere on the way. Only the
/// folder itself has to be readable.
pub(crate) fn folder_at(path: &Path) -> io::Result<File> {
    let mut parts = path.components();
    if parts.next() != Some(Component::RootDir) {
        return Err(io::Error::other("not an absolute path"));
    }
    let mut parts = parts.peekable();
    let flags = |last| if last { FOLDER } else { ENTER };
    let mut folder = rustix::fs::open("/", flags(parts.peek().is_none()), Mode::empty())?;
    while let Some(part) = parts.next() {
        let Component::Normal(name) = part else {
            return Err(io::Error::other("not a plain path"));
        };
        folder = openat(&folder, name, flags(parts.peek().is_none()), Mode::empty())?;
    }
    Ok(folder.into())
}

pub(super) fn folder_in(parent: &File, name: impl AsRef<OsStr>) -> io::Result<File> {
    Ok(openat(parent, name.as_ref(), FOLDER, Mode::empty())?.into())
}

/// A regular file of this user.
pub(super) fn file_in(parent: &File, name: &str) -> io::Result<(File, Metadata)> {
    let flags =
        OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::NOCTTY | OFlags::CLOEXEC;
    let file = File::from(openat(parent, name, flags, Mode::empty())?);
    let found = file.metadata()?;
    if !found.is_file() || !mine(&found) {
        return Err(io::Error::other("not a file of the daemon's own"));
    }
    Ok((file, found))
}

fn mine(found: &Metadata) -> bool {
    found.uid() == rustix::process::geteuid().as_raw()
}

/// As the runner asks of the folders it uses: nobody else can change it.
pub(super) fn private(folder: &File) -> io::Result<()> {
    let found = folder.metadata()?;
    if mine(&found) && found.mode() & 0o022 == 0 {
        Ok(())
    } else {
        Err(io::Error::other("a folder that others can change"))
    }
}

pub(super) fn names(folder: &File) -> io::Result<Vec<OsString>> {
    let mut names = Vec::new();
    for entry in Dir::read_from(folder)? {
        let entry = entry?;
        let name = OsStr::from_bytes(entry.file_name().to_bytes());
        if name != "." && name != ".." {
            names.push(name.to_owned());
        }
    }
    Ok(names)
}

/// Removes `name` and everything below it. One that is gone is fine.
pub(super) fn remove(parent: &File, name: &OsStr) -> io::Result<()> {
    match unlinkat(parent, name, AtFlags::empty()) {
        Ok(()) | Err(Errno::NOENT) => return Ok(()),
        // A folder, on Linux and on macOS.
        Err(Errno::ISDIR | Errno::PERM) => {}
        Err(error) => return Err(error.into()),
    }
    let folder = folder_in(parent, name)?;
    for name in names(&folder)? {
        remove(&folder, &name)?;
    }
    match unlinkat(parent, name, AtFlags::REMOVEDIR) {
        Ok(()) | Err(Errno::NOENT) => Ok(()),
        Err(error) => Err(error.into()),
    }
}
