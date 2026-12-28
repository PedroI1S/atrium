//! One open file for one child process, and for no other (issue #67).

use std::fs::File;
use std::io;
use std::os::fd::AsRawFd;

/// The child of `command` finds `file` open under the number it has here
/// (`/dev/fd/<n>`), and passes it on to its own children.
///
/// Close-on-exec is taken off in the child only, between `fork` and `execve`.
/// Taken off here, any process started at that moment would get the file too.
///
/// `command` keeps the file open for its spawn. Dropping it, as
/// [`spawn_recorded`](crate::supervise::spawn_recorded) does, closes this
/// process's copy.
pub fn inherit(command: &mut tokio::process::Command, file: File) {
    // SAFETY: the closure runs between `fork` and `execve`. It makes only one
    // `fcntl` call, which is async-signal-safe (POSIX.1-2008), on a descriptor
    // that it owns, so that it is open there. It takes no lock and allocates
    // nothing: `last_os_error` only reads `errno`.
    unsafe {
        command.pre_exec(move || {
            if libc::fcntl(file.as_raw_fd(), libc::F_SETFD, 0) == -1 {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::os::fd::OwnedFd;

    /// The first child is stopped before its `execve`, when it has taken off
    /// close-on-exec, until a process that another thread starts has ended.
    #[tokio::test]
    async fn only_the_commands_own_child_has_the_file() {
        let (list, mut writer) = io::pipe().unwrap();
        writer.write_all(b"the list").unwrap();
        drop(writer);
        let file = File::from(OwnedFd::from(list));
        let path = format!("/dev/fd/{}", file.as_raw_fd());

        let mut command = tokio::process::Command::new("cat");
        command.arg(&path);
        inherit(&mut command, file);
        let (mut reached, reach) = io::pipe().unwrap();
        let (go, mut let_go) = io::pipe().unwrap();
        // SAFETY: the closure runs between `fork` and `execve`. It only calls
        // `write` and `read`, which are async-signal-safe, on descriptors that
        // it owns and with a buffer on its own stack.
        unsafe {
            command.pre_exec(move || {
                let mut byte = 0u8;
                let buffer = (&raw mut byte).cast::<libc::c_void>();
                if libc::write(reach.as_raw_fd(), buffer, 1) != 1
                    || libc::read(go.as_raw_fd(), buffer, 1) != 1
                {
                    return Err(io::Error::last_os_error());
                }
                Ok(())
            });
        }
        let other = std::thread::spawn(move || {
            reached.read_exact(&mut [0]).unwrap();
            let other = std::process::Command::new("cat").arg(&path).output();
            // Before anything can fail: the first child holds a copy of this
            // pipe, so closing it wouldn't let it go on.
            let_go.write_all(&[0]).unwrap();
            other.unwrap()
        });
        let own = command.output().await.unwrap();
        let other = other.join().unwrap();
        assert!(!other.status.success());
        assert_eq!(other.stdout, b"");
        assert!(own.status.success(), "{own:?}");
        assert_eq!(own.stdout, b"the list");
    }
}
