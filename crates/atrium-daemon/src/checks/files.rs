//! The daemon's own folders, walked one name at a time from an open folder.
//! A link anywhere below the first folder is an error, never followed.
use std::ffi::{OsStr, OsString};
use std::fs::{File, Metadata};
use std::io;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::path::Path;

use rustix::fs::{AtFlags, Dir, Mode, OFlags, openat, unlinkat};
use rustix::io::Errno;

const FOLDER: OFlags = OFlags::RDONLY
    .union(OFlags::DIRECTORY)
    .union(OFlags::NOFOLLOW)
    .union(OFlags::CLOEXEC);

/// `path` itself must not be a link. Links before it are followed.
pub(super) fn folder(path: &Path) -> io::Result<File> {
    Ok(rustix::fs::open(path, FOLDER, Mode::empty())?.into())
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
