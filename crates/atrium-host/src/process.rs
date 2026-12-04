//! Process-wide state whose change needs `unsafe`, kept in the one crate
//! allowed to hold it (contract §2, D-061): the daemon's `PATH` at startup
//! and, for other crates' tests only, a child's signal dispositions.

use std::ffi::OsStr;

/// Sets this process's `PATH` to `value`.
///
/// **Call before any thread starts**: in `main`, before the async runtime
/// or anything else that may spawn a thread. Changing the environment while
/// another thread can read it is undefined behaviour on POSIX, which is why
/// `std::env::set_var` is `unsafe`; `atriumd` computes its provider `PATH`
/// first and sets it here once.
pub fn set_path_before_threads(value: &OsStr) {
    // SAFETY: the documented contract of this function is that it runs
    // before any other thread exists (`atriumd` calls it at the top of
    // `main`, before building the Tokio runtime), so nothing can read or
    // write the environment concurrently.
    unsafe {
        std::env::set_var("PATH", value);
    }
}

/// Test helpers for other crates (cargo feature `test-support`, used only
/// as a dev-dependency feature).
#[cfg(feature = "test-support")]
pub mod test_support {
    use std::io;
    use std::os::unix::process::CommandExt;
    use std::process::{Child, Command};

    /// Sets `sig`'s disposition with `signal(2)`.
    fn set_disposition(sig: libc::c_int, handler: libc::sighandler_t) -> io::Result<()> {
        // SAFETY: `signal(2)` is async-signal-safe (POSIX.1-2008), so it may
        // run between `fork` and `execve`; it touches no Rust allocator or
        // lock state. `sig` is `SIGINT` or `SIGTERM` and `handler` is
        // `SIG_DFL` or `SIG_IGN`, never a Rust function.
        let previous = unsafe { libc::signal(sig, handler) };
        if previous == libc::SIG_ERR {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    /// Spawns `command` with `SIGINT` and `SIGTERM` reset to their default
    /// action in the child before it execs, clearing any `SIG_IGN` inherited
    /// from a backgrounded non-interactive shell (`cmd &`), as `atriumd`
    /// does by installing its own handlers. With `ignore_first`, both are
    /// set to ignored before the reset, so a test can show the reset undoes
    /// an inherited `SIG_IGN`.
    ///
    /// The `pre_exec` closure also makes `std` use its fork + exec path with
    /// a close-on-exec pipe, so this returns only after `execve` installed
    /// the new image.
    pub fn spawn_with_default_stop_signals(
        command: &mut Command,
        ignore_first: bool,
    ) -> io::Result<Child> {
        // SAFETY: the closure runs between `fork` and `execve` and only
        // calls `set_disposition`, which calls the async-signal-safe
        // `signal(2)` and allocates nothing on success.
        unsafe {
            command.pre_exec(move || {
                if ignore_first {
                    set_disposition(libc::SIGINT, libc::SIG_IGN)?;
                    set_disposition(libc::SIGTERM, libc::SIG_IGN)?;
                }
                set_disposition(libc::SIGINT, libc::SIG_DFL)?;
                set_disposition(libc::SIGTERM, libc::SIG_DFL)
            });
        }
        command.spawn()
    }
}
