//! Terminals: a login shell on a pseudo-terminal (M2 stage 1 contract
//! `m2-stage1.md` §3.5, S10, S13).
//!
//! **Declarations are the contract's; bodies (and private fields) are
//! M2S1-04's.** The terminal owns the shell's session: `close` ends every
//! member of it, on an explicit close and after the shell exits on its own.
//! Processes that `setsid` leave the session and aren't covered.
//!
//! # The boundary
//!
//! A terminal's processes are those whose kernel session id is the shell's
//! pid, whatever process group (job) they are in: foreground, background and
//! stopped jobs, and every process of a pipeline.
//!
//! - **Outside it:** anything that called `setsid`, and its descendants
//!   (daemons, a `tmux` or `screen` server, `setsid cmd`, `ssh -f`), and work
//!   handed to another service (`systemd-run`, `at`, containers). Atrium
//!   neither ends nor reports these. `nohup`, `disown` and `&` don't leave
//!   the session, so those processes are ended.
//! - **Inside it but out of reach:** a process that this user may not signal
//!   (`sudo cmd`). It can't be ended, so the cleanup is
//!   [`Cleanup::Unverified`].
//! - **What "empty" means:** no process of the session is left. On Linux a
//!   process that was killed but not yet reaped by its parent still counts,
//!   as it does for a process group in [`crate::supervise`]; macOS doesn't
//!   report its session any more, so it doesn't count there.
//!
//! # Whom a signal can reach
//!
//! Session ids and pids are reused, so each signal needs two things:
//!
//! - **The session's id still means this session.** The leader pins it: its
//!   pid can't be given to anyone else before it is reaped. On a close that is
//!   the unreaped shell, and in recovery the recorded shell, which is stopped
//!   first and killed last. That the leader is still there is checked after
//!   the target was found in the session. Once the leader has been let go,
//!   nobody is signalled any more, in the same close or a later one. So it is
//!   let go only after several looks in a row that saw nobody else (on macOS,
//!   when nobody else is left). A member missed at first is still killed. One
//!   missed every time is left alive, and the answer is `Unverified`.
//! - **The signal reaches the process that was checked,** not a later one with
//!   its pid. Linux has pidfds for that. macOS 14.2 and later can signal a pid
//!   together with its version (`proc_signal_with_audittoken`), which the
//!   kernel compares while it holds the process.
//!
//! The order makes this safe without trusting anybody: bind the target, find
//! it in the session, and only then ask, through a handle to the leader that
//! was opened at the start, whether the leader is still unreaped. If it is, it
//! had the number all along, so the session that was found was this one.
//! Whatever happens after that, the bound target stays the right one.
//!
//! What remains: a member that calls `setsid` between the check and the signal
//! is still hit. It was a member when it was chosen.
//!
//! - **macOS before 14.2 can't signal a checked process,** only whatever has its
//!   pid by then. So terminals need macOS 14.2 (CR-35, D-256): on an older one
//!   [`Pty::spawn`] refuses, and recovery signals nobody and answers
//!   `Unverified`, unless the session is empty already.
//! - **If `/proc` belongs to another pid namespace,** its pids are other
//!   processes' here. Nobody found in it is signalled: again only the shell's
//!   own group, and in recovery nobody.
//! - **If `/proc` hides processes** (`hidepid`), those can't be ended unless
//!   they are in the shell's own group. They still keep the answer from being
//!   `Verified`.
//!
//! # What this process must not do
//!
//! **It must not reap a child that it didn't start (`waitpid(-1)`), nor ignore
//! `SIGCHLD`** or set `SA_NOCLDWAIT`, which makes the kernel reap. It is the
//! precondition that [`crate::supervise`] has too. If it is broken, the shell's
//! number can pass to somebody else at any moment. Here that is noticed at the
//! next look at the shell (`ECHILD`), and from then on nobody is signalled for
//! this terminal. Most signals are safe even in between, by the order above.
//! These depend on the precondition for the instant after a last check, because
//! the system has only the bare number for them:
//!
//! - signalling the shell's own process group, on Linux before 6.9 (later ones
//!   do it through the shell's pidfd; on macOS only single processes are
//!   signalled);
//! - opening the handle right after the shell was started, and killing a shell
//!   for which that failed (`Pty::spawn` then fails);
//! - reaping, on macOS: it could take another child's exit.
//!
//! # What `Verified` rests on
//!
//! - **Linux:** the kernel's answer that no process has the session's id any
//!   more (`is_taken`). It doesn't depend on how busy the system is, nor on
//!   what `/proc` shows.
//! - **macOS** has no such question. There it is a list of all processes, each
//!   of which was never in the session, or had been found outside before the
//!   list was made (`look_at_all`). **Two known limits:** very rarely the
//!   answer is `Verified` while a process is left, if a system call outlasts
//!   every look at the list. Nothing is signalled wrongly. That call is
//!   - a `fork` during which another thread of the process calls `setsid` or
//!     exits (CR-35, accepted in D-256): the child appears in the session later;
//!   - a `setpgid` for a process, by itself or its parent, or its own `exec`,
//!     during which it calls `setsid`: that is undone, and it is back in the
//!     session.

#[cfg(any(target_os = "macos", test))]
use std::collections::{HashMap, VecDeque};
use std::ffi::{CStr, OsStr, OsString};
use std::fs::File;
use std::io::{self, Read, Write};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::pin::Pin;
use std::process::{Command, Stdio};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError, TryLockError, Weak};
use std::task::{Context, Poll, ready};
use std::time::{Duration, Instant};

use atrium_protocol::thread::Cleanup;
use tokio::io::unix::AsyncFd;
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};

use crate::supervise::{
    LeaderExit, ProcessIdentity, SESSION_DRAIN_TIMEOUT, identify, identify_shell,
};

/// The terminal side that Atrium holds. One registration serves the reader
/// and the writer: each uses only its own direction.
type Master = Arc<AsyncFd<File>>;

/// `env` is the shell's whole environment: nothing is inherited from this
/// process. The caller leaves out `ATRIUM_*` (S10) and sets `TERM`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PtySpec {
    pub program: PathBuf,
    pub args: Vec<OsString>,
    pub cwd: PathBuf,
    pub env: Vec<(OsString, OsString)>,
    pub cols: u16,
    pub rows: u16,
}

/// A running terminal. `identity` is the shell's: the session leader.
///
/// End it with [`Pty::close`]. Dropping it without a verified close kills the
/// session on a thread of its own, for as long as a `close` without a grace
/// period would, and reports nothing. Its shell is reaped whenever it exits, as
/// long as this process runs. If this process ends first, nobody here kills or
/// reaps any more: the system adopts and reaps the shell, and recovery
/// ([`kill_recorded_session`]) ends what still runs.
#[derive(Debug)]
pub struct Pty {
    pub identity: ProcessIdentity,
    master: Master,
    shell: Arc<Shell>,
}

/// The terminal's output. Never back-pressures the shell: the daemon drains
/// it continuously (S10).
///
/// End of file is **neither** a reliable signal of the shell's exit **nor**
/// proof that the session is empty: on Linux it arrives only once no process
/// has the terminal open (so a surviving background job keeps output open after
/// the shell exits), whereas on macOS the kernel revokes the controlling
/// terminal when the session leader exits, so end of file can occur while
/// session members still survive. Always observe [`Pty::wait_exited`] for the
/// shell's exit and call [`Pty::close`] to end the session (S13).
#[derive(Debug)]
pub struct PtyReader {
    master: Master,
}

/// The terminal's input. A write waits while the kernel's input buffer is
/// full, because the shell isn't reading; it never holds up the reader. Once
/// no process has the terminal open, it fails with `BrokenPipe` (Linux; macOS
/// may accept and discard the input).
///
/// A terminal has no "end of input": shutting this down does nothing.
#[derive(Debug)]
pub struct PtyWriter {
    master: Master,
}

impl Pty {
    /// Starts `spec.program` as the leader of a new session, with a new
    /// terminal as its controlling one and as descriptors 0, 1 and 2. No other
    /// descriptor of this process reaches it, and signals are back to their
    /// defaults. Returns once the program is running (after `exec`), so a
    /// missing program or folder is an error here.
    ///
    /// Must be called within a Tokio runtime with I/O enabled; an error
    /// otherwise. Needs macOS 14.2 or later; on an older one it is an error
    /// that says so (`Unsupported`), and nothing is started.
    ///
    /// **As long as a `Pty` exists, and for a dropped one until its shell has
    /// been reaped, this process must not reap children that it didn't start
    /// (`waitpid(-1)`), nor ignore `SIGCHLD`** (see the module's
    /// documentation). It is an error if `SIGCHLD` is ignored now.
    ///
    /// Blocks until `exec`, so for as long as the program's file system takes.
    /// In the rare case that the program starts and then can't be identified or
    /// held on to (no free descriptor), it is killed first, as in a drop of the
    /// `Pty`: up to 3 s more.
    pub fn spawn(spec: PtySpec) -> io::Result<(Pty, PtyReader, PtyWriter)> {
        if tokio::runtime::Handle::try_current().is_err() {
            return Err(io::Error::other("Pty::spawn needs a Tokio runtime"));
        }
        if !can_signal_by_handle() {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "terminals need macOS 14.2 or later",
            ));
        }
        check_that_children_wait_to_be_reaped()?;
        // Before there is a shell that may need it.
        REAPER.start()?;
        let (master, terminal) = open_terminal(spec.cols, spec.rows)?;
        set_nonblocking(&master)?;
        // SAFETY: the `File` is moved in and owns an open descriptor. Only
        // shared references to it are handed out, through which it can't be
        // closed or replaced, so `as_raw_fd` returns the same open descriptor
        // until the `AsyncFd` is dropped.
        let master: Master = Arc::new(unsafe { AsyncFd::register(master) }?);

        let mut command = Command::new(&spec.program);
        command
            .args(&spec.args)
            .current_dir(&spec.cwd)
            .env_clear()
            .envs(spec.env.iter().map(|(name, value)| (name, value)))
            .stdin(Stdio::from(terminal.try_clone()?))
            .stdout(Stdio::from(terminal.try_clone()?))
            .stderr(Stdio::from(terminal));
        let mut descriptors = DescriptorList::new()?;
        // SAFETY: the closure runs in the child between `fork` and `execve`.
        // It only makes async-signal-safe calls (`signal`, `sigprocmask`,
        // `setsid`, `ioctl`, and system calls on descriptors), and neither
        // allocates nor takes a lock: `descriptors` was allocated above, and
        // its errors are plain OS codes.
        unsafe {
            command.pre_exec(move || {
                become_session_leader()?;
                descriptors.close_above_stderr_on_exec()
            });
        }
        // Only the pid is kept. The library's `Child` acts by that number, also
        // when something else has reaped the process; `Shell` doesn't.
        let pid = command.spawn()?.id();
        // Closes this process's copies of the shell's side, without which the
        // reader would never see the end of the file. It also makes room for
        // the handle's descriptor.
        drop(command);
        let shell = Arc::new(Shell::new(pid, Arc::downgrade(&master)));
        at_step(Step::Spawned(pid));
        let path_env = spec
            .env
            .iter()
            .rev()
            .find_map(|(name, value)| (name == "PATH").then_some(value.as_os_str()));
        let found = identify_shell(pid, &spec.program, &spec.cwd, path_env);
        at_step(Step::Identified(pid));
        let identity = match found {
            _ if shell.handle.is_none() => Err(io::Error::other(format!(
                "no handle to terminal shell {pid}"
            ))),
            // Asked only now: whatever was found may be about whoever has the
            // pid since then.
            _ if !shell.is_unreaped() => Err(io::Error::other(format!(
                "terminal shell {pid} was reaped by something else"
            ))),
            Ok(found) if found.pgid != pid => Err(io::Error::other(format!(
                "terminal shell {pid} has pgid {}, expected {pid}",
                found.pgid
            ))),
            found => found,
        };
        let identity = match identity {
            Ok(identity) => identity,
            Err(err) => {
                shell.abandon();
                return Err(err);
            }
        };
        Ok((
            Pty {
                identity,
                master: Arc::clone(&master),
                shell,
            },
            PtyReader {
                master: Arc::clone(&master),
            },
            PtyWriter { master },
        ))
    }

    /// Sets the terminal's size; the foreground job gets `SIGWINCH`.
    pub fn resize(&self, cols: u16, rows: u16) -> io::Result<()> {
        set_size(self.master.get_ref(), cols, rows)
    }

    /// Waits for the shell to exit, and says how, **without reaping it**:
    /// [`Pty::close`] must still follow (S13). Jobs may outlive the shell. If
    /// something else reaped it, the exit has neither a code nor a signal.
    ///
    /// Safe to drop at any point, and to call again. It doesn't borrow the
    /// `Pty`, so `close` may be called while it is pending; it then reports
    /// the exit that the close brought about.
    pub fn wait_exited(&self) -> crate::BoxFuture<'static, io::Result<LeaderExit>> {
        /// The longest pause between two looks. A terminal may be open for
        /// days, so this is longer than `supervise::wait_exited`'s.
        const LONGEST_PAUSE: Duration = Duration::from_millis(100);
        let shell = Arc::clone(&self.shell);
        Box::pin(async move {
            let mut pause = Duration::from_millis(2);
            loop {
                if let Some(exit) = shell.exit()? {
                    return Ok(exit);
                }
                tokio::time::sleep(pause).await;
                pause = (pause * 2).min(LONGEST_PAUSE);
            }
        })
    }

    /// `SIGHUP`, then `SIGKILL`, every member of the session, re-enumerating
    /// until it is empty or `GROUP_DRAIN_TIMEOUT` passes; also after the
    /// shell exited on its own. `Verified` only once the session is empty.
    ///
    /// Takes up to `grace` between the two signals, and at most `grace` +
    /// `GROUP_DRAIN_TIMEOUT` (2 s) in all. It returns as soon as the session is
    /// empty. Once the time is up, it looks at nobody and signals nobody any
    /// more, and answers `Unverified`. Stopped processes are continued so that
    /// they see the `SIGHUP`. Keep draining the [`PtyReader`] meanwhile: a
    /// shell may wait for its last output to be read before it exits.
    ///
    /// Not in that time: waiting for an earlier close of this terminal that is
    /// still under way, waiting for a free thread of `spawn_blocking`, and a
    /// system call that blocks, which can't be interrupted (reading one entry
    /// of `/proc`, or listing the processes on macOS).
    ///
    /// **Two known limits on macOS:** very rarely it answers `Verified` while a
    /// process is left, if a `fork` (CR-35, D-256), or a `setpgid` or `exec`
    /// that undoes a `setsid`, outlasts every look at the process list. See the
    /// module's "What `Verified` rests on".
    ///
    /// A build that goes on meanwhile doesn't normally keep it from `Verified`.
    /// On macOS time can still run out if the machine is heavily loaded, or if
    /// processes start all the time that call `setsid` or are another user's
    /// (under Rosetta: any processes).
    ///
    /// Once polled it runs to the end, even if the future is dropped. Calling
    /// it again is safe: it returns `Verified` at once after a verified close,
    /// and tries again after an unverified one.
    pub fn close(&mut self, grace: Duration) -> crate::BoxFuture<'_, Cleanup> {
        let shell = Arc::clone(&self.shell);
        Box::pin(async move {
            #[cfg(test)]
            if tests::blocks_here() {
                return shell.close(grace);
            }
            tokio::task::spawn_blocking(move || shell.close(grace))
                .await
                .unwrap_or(Cleanup::Unverified)
        })
    }
}

impl Drop for Pty {
    fn drop(&mut self) {
        if self.shell.is_reaped() {
            // Nobody may be signalled any more, and nothing is left to reap.
            return;
        }
        #[cfg(test)]
        if tests::blocks_here() {
            return self.shell.abandon();
        }
        let shell = Arc::clone(&self.shell);
        // Open until everybody has been told and killed, and no longer: a shell
        // that is still exiting then has nobody to wait for.
        let master = Arc::clone(&self.master);
        let spawned = std::thread::Builder::new()
            .name("atrium-pty-drop".to_owned())
            .spawn(move || {
                shell.abandon();
                drop(master);
            });
        if spawned.is_err() {
            self.shell.abandon();
        }
    }
}

/// Recovery: [`crate::supervise::kill_recorded`]'s rules with the session in
/// place of the group.
///
/// - The shell still matches `recorded`: it is stopped, every other member of
///   its session is `SIGKILL`ed, and the shell last, until the session is
///   empty (`Verified`) or `GROUP_DRAIN_TIMEOUT` passes (`Unverified`). If the
///   shell ends before that, nobody else is killed.
/// - The shell is gone: nothing is killed. `Verified` if the session is empty
///   or empties within `GROUP_DRAIN_TIMEOUT`, `Unverified` otherwise.
/// - The pid belongs to another process, the shell can't be inspected, or
///   `recorded` isn't a session leader's: `Unverified`, nothing killed.
/// - `/proc` belongs to another pid namespace: as if the shell were gone.
/// - macOS before 14.2: nobody is signalled. `Unverified` if the shell is still
///   there, and otherwise as if it were gone.
///
/// Blocks for up to `GROUP_DRAIN_TIMEOUT`, and longer only if a single system
/// call does; async callers should use `tokio::task::spawn_blocking`. If time
/// runs out, the shell is killed, so that it isn't left behind stopped, and
/// the others that are left can't be ended any more.
pub fn kill_recorded_session(recorded: &ProcessIdentity) -> Cleanup {
    let until = Deadline::after(SESSION_DRAIN_TIMEOUT);
    let sid = recorded.pid;
    // SAFETY: `getsid(0)` only reads this process's session id.
    let own_session = unsafe { libc::getsid(0) };
    if sid <= 1
        || recorded.pgid != sid
        || i32::try_from(sid).is_err()
        || u32::try_from(own_session) == Ok(sid)
    {
        return Cleanup::Unverified;
    }
    let mut pin = None;
    if proc_is_ours() {
        if until.has_passed() {
            return Cleanup::Unverified;
        }
        // The recorded process is older than this handle. If it still has the
        // pid afterwards, the handle is for it.
        let leader = Process::open(sid);
        if until.has_passed() {
            return Cleanup::Unverified;
        }
        match (identify(sid), leader) {
            (Ok(Some(live)), Some(leader)) if live == *recorded && can_signal_by_handle() => {
                pin = Some(leader);
            }
            (Ok(None), _) => {}
            _ => return Cleanup::Unverified,
        }
    }
    if until.has_passed() {
        // Nothing has been touched yet, so it can be tried again.
        return Cleanup::Unverified;
    }
    let kill = pin.is_some();
    if let Some(leader) = &pin {
        // So that it neither exits, which would end the protection of the
        // session's id, nor starts anything.
        leader.signal(libc::SIGSTOP, Some(until));
    }
    let mut session = Session::new(
        sid,
        Leader::Recorded {
            start_time: recorded.start_time,
            pin,
        },
    );
    let emptied = session.wait_until_empty(until, kill);
    // If time ran out, the shell isn't left behind stopped.
    session.release();
    match emptied {
        Ok(true) => Cleanup::Verified,
        Ok(false) | Err(_) => Cleanup::Unverified,
    }
}

/// The current user's login shell, from the system's account database (the
/// passwd entry), not from `$SHELL`, which the daemon may have inherited from
/// anywhere.
///
/// - An entry with an empty shell gives `/bin/sh`, which is what passwd(5)
///   defines for it and what login(1) runs.
/// - A user without an entry is an error (`NotFound`): nothing says which
///   shell they use, and the caller can say so.
/// - A shell that isn't an absolute path is an error (`InvalidData`), since
///   running it would depend on `PATH` or on the folder.
///
/// The file isn't checked: [`Pty::spawn`] reports one that doesn't exist.
/// Blocks, for long if the accounts are on a network directory; async callers
/// should use `tokio::task::spawn_blocking`.
pub fn login_shell() -> io::Result<PathBuf> {
    passwd_shell(crate::current_euid(), 1024)
}

fn passwd_shell(uid: libc::uid_t, first_size: usize) -> io::Result<PathBuf> {
    /// Far beyond any real entry; a database that wants more is broken.
    const LARGEST: usize = 1024 * 1024;
    let mut buffer: Vec<libc::c_char> = vec![0; first_size];
    loop {
        // SAFETY: `passwd` holds integers and pointers, for which zero is a
        // valid value.
        let mut entry: libc::passwd = unsafe { std::mem::zeroed() };
        let mut found: *mut libc::passwd = std::ptr::null_mut();
        // SAFETY: every pointer is valid for the call, and `buffer` for
        // `buffer.len()` bytes. The strings go into `buffer`.
        let rc = unsafe {
            libc::getpwuid_r(
                uid,
                &raw mut entry,
                buffer.as_mut_ptr(),
                buffer.len(),
                &raw mut found,
            )
        };
        match rc {
            0 if found.is_null() => {
                return Err(io::Error::new(
                    io::ErrorKind::NotFound,
                    format!("user {uid} has no passwd entry"),
                ));
            }
            0 if entry.pw_shell.is_null() => return shell_from_entry(b""),
            0 => {
                // SAFETY: the call succeeded, so `pw_shell` is a C string
                // inside `buffer`, which isn't touched while it is borrowed.
                let shell = unsafe { CStr::from_ptr(entry.pw_shell) };
                return shell_from_entry(shell.to_bytes());
            }
            libc::ERANGE if buffer.len() < LARGEST => {
                let size = (buffer.len() * 2).clamp(1, LARGEST);
                buffer.resize(size, 0);
            }
            libc::EINTR => {}
            code => return Err(io::Error::from_raw_os_error(code)),
        }
    }
}

fn shell_from_entry(shell: &[u8]) -> io::Result<PathBuf> {
    if shell.is_empty() {
        return Ok(PathBuf::from("/bin/sh"));
    }
    let shell = PathBuf::from(OsStr::from_bytes(shell));
    if shell.is_absolute() {
        Ok(shell)
    } else {
        Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("the login shell {shell:?} isn't an absolute path"),
        ))
    }
}

impl AsyncRead for PtyReader {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        if buf.remaining() == 0 {
            return Poll::Ready(Ok(()));
        }
        loop {
            let mut ready = ready!(self.master.poll_read_ready(cx))?;
            match ready.try_io(|master| master.get_ref().read(buf.initialize_unfilled())) {
                Ok(Ok(n)) => {
                    buf.advance(n);
                    return Poll::Ready(Ok(()));
                }
                // Linux's end of file: nobody has the terminal open.
                Ok(Err(err)) if err.raw_os_error() == Some(libc::EIO) => {
                    return Poll::Ready(Ok(()));
                }
                Ok(Err(err)) if err.kind() == io::ErrorKind::Interrupted => {}
                Ok(Err(err)) => return Poll::Ready(Err(err)),
                Err(_would_block) => {}
            }
        }
    }
}

impl AsyncWrite for PtyWriter {
    fn poll_write(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        if buf.is_empty() {
            return Poll::Ready(Ok(0));
        }
        loop {
            let mut ready = ready!(self.master.poll_write_ready(cx))?;
            match ready.try_io(|master| master.get_ref().write(buf)) {
                Ok(Err(err)) if err.raw_os_error() == Some(libc::EIO) => {
                    return Poll::Ready(Err(io::ErrorKind::BrokenPipe.into()));
                }
                Ok(Err(err)) if err.kind() == io::ErrorKind::Interrupted => {}
                Ok(result) => return Poll::Ready(result),
                Err(_would_block) => {}
            }
        }
    }

    /// Nothing is buffered here.
    fn poll_flush(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Poll::Ready(Ok(()))
    }

    /// Does nothing: see [`PtyWriter`].
    fn poll_shutdown(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Poll::Ready(Ok(()))
    }
}

// ---------------------------------------------------------------------------
// The shell and its session
// ---------------------------------------------------------------------------

/// The shell, shared with the threads that close it.
#[derive(Debug)]
struct Shell {
    /// Its pid, which is also its session's id.
    sid: u32,
    /// Means the shell, whoever has the pid. `None` only if it couldn't be
    /// opened; then [`Pty::spawn`] ends the shell by its number and fails.
    handle: Option<Process>,
    /// Not kept open from here: whoever waits for the shell's end would keep
    /// the terminal open, and on macOS that can hold the end up.
    master: Weak<AsyncFd<File>>,
    /// Held for the whole of a close. Nobody signals the session without it,
    /// and the shell is reaped under it, so no one can signal a session id
    /// that has been given back.
    state: Mutex<ShellState>,
    /// How the shell exited, once it has been reaped: by [`Shell::reap`], or by
    /// something else (then that isn't known, and both fields are `None`). `sid`
    /// is taken after that only as long as the session has members, so nobody
    /// is signalled any more. It never becomes `None` again.
    ///
    /// Held for a moment around each question about the unreaped shell and
    /// around reaping it, so that nobody asks about a pid that has been given
    /// back. Always taken after `state`, never before it.
    reaped_exit: Mutex<Option<LeaderExit>>,
}

#[derive(Debug)]
struct ShellState {
    /// The session was empty: `sid` may belong to somebody else now.
    emptied: bool,
}

impl Shell {
    /// `pid` is a child of this process that was just started and leads a
    /// session.
    fn new(pid: u32, master: Weak<AsyncFd<File>>) -> Self {
        Self {
            sid: pid,
            handle: Process::open(pid),
            master,
            state: Mutex::new(ShellState { emptied: false }),
            reaped_exit: Mutex::new(None),
        }
    }

    fn lock(&self) -> MutexGuard<'_, ShellState> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// [`Pty::close`], blocking.
    fn close(&self, grace: Duration) -> Cleanup {
        let mut state = self.lock();
        self.close_locked(&mut state, grace)
    }

    fn close_locked(&self, state: &mut ShellState, grace: Duration) -> Cleanup {
        if state.emptied {
            return Cleanup::Verified;
        }
        // All counted from here, so that no step adds to the whole.
        let start = now();
        let grace_end = Deadline(start + grace);
        let end = Deadline(start + grace + SESSION_DRAIN_TIMEOUT);
        // However slow looking is, killing gets a turn. Also without a grace
        // period everybody is told first.
        let hang_up_end = Deadline(start + grace.max(SESSION_DRAIN_TIMEOUT / 2));
        let mut session = Session::new(self.sid, Leader::Own(self));
        // Finds out if something else has reaped it.
        let _ = self.exit();
        let emptied = if !self.is_reaped() {
            session
                .hang_up(hang_up_end)
                .and_then(|()| session.wait_until_empty(grace_end, false))
                .and_then(|emptied| Ok(emptied || session.wait_until_empty(end, true)?))
        } else {
            // An earlier close reaped the shell and then ran out of time, or
            // something else did. Nobody may be signalled
            // (`Session::is_pinned`), only the kernel asked.
            session.wait_until_empty(Deadline(start + SESSION_DRAIN_TIMEOUT), false)
        };
        if matches!(emptied, Ok(true)) && self.reap() {
            state.emptied = true;
            Cleanup::Verified
        } else {
            Cleanup::Unverified
        }
    }

    /// Reaps the shell if it has exited, and says whether it has been reaped.
    /// Only while `state` is locked.
    fn reap(&self) -> bool {
        #[cfg(test)]
        if tests::is_held_up(self.sid) {
            return false;
        }
        let _ = self.ask(true);
        self.is_reaped()
    }

    /// Whether it is known that the shell has been reaped. Asks nobody.
    fn is_reaped(&self) -> bool {
        self.lock_reaped_exit().is_some()
    }

    /// Asks the system whether the shell still has its pid, which it keeps
    /// until it is reaped. No if that can't be told.
    fn is_unreaped(&self) -> bool {
        self.exit().is_ok() && !self.is_reaped()
    }

    /// How the shell exited, or `None` while it runs. If `reap`, it is reaped
    /// then. This is the only place that asks about it, so an `ECHILD` is never
    /// overlooked: something else has reaped the shell, and its pid may be
    /// anybody's.
    fn ask(&self, reap: bool) -> io::Result<Option<LeaderExit>> {
        let mut reaped_exit = self.lock_reaped_exit();
        if reaped_exit.is_some() {
            return Ok(*reaped_exit);
        }
        match self.ask_system(reap) {
            Ok(Some(exit)) => {
                if reap {
                    *reaped_exit = Some(exit);
                }
                Ok(Some(exit))
            }
            Err(err) if err.raw_os_error() == Some(libc::ECHILD) => {
                let unknown = Some(LeaderExit::default());
                *reaped_exit = unknown;
                drop(reaped_exit);
                at_step(Step::Lost);
                Ok(unknown)
            }
            other => other,
        }
    }

    /// Fails with `ECHILD` if the shell has been reaped. Through the pidfd, so
    /// it is never about another child with the same pid.
    #[cfg(target_os = "linux")]
    fn ask_system(&self, reap: bool) -> io::Result<Option<LeaderExit>> {
        let (kind, id) = match &self.handle {
            Some(handle) => (libc::P_PIDFD, handle.0.as_raw_fd().cast_unsigned()),
            None => (libc::P_PID, self.sid),
        };
        let keep = if reap { 0 } else { libc::WNOWAIT };
        let (pid, code, status) = loop {
            // SAFETY: `siginfo_t` is plain data, for which zero is a valid value,
            // and it is valid for the call's writes. If the call succeeds, it has
            // either filled in the fields for `SIGCHLD` or left the pid 0.
            let result = unsafe {
                let mut info: libc::siginfo_t = std::mem::zeroed();
                let options = libc::WEXITED | libc::WNOHANG | keep;
                check(libc::waitid(kind, id, &raw mut info, options))
                    .map(|_| (info.si_pid(), info.si_code, info.si_status()))
            };
            match result {
                Err(err) if err.raw_os_error() == Some(libc::EINTR) => continue,
                other => break other?,
            }
        };
        Ok((pid != 0).then_some(match code {
            libc::CLD_EXITED => LeaderExit {
                exit_code: Some(status),
                signal: None,
            },
            libc::CLD_KILLED | libc::CLD_DUMPED => LeaderExit {
                exit_code: None,
                signal: Some(status),
            },
            _ => LeaderExit::default(),
        }))
    }

    /// Fails with `ECHILD` if the shell has been reaped. The questions go by
    /// pid, and then the handle tells whether they were about the shell. The
    /// reaping itself can only go by pid.
    #[cfg(target_os = "macos")]
    fn ask_system(&self, reap: bool) -> io::Result<Option<LeaderExit>> {
        let gone = || io::Error::from_raw_os_error(libc::ECHILD);
        let exit = crate::supervise::shell_exit(self.sid)?;
        if exit == Some(LeaderExit::default()) {
            return Err(gone());
        }
        if let Some(handle) = &self.handle
            && !handle.has_its_pid()?
        {
            return Err(gone());
        }
        if !reap || exit.is_none() {
            return Ok(exit);
        }
        let pid = libc::pid_t::try_from(self.sid).map_err(io::Error::other)?;
        let reaped = loop {
            // SAFETY: no status is asked for.
            match check(unsafe { libc::waitpid(pid, std::ptr::null_mut(), libc::WNOHANG) }) {
                Err(err) if err.raw_os_error() == Some(libc::EINTR) => continue,
                other => break other?,
            }
        };
        Ok(exit.filter(|_| reaped == pid))
    }

    fn lock_reaped_exit(&self) -> MutexGuard<'_, Option<LeaderExit>> {
        self.reaped_exit
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// How the shell exited, or `None` while it runs. Doesn't wait for a
    /// close that is under way.
    fn exit(&self) -> io::Result<Option<LeaderExit>> {
        self.ask(false)
    }

    /// Sends `signals` to the shell's own process group: the shell, and what
    /// it started without job control. Needs no look at any process, because
    /// the unreaped shell keeps the group's number too, and it can't leave the
    /// group that it has led from its start.
    ///
    /// macOS could only do this by the bare number, so there it isn't done.
    #[cfg(target_os = "linux")]
    fn signal_group(&self, signals: &[libc::c_int], until: Deadline) {
        for signal in signals {
            if until.has_passed() || !self.is_unreaped() || until.has_passed() {
                return;
            }
            let handle = self.handle.as_ref();
            if handle.is_some_and(|handle| handle.signal_group(*signal)) {
                continue;
            }
            if until.has_passed() || !self.is_unreaped() {
                return;
            }
            signal_number(self.sid, true, *signal);
        }
    }

    /// Kills the shell alone, if it hasn't been reaped.
    fn kill(&self) {
        if !self.is_unreaped() {
            return;
        }
        match &self.handle {
            Some(handle) => {
                handle.signal(libc::SIGKILL, None);
            }
            // Only in a `Pty::spawn` that fails for that reason.
            None => signal_number(self.sid, false, libc::SIGKILL),
        }
    }

    /// Kills the session without a grace period and reaps the shell, for a
    /// terminal that nobody will close. A shell that can't be reaped soon is
    /// left to the [`REAPER`].
    fn abandon(self: &Arc<Self>) {
        /// Beyond the close's own time. If that ran out before the shell was
        /// killed, the shell needs a moment to die.
        const REAP_TIMEOUT: Duration = Duration::from_secs(1);
        let mut state = self.lock();
        if self.close_locked(&mut state, Duration::ZERO) == Cleanup::Verified {
            return;
        }
        self.kill();
        // Nothing signals this session again, so its id may be released.
        let until = Deadline::after(REAP_TIMEOUT);
        while !self.reap() {
            if until.has_passed() {
                drop(state);
                REAPER.take_over(Arc::clone(self));
                return;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }
}

/// Reaps the shells of dropped terminals that didn't exit in time: ones that
/// the kernel holds up, in a read from a dead network drive for example. A
/// child that nobody reaps stays a zombie, and keeps its pid, for as long as
/// this process runs.
///
/// One thread for all of them. It is started before the first shell and stays
/// as long as this process, asleep while there is nothing to reap, so nothing
/// has to be started when it is needed. It only reaps and never signals: the
/// shells have had their `SIGKILL`.
///
/// Tokio's queue of orphans isn't used. It takes only children that Tokio
/// started, works only while a runtime runs, and wouldn't tell [`Shell`]:
/// [`Pty::wait_exited`] may still ask about the pid.
static REAPER: Reaper = Reaper {
    left: Mutex::new(Left {
        shells: Vec::new(),
        has_thread: false,
    }),
    arrived: Condvar::new(),
};

struct Reaper {
    left: Mutex<Left>,
    /// A shell was added.
    arrived: Condvar,
}

struct Left {
    shells: Vec<Arc<Shell>>,
    /// Never false again once it is true.
    has_thread: bool,
}

impl Reaper {
    fn lock(&self) -> MutexGuard<'_, Left> {
        self.left.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Starts the thread if it isn't there.
    fn start(&'static self) -> io::Result<()> {
        let mut left = self.lock();
        #[cfg(test)]
        tests::refuse(tests::Refused::Thread)?;
        if !left.has_thread {
            std::thread::Builder::new()
                .name("atrium-pty-reap".to_owned())
                .spawn(|| self.run())?;
            left.has_thread = true;
        }
        Ok(())
    }

    /// The thread is there: there is a shell, so [`Pty::spawn`] started it.
    fn take_over(&self, shell: Arc<Shell>) {
        self.lock().shells.push(shell);
        self.arrived.notify_one();
    }

    fn run(&self) {
        const FIRST_PAUSE: Duration = Duration::from_millis(10);
        const LONGEST_PAUSE: Duration = Duration::from_secs(1);
        let mut pause = FIRST_PAUSE;
        let mut left = self.lock();
        loop {
            left.shells.retain(|shell| match shell.state.try_lock() {
                Ok(_closing) => !shell.reap(),
                Err(TryLockError::Poisoned(_closing)) => !shell.reap(),
                // A close whose caller went away is still under way. It doesn't
                // hold the others up.
                Err(TryLockError::WouldBlock) => true,
            });
            if left.shells.is_empty() {
                pause = FIRST_PAUSE;
                left = self
                    .arrived
                    .wait(left)
                    .unwrap_or_else(PoisonError::into_inner);
            } else {
                // Also ends when another one arrives.
                (left, _) = self
                    .arrived
                    .wait_timeout(left, pause)
                    .unwrap_or_else(PoisonError::into_inner);
                pause = (pause * 2).min(LONGEST_PAUSE);
            }
        }
    }
}

/// An error if the kernel itself reaps this process's children, because
/// `SIGCHLD` is ignored (a parent may have left it so) or has `SA_NOCLDWAIT`.
fn check_that_children_wait_to_be_reaped() -> io::Result<()> {
    // SAFETY: `sigaction` is plain data, for which zero is a valid value, and
    // the call only writes the present one to it.
    let action = unsafe {
        let mut action: libc::sigaction = std::mem::zeroed();
        check(libc::sigaction(
            libc::SIGCHLD,
            std::ptr::null(),
            &raw mut action,
        ))?;
        action
    };
    if action.sa_sigaction == libc::SIG_IGN || action.sa_flags & libc::SA_NOCLDWAIT != 0 {
        return Err(io::Error::other(
            "terminals need SIGCHLD, which this process ignores",
        ));
    }
    Ok(())
}

#[cfg(not(test))]
fn now() -> Instant {
    Instant::now()
}

#[cfg(test)]
use tests::now;

/// When an operation must have ended. It is passed down to whatever repeats
/// something, and asked before each repetition.
#[derive(Debug, Clone, Copy)]
struct Deadline(Instant);

impl Deadline {
    fn after(wait: Duration) -> Self {
        Self(now() + wait)
    }

    fn left(self) -> Duration {
        self.0.saturating_duration_since(now())
    }

    fn has_passed(self) -> bool {
        self.left().is_zero()
    }

    /// An error once it has passed, to leave a scan with: half a scan says
    /// nothing.
    fn check(self) -> io::Result<()> {
        if self.has_passed() {
            Err(io::ErrorKind::TimedOut.into())
        } else {
            Ok(())
        }
    }
}

/// A session by id, and what ties that id to the shell.
struct Session<'a> {
    sid: u32,
    leader: Leader<'a>,
    /// The [`Unique::id`] of the shell, if it was still there to be asked. It
    /// stays true after the leader has been let go.
    #[cfg(target_os = "macos")]
    leader_id: Option<u64>,
    /// Who was found outside by the looks so far.
    #[cfg(target_os = "macos")]
    outside: HashMap<u32, Outsider>,
}

impl<'a> Session<'a> {
    fn new(sid: u32, leader: Leader<'a>) -> Self {
        #[cfg(target_os = "macos")]
        let handle = match &leader {
            Leader::Own(shell) => shell.handle.as_ref(),
            Leader::Recorded { pin, .. } => pin.as_ref(),
        };
        Self {
            #[cfg(target_os = "macos")]
            leader_id: handle.map(|handle| handle.id),
            sid,
            leader,
            #[cfg(target_os = "macos")]
            outside: HashMap::new(),
        }
    }
}

enum Leader<'a> {
    /// A child of this process, whose `state` is locked.
    Own(&'a Shell),
    /// Started by an earlier daemon. The kernel keeps the id taken as long as
    /// the session has a member, so a leader with another start time means
    /// that the recorded session is empty.
    Recorded {
        start_time: u64,
        /// The shell, stopped, if it was still there and hasn't been let go.
        pin: Option<Process>,
    },
}

/// A process of a session.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Member {
    pid: u32,
    /// Tells it from a later process with the same pid: its start time on
    /// Linux, the number that the kernel never reuses on macOS.
    born: u64,
    /// Exited but not reaped: there is nothing left to signal.
    dead: bool,
}

/// What a look at a session found.
#[derive(Debug)]
struct Look {
    /// Whoever was seen, the leader first. Looking at every process isn't
    /// atomic, so somebody may be missing.
    members: Vec<Member>,
    proof: Proof,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Proof {
    /// The session has no member and won't get one.
    Empty,
    /// Somebody is left, or may have been missed.
    None,
    /// The same, and looking again won't help: the system withholds
    /// processes.
    #[cfg(any(target_os = "macos", test))]
    Impossible,
}

impl Session<'_> {
    /// Whether the leader still keeps `sid` from being given to another
    /// session. Without that, a process found in session `sid` may be anyone's.
    /// Asks the system each time, about the leader and not about its number.
    fn is_pinned(&self) -> bool {
        match &self.leader {
            Leader::Own(shell) => shell.is_unreaped(),
            Leader::Recorded { pin, .. } => pin.as_ref().is_some_and(Process::exists),
        }
    }

    /// Lets the leader go, after which nobody is signalled any more: reaps the
    /// shell, if it has exited, or kills the recorded one.
    fn release(&mut self) {
        match &mut self.leader {
            Leader::Own(shell) => {
                shell.reap();
            }
            Leader::Recorded { pin, .. } => {
                if let Some(leader) = pin.take() {
                    // However late it is: it must not be left stopped.
                    leader.signal(libc::SIGKILL, None);
                }
            }
        }
        at_step(Step::Released);
    }

    /// Whoever is left, not counting a leader that only waits to be let go.
    ///
    /// **Proof.** The kernel keeps a number taken while any process has it as
    /// its pid, its group or its session, and a new process gets its session
    /// in the same step in which it appears. So once the leader is reaped, its
    /// number is free exactly when the session is empty, and one question
    /// answers that at once ([`is_taken`]).
    ///
    /// Until then the leader has the number, and is needed
    /// ([`Session::is_pinned`]), so there is no proof.
    /// [`Session::wait_until_empty`] decides when to let it go.
    ///
    /// An error if it isn't finished when time runs out.
    #[cfg(target_os = "linux")]
    fn look(&mut self, until: Deadline) -> io::Result<Look> {
        at_step(Step::Look);
        let ours = proc_is_ours();
        until.check()?;
        if !self.is_pinned() {
            let mut empty = !is_taken(self.sid)?;
            if !empty && ours {
                until.check()?;
                empty = self.number_has_moved_on()?;
            }
            return Ok(Look {
                members: Vec::new(),
                proof: if empty { Proof::Empty } else { Proof::None },
            });
        }
        let mut members = if ours {
            session_members(self.sid, until)?
        } else {
            Vec::new()
        };
        until.check()?;
        match &self.leader {
            Leader::Own(shell) => {
                if shell.exit()?.is_some() {
                    members.retain(|member| member.pid != self.sid);
                } else if members.first().is_none_or(|first| first.pid != self.sid) {
                    members.insert(0, exiting(self.sid));
                }
            }
            // It is stopped, so it doesn't reap its children.
            Leader::Recorded { .. } => {
                members.retain(|member| member.pid != self.sid && !member.dead);
            }
        }
        Ok(Look {
            members,
            proof: Proof::None,
        })
    }

    /// Whether `sid` is the pid of another process now, after the leader has
    /// gone. Then it was free in between, so the session had emptied.
    #[cfg(target_os = "linux")]
    fn number_has_moved_on(&self) -> io::Result<bool> {
        let now = read_member(self.sid)?;
        Ok(match &self.leader {
            // Not if it just couldn't be asked about.
            Leader::Own(shell) => shell.is_reaped() && now.is_some(),
            // It may be there still, unreaped. A session's leader can't change
            // its session. (-1: see `session_members`.)
            Leader::Recorded { start_time, .. } => now.is_some_and(|(session, now)| {
                session != -1 && (session != i64::from(self.sid) || now.born != *start_time)
            }),
        })
    }

    /// Whoever is left, not counting a leader that only waits to be let go.
    /// For the proof see [`look_at_all`]. An error if it isn't finished when
    /// time runs out.
    #[cfg(target_os = "macos")]
    fn look(&mut self, until: Deadline) -> io::Result<Look> {
        at_step(Step::Look);
        let pinned = self.is_pinned();
        until.check()?;
        // Asked before listing: a shell that had exited by then can't start a
        // process that the listing would miss.
        let (except, shell_runs, recorded) = match &self.leader {
            Leader::Own(shell) => {
                // Another process has the number, so it was free in between.
                if !pinned && shell.handle.as_ref().is_some_and(Process::was_replaced) {
                    return Ok(Look {
                        members: Vec::new(),
                        proof: Proof::Empty,
                    });
                }
                let exited = pinned && shell.exit()?.is_some();
                let still_pinned = pinned && !shell.is_reaped();
                (
                    (still_pinned && exited).then_some(self.sid),
                    still_pinned && !exited,
                    false,
                )
            }
            Leader::Recorded { start_time, .. } => {
                // Another process has the number, so it was free in between.
                let now = libc::pid_t::try_from(self.sid)
                    .ok()
                    .and_then(|pid| crate::supervise::macos_start_time(pid).ok().flatten());
                if !pinned && now.is_some_and(|now| now != *start_time) {
                    return Ok(Look {
                        members: Vec::new(),
                        proof: Proof::Empty,
                    });
                }
                (pinned.then_some(self.sid), false, true)
            }
        };
        let sid = self.sid;
        let mut system = System::new(Xnu, sid, self.leader_id, until);
        let mut look = look_at_all(&mut system, &mut self.outside, except, until)?;
        look.members.sort_by_key(|member| member.pid != self.sid);
        let first = look.members.first();
        if shell_runs && first.is_none_or(|first| first.pid != self.sid) {
            look.members.insert(0, exiting(self.sid));
            look.proof = Proof::None;
        }
        if recorded && pinned && look.proof == Proof::Empty {
            // Nobody but the recorded shell is left. Now it goes too.
            self.release();
            look.proof = Proof::None;
        }
        Ok(look)
    }

    /// `SIGHUP` to every member, then `SIGCONT`, without which a stopped
    /// process wouldn't see it. Whoever isn't reached in time isn't told.
    fn hang_up(&mut self, until: Deadline) -> io::Result<()> {
        const SIGNALS: [libc::c_int; 2] = [libc::SIGHUP, libc::SIGCONT];
        let look = self.look(until);
        if until.has_passed() {
            return Ok(());
        }
        let members = look?.members;
        #[cfg(target_os = "linux")]
        if !can_signal_members() {
            self.signal_shells_group(&SIGNALS, until);
            return Ok(());
        }
        for member in &members {
            if until.has_passed() {
                break;
            }
            self.signal(member, &SIGNALS, until);
        }
        Ok(())
    }

    /// Sends `signals` to `member` if it is still that process and in this
    /// session. Failures are left to show as a session that doesn't empty.
    fn signal(&self, member: &Member, signals: &[libc::c_int], until: Deadline) {
        signal_member(self.sid, member, signals, until, || self.is_pinned());
    }

    /// [`Shell::signal_group`]. Nobody's if the shell isn't this process's.
    #[cfg(target_os = "linux")]
    fn signal_shells_group(&self, signals: &[libc::c_int], until: Deadline) {
        if let Leader::Own(shell) = &self.leader {
            shell.signal_group(signals, until);
        }
    }

    /// Waits for the session to empty, and says whether it did. With `kill`,
    /// every member found on the way gets `SIGKILL`.
    ///
    /// It never says so without proof ([`Session::look`]), nor once time has
    /// run out: whatever it was doing then, it looks at nobody and signals
    /// nobody any more. A leader that hasn't been let go by then still pins the
    /// session's id, so a later close can go on.
    fn wait_until_empty(&mut self, until: Deadline, kill: bool) -> io::Result<bool> {
        const LONGEST_PAUSE: Duration = Duration::from_millis(50);
        /// On Linux the leader is let go, and the kernel asked for the proof,
        /// after this many looks in a row that saw nobody. One isn't enough: a
        /// process can be missed for an instant ([`session_members`]), and then
        /// it can't be killed any more. Whoever stays and is shown by `/proc`
        /// isn't missed every time. A hidden process, or a chain of processes
        /// that each live for an instant, couldn't be signalled anyway. If
        /// there is one, the number stays taken, and the answer is no.
        #[cfg(target_os = "linux")]
        const LOOKS_THAT_SAW_NOBODY: u32 = 5;
        #[cfg(target_os = "linux")]
        let mut unseen = 0;
        let mut pause = Duration::from_millis(2);
        while !until.has_passed() {
            let look = self.look(until);
            if until.has_passed() {
                break;
            }
            let look = look?;
            match look.proof {
                Proof::Empty => return Ok(true),
                // Nobody to wait for, and waiting won't bring a proof.
                #[cfg(any(target_os = "macos", test))]
                Proof::Impossible if look.members.is_empty() => return Ok(false),
                _ => {}
            }
            if kill {
                #[cfg(target_os = "linux")]
                self.signal_shells_group(&[libc::SIGKILL], until);
                for member in &look.members {
                    if until.has_passed() {
                        return Ok(false);
                    }
                    self.signal(member, &[libc::SIGKILL], until);
                }
            }
            self.discard_output(until);
            #[cfg(target_os = "linux")]
            if !look.members.is_empty() {
                unseen = 0;
            } else if self.is_pinned() {
                unseen += 1;
                if unseen >= LOOKS_THAT_SAW_NOBODY {
                    // Nobody to wait for, or no time left to ask the kernel
                    // after the leader is gone.
                    if !kill || until.has_passed() {
                        return Ok(false);
                    }
                    self.release();
                    if !self.is_pinned() {
                        // Asked at once.
                        continue;
                    }
                }
            }
            if look.members.is_empty() {
                // Nobody was seen, only without proof: look again soon.
                pause = Duration::from_millis(1);
            }
            std::thread::sleep(pause.min(until.left()));
            pause = (pause * 2).min(LONGEST_PAUSE);
        }
        Ok(false)
    }

    /// On macOS a session leader's exit waits until its terminal's output has
    /// been read (`ttywait` in XNU's `proc_exit`). The processes have had
    /// their grace period and are being killed, so a reader that has stopped
    /// doesn't get to hold that up. If nobody has the terminal open here any
    /// more, its output is gone already.
    fn discard_output(&self, until: Deadline) {
        let Leader::Own(shell) = &self.leader else {
            return;
        };
        if !cfg!(target_os = "macos") {
            return;
        }
        let Some(master) = shell.master.upgrade() else {
            return;
        };
        let mut sink = [0u8; 4096];
        // Non-blocking, so this ends when there is nothing to read. Bounded
        // because a process that can't be killed may go on writing.
        for _ in 0..256 {
            if until.has_passed() {
                break;
            }
            match master.get_ref().read(&mut sink) {
                Ok(n) if n > 0 => {}
                Err(err) if err.kind() == io::ErrorKind::Interrupted => {}
                _ => break,
            }
        }
    }
}

/// The shell when it isn't listed but hasn't finished exiting.
fn exiting(sid: u32) -> Member {
    Member {
        pid: sid,
        born: 0,
        dead: true,
    }
}

/// The points of a close at which a test can change what comes next.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Step {
    /// The shell with this pid has started and hasn't been looked at yet.
    Spawned(u32),
    /// Its identity was looked up, and it hasn't been confirmed yet that it is
    /// still there.
    Identified(u32),
    /// It was found out that something else has reaped the shell.
    Lost,
    /// A signal is about to be sent to this pid, or group if negative, by its
    /// bare number.
    ByNumber(libc::pid_t),
    Look,
    /// A scan is about to look at one more process.
    Scan,
    /// A member was found to be one and is about to be signalled.
    Checked,
    /// A member has been sent one signal.
    Signalled,
    Released,
}

#[cfg(not(test))]
fn at_step(_: Step) {}

#[cfg(test)]
use tests::at_step;

/// Where processes are looked up. Only unit tests put another folder there.
#[cfg(target_os = "linux")]
fn proc_root() -> PathBuf {
    #[cfg(test)]
    if let Some(folder) = tests::fake_proc() {
        return folder;
    }
    PathBuf::from("/proc")
}

/// Whether a pid means the same process in `/proc` as in system calls. If not,
/// nothing read there may decide whom to signal.
#[cfg(target_os = "linux")]
fn proc_is_ours() -> bool {
    crate::supervise::proc_has_our_pids(&proc_root()).unwrap_or(false)
}

/// macOS has no `/proc`, and processes are looked up by system calls.
#[cfg(target_os = "macos")]
fn proc_is_ours() -> bool {
    true
}

/// Whether a process that was found can be signalled without the risk of
/// hitting another one.
fn can_signal_members() -> bool {
    can_signal_by_handle() && proc_is_ours()
}

/// Whether [`Process::signal`] works on this system: not on macOS before 14.2.
fn can_signal_by_handle() -> bool {
    #[cfg(test)]
    if tests::refuse(tests::Refused::SignalByHandle).is_err() {
        return false;
    }
    #[cfg(target_os = "linux")]
    let can = true;
    #[cfg(target_os = "macos")]
    let can = signal_with_token().is_some();
    can
}

/// The only place that signals a bare number: the process `pid`, or the group
/// that it leads. The caller has just checked that its own unreaped child has
/// the number. Only the precondition in the module's documentation keeps that
/// true until the signal arrives.
fn signal_number(pid: u32, group: bool, signal: libc::c_int) {
    let Some(pid) = libc::pid_t::try_from(pid).ok().filter(|pid| *pid > 1) else {
        return;
    };
    let target = if group { -pid } else { pid };
    at_step(Step::ByNumber(target));
    // SAFETY: `kill` has no memory-safety preconditions.
    unsafe { libc::kill(target, signal) };
}

/// Sends `signals` to `member` if it is still that process, it is still in
/// session `sid`, and that number `is_pinned`. The order counts: the process is
/// bound first, then found in the session, and the number is asked about last,
/// so that it meant this session at the moment of the finding.
///
/// Once time has run out it goes no further, whether it was checking or
/// signalling.
fn signal_member(
    sid: u32,
    member: &Member,
    signals: &[libc::c_int],
    until: Deadline,
    is_pinned: impl Fn() -> bool,
) {
    if member.dead || member.pid <= 1 || until.has_passed() || !can_signal_members() {
        return;
    }
    if until.has_passed() {
        return;
    }
    let Some(process) = Process::open(member.pid) else {
        return;
    };
    if until.has_passed() || !process.is(member, sid, until) {
        return;
    }
    at_step(Step::Checked);
    if until.has_passed() || !is_pinned() {
        return;
    }
    for signal in signals {
        if until.has_passed() {
            return;
        }
        process.signal(*signal, Some(until));
        at_step(Step::Signalled);
    }
}

/// One process, and never a later one with its pid.
#[cfg(target_os = "linux")]
#[derive(Debug)]
struct Process(OwnedFd);

#[cfg(target_os = "linux")]
impl Process {
    /// Whoever has `pid` now.
    fn open(pid: u32) -> Option<Self> {
        #[cfg(test)]
        tests::refuse(tests::Refused::Handle).ok()?;
        let raw_pid = libc::pid_t::try_from(pid).ok().filter(|pid| *pid > 0)?;
        // SAFETY: `pidfd_open` takes a positive pid and no flags, and returns
        // a new descriptor or -1.
        let raw_fd = unsafe { libc::syscall(libc::SYS_pidfd_open, raw_pid, 0) };
        let raw_fd = libc::c_int::try_from(raw_fd).ok().filter(|fd| *fd >= 0)?;
        // SAFETY: `raw_fd` was just returned by `pidfd_open` (which sets
        // close-on-exec), is non-negative, and nothing else owns it.
        Some(Self(unsafe { OwnedFd::from_raw_fd(raw_fd) }))
    }

    /// Whether this is `member`, still in session `sid`. The listed process
    /// existed before the pidfd was opened. If it still exists now, the pidfd
    /// can't be for another one.
    fn is(&self, member: &Member, sid: u32, _until: Deadline) -> bool {
        matches!(
            read_member(member.pid),
            Ok(Some((session, now))) if session == i64::from(sid) && now.born == member.born
        )
    }

    /// Whether it still has its pid: it runs, or it hasn't been reaped.
    fn exists(&self) -> bool {
        self.signal(0, None)
    }

    /// Whether the signal was sent. One system call, which no deadline can cut
    /// short.
    fn signal(&self, signal: libc::c_int, _until: Option<Deadline>) -> bool {
        self.send(signal, 0).is_ok()
    }

    /// Signals the group that this process leads, or led: never a later group
    /// with that number, because the kernel finds it through the process's own
    /// record of it. False if the kernel can't do that (before Linux 6.9).
    fn signal_group(&self, signal: libc::c_int) -> bool {
        /// `linux/pidfd.h`. libc doesn't define it.
        const PIDFD_SIGNAL_PROCESS_GROUP: libc::c_uint = 1 << 2;
        #[cfg(test)]
        if tests::refuse(tests::Refused::GroupByHandle).is_err() {
            return false;
        }
        // An older kernel refuses every flag with `EINVAL`. Any other error is
        // about the group.
        let sent = self.send(signal, PIDFD_SIGNAL_PROCESS_GROUP);
        !matches!(sent, Err(err) if err.raw_os_error() == Some(libc::EINVAL))
    }

    fn send(&self, signal: libc::c_int, flags: libc::c_uint) -> io::Result<()> {
        // SAFETY: `self.0` is an open pidfd, and a null `siginfo_t` makes the
        // kernel fill it in as `kill` does.
        let rc = unsafe {
            libc::syscall(
                libc::SYS_pidfd_send_signal,
                self.0.as_raw_fd(),
                signal,
                std::ptr::null::<libc::siginfo_t>(),
                flags,
            )
        };
        if rc == 0 {
            Ok(())
        } else {
            Err(io::Error::last_os_error())
        }
    }
}

/// One process, and never a later one with its pid.
#[cfg(target_os = "macos")]
#[derive(Debug)]
struct Process {
    pid: libc::pid_t,
    /// [`Unique::id`].
    id: u64,
}

#[cfg(target_os = "macos")]
impl Process {
    /// Whoever has `pid` now.
    fn open(pid: u32) -> Option<Self> {
        let pid = libc::pid_t::try_from(pid).ok().filter(|pid| *pid > 0)?;
        let id = macos_unique(pid).ok().flatten()?.id;
        Some(Self { pid, id })
    }

    /// Whether this is `member`, still in session `sid`. No if time runs out.
    fn is(&self, member: &Member, sid: u32, until: Deadline) -> bool {
        self.id == member.born
            && matches!(
                look_at_process(&mut Xnu, member.pid, sid, None, until),
                Ok(Seen::Member(now)) if now.born == member.born
            )
    }

    /// Whether it still has its pid: it runs, or it hasn't been reaped.
    fn exists(&self) -> bool {
        self.has_its_pid().unwrap_or(false)
    }

    /// The same, with an error if the system doesn't say. (XNU's
    /// `proc_pidinfo` finds a zombie until it is reaped.)
    fn has_its_pid(&self) -> io::Result<bool> {
        Ok(macos_unique(self.pid)?.is_some_and(|now| now.id == self.id))
    }

    /// Whether another process has its pid now.
    fn was_replaced(&self) -> bool {
        matches!(macos_unique(self.pid), Ok(Some(now)) if now.id != self.id)
    }

    /// Whether the signal was sent. Never before macOS 14.2.
    fn signal(&self, signal: libc::c_int, until: Option<Deadline>) -> bool {
        let Some(send) = signal_with_token() else {
            return false;
        };
        signal_by_version(
            self.id,
            until,
            || macos_unique(self.pid),
            |version| {
                let mut token = AuditToken([0; 8]);
                token.0[5] = self.pid.cast_unsigned();
                token.0[7] = version.cast_unsigned();
                // SAFETY: `token` is valid for the call, which only reads it.
                // `send` has this signature (see `signal_with_token`).
                match unsafe { send(&raw mut token, signal) } {
                    0 => Ok(()),
                    code => Err(io::Error::from_raw_os_error(code)),
                }
            },
        )
    }
}

/// What the kernel numbers a process with besides its pid.
#[cfg(any(target_os = "macos", test))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Unique {
    /// Never given to another process. It stays the same across `exec`.
    id: u64,
    /// With the pid, names a process to the kernel. `exec` changes it.
    version: i32,
}

/// Signals the process `id`, given how to read who has its pid now and how to
/// signal that pid with a version. `send` fails with `ESRCH` if the pid's owner
/// has another version, so a process that takes the pid over in between isn't
/// hit. If it was only an `exec`, the new version is read and used, up to 8
/// times. Nothing is read or sent after `until`, if there is one.
#[cfg(any(target_os = "macos", test))]
fn signal_by_version(
    id: u64,
    until: Option<Deadline>,
    mut now: impl FnMut() -> io::Result<Option<Unique>>,
    mut send: impl FnMut(i32) -> io::Result<()>,
) -> bool {
    let too_late = || until.is_some_and(Deadline::has_passed);
    for _ in 0..8 {
        if too_late() {
            return false;
        }
        let version = match now() {
            Ok(Some(now)) if now.id == id => now.version,
            _ => return false,
        };
        if too_late() {
            return false;
        }
        match send(version) {
            Ok(()) => return true,
            Err(err) if err.raw_os_error() == Some(libc::ESRCH) => {}
            Err(_) => return false,
        }
    }
    false
}

/// `audit_token_t` (`mach/message.h`). The kernel reads the pid from field 5
/// and its version from field 7.
#[cfg(target_os = "macos")]
#[repr(C)]
struct AuditToken([u32; 8]);

#[cfg(target_os = "macos")]
type SignalWithToken = unsafe extern "C" fn(*mut AuditToken, libc::c_int) -> libc::c_int;

/// `int proc_signal_with_audittoken(audit_token_t *, int)` (`libproc.h`), from
/// macOS 14.2 (xnu-10002.61.3). `None` before that. It returns an error code. The
/// kernel takes a reference to the pid's owner, compares the version, and
/// signals through that reference (`psignal_by_audit_token` in XNU).
#[cfg(target_os = "macos")]
fn signal_with_token() -> Option<SignalWithToken> {
    static FOUND: std::sync::OnceLock<Option<SignalWithToken>> = std::sync::OnceLock::new();
    *FOUND.get_or_init(|| {
        // SAFETY: looks a C string up among the libraries that are loaded.
        let symbol =
            unsafe { libc::dlsym(libc::RTLD_DEFAULT, c"proc_signal_with_audittoken".as_ptr()) };
        if symbol.is_null() {
            return None;
        }
        // SAFETY: a symbol of this name is the system's function with the
        // signature above, and it stays loaded: every program uses libSystem.
        Some(unsafe { std::mem::transmute::<*mut libc::c_void, SignalWithToken>(symbol) })
    })
}

/// `None` if no process has `raw_pid`. One that hasn't been reaped has.
#[cfg(target_os = "macos")]
fn macos_unique(raw_pid: libc::pid_t) -> io::Result<Option<Unique>> {
    /// `PROC_PIDUNIQIDENTIFIERINFO` and `struct proc_uniqidentifierinfo`
    /// (XNU's `sys/proc_info.h`, the same from macOS 11 to 26). libc doesn't
    /// define them, and Apple's public headers leave them out.
    const PROC_PIDUNIQIDENTIFIERINFO: libc::c_int = 17;
    const INCLUDE_ZOMBIES: u64 = 1;
    #[repr(C)]
    struct Info {
        uuid: [u8; 16],
        unique_id: u64,
        parent_unique_id: u64,
        version: i32,
        reserved: i32,
        more_reserved: [u64; 2],
    }
    const SIZE: libc::c_int = 56;
    const { assert!(size_of::<Info>() == SIZE as usize) };
    let mut info = Info {
        uuid: [0; 16],
        unique_id: 0,
        parent_unique_id: 0,
        version: 0,
        reserved: 0,
        more_reserved: [0; 2],
    };
    // SAFETY: `info` is valid for `SIZE` bytes of writes, which is all the
    // kernel writes, and holds only integers.
    let written = unsafe {
        libc::proc_pidinfo(
            raw_pid,
            PROC_PIDUNIQIDENTIFIERINFO,
            INCLUDE_ZOMBIES,
            (&raw mut info).cast(),
            SIZE,
        )
    };
    if written == SIZE {
        return Ok(Some(Unique {
            id: info.unique_id,
            version: info.version,
        }));
    }
    if written > 0 {
        return Err(io::Error::other("short proc_uniqidentifierinfo response"));
    }
    let err = io::Error::last_os_error();
    if err.raw_os_error() == Some(libc::ESRCH) {
        Ok(None)
    } else {
        Err(err)
    }
}

/// Whether any process has `number` as its pid, its group or its session.
///
/// `F_SETOWN` says which process is to hear about a file's events. It accepts
/// any number that is taken, whoever has it, and refuses the others with
/// `ESRCH` (the kernel's `f_setown` and `find_vpid`; the same from Linux 5.11
/// to 6.18). The file is closed at once, so nobody hears anything.
#[cfg(target_os = "linux")]
fn is_taken(number: u32) -> io::Result<bool> {
    // A negative number would be about a group.
    let number = libc::c_int::try_from(number).map_err(io::Error::other)?;
    let file = File::open("/proc")?;
    // SAFETY: `file` is open, and `F_SETOWN` takes an integer.
    match check(unsafe { libc::fcntl(file.as_raw_fd(), libc::F_SETOWN, number) }) {
        Ok(_) => Ok(true),
        Err(err) if err.raw_os_error() == Some(libc::ESRCH) => Ok(false),
        Err(err) => Err(err),
    }
}

/// The processes of session `sid` that can be seen, the leader first. Missing
/// are those that `/proc` hides (`hidepid`), those that start during the look,
/// and one in the instant in which a thread other than its first calls `exec`
/// (the kernel then says -1 for its session). An error if it isn't finished
/// when time runs out.
#[cfg(target_os = "linux")]
fn session_members(sid: u32, until: Deadline) -> io::Result<Vec<Member>> {
    let mut members = Vec::new();
    for entry in std::fs::read_dir(proc_root())? {
        until.check()?;
        let name = entry?.file_name();
        let Some(pid) = name.to_str().and_then(|name| name.parse::<u32>().ok()) else {
            continue;
        };
        at_step(Step::Scan);
        if let Some((session, member)) = read_member(pid)?
            && session == i64::from(sid)
        {
            members.push(member);
        }
    }
    members.sort_by_key(|member| member.pid != sid);
    Ok(members)
}

/// What looking at one process says.
#[cfg(any(target_os = "macos", test))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Seen {
    /// In the session.
    Member(Member),
    /// The process with this [`Unique::id`] isn't in the session and never was.
    Never(u64),
    /// It leads another session now. It may have been a member until a moment
    /// ago, and left with `setsid`.
    Outside(u64),
    /// It has exited and starts nothing any more, and it may have been a
    /// member.
    Exited(u64),
    /// Gone, or on its way: whose it was can't be told any more.
    Vanished,
    /// There, but the system won't say whose it is. Looking again won't help.
    Refused,
}

/// A process that was found not to be a member.
#[cfg(any(target_os = "macos", test))]
#[derive(Debug, Clone, Copy)]
struct Outsider {
    /// [`Unique::id`].
    id: u64,
    /// It was never a member ([`Seen::Never`]) or has exited, so it needn't be
    /// looked at again.
    for_good: bool,
}

/// The pids of all processes.
#[cfg(any(target_os = "macos", test))]
struct Listing {
    /// Best first those that will be gone soonest.
    pids: Vec<u32>,
    /// Every process that was there at the moment of the list is in it.
    whole: bool,
}

/// What [`look_at_all`] asks the system.
#[cfg(any(target_os = "macos", test))]
trait Processes {
    /// All processes there are at one moment.
    fn list(&mut self) -> io::Result<Listing>;
    /// The [`Unique::id`] of whoever has `pid` now, also if it has exited.
    fn id(&mut self, pid: u32) -> io::Result<Option<u64>>;
    fn look_at(&mut self, pid: u32) -> io::Result<Seen>;
    /// Whether process `id`, which was just seen with `pid`, had it already at
    /// the moment of the last list. No if that can't be told.
    fn was_listed(&mut self, pid: u32, id: u64) -> io::Result<bool>;
}

/// Looks at every process until no member can have been missed. `except` is
/// the pid of a leader that starts nothing. For macOS, where a list is one
/// moment's and nothing better is known; compiled elsewhere for its tests.
///
/// **A whole list is proof if every process in it was outside the session at
/// the moment of the list.** Then the session had no member, and without one
/// it gets no new one. Two things show that about a process:
///
/// - **It was never a member** ([`Seen::Never`]; [`look_at_process`] says how
///   that is known). It doesn't matter when this is found out, so it can be
///   after the list. It must be the process that was listed, though, and not a
///   later one with its pid: that one says nothing about a member that had the
///   pid before ([`Processes::was_listed`]).
/// - **It had been found outside before the list was made,** and it is the same
///   process now. If it only leads another session, it must still do so.
///
/// Any other process that is found outside *after* the list says nothing about
/// the moment of the list: a member may have started another process and then
/// left with `setsid`, or exited. So then there is another list.
///
/// During a build nearly every list has new processes. Most were never members.
/// Another list is needed for those that are gone before they are looked at,
/// that lead a session, that have exited and leave nobody in their group to
/// ask, or whose start isn't told (another user's, and all under Rosetta). New
/// processes are looked at first, so that few are gone. A round takes about a
/// millisecond, so there is normally time for hundreds.
///
/// It wrongly says empty if one of these system calls outlasts every look:
/// - **`fork`** (CR-35). The child gets its parent's session early, but is in no
///   list until the end. If another thread of the parent calls `setsid` or
///   `exit` in between, nobody is seen in the session.
/// - **`setpgid`** for a process, by itself or its parent, **or its own `exec`**,
///   if it calls `setsid` meanwhile. That is undone: the process is back in the
///   old session. So a leader is looked at after each list, not only once.
///
/// An error if it isn't finished when time runs out.
#[cfg(any(target_os = "macos", test))]
fn look_at_all(
    processes: &mut impl Processes,
    outside: &mut HashMap<u32, Outsider>,
    except: Option<u32>,
    until: Deadline,
) -> io::Result<Look> {
    const ROUNDS: usize = 64;
    for round in 0..ROUNDS {
        until.check()?;
        let listing = processes.list()?;
        let mut all_known = listing.whole;
        let mut members = Vec::new();
        let mut refused = false;
        let pids = listing.pids.into_iter();
        let mut queue: VecDeque<_> = pids.map(|pid| (pid, None)).collect();
        while let Some((pid, before)) = queue.pop_front() {
            if Some(pid) == except {
                continue;
            }
            // Those that are known wait: the new ones may be gone soon.
            if before.is_none()
                && let Some(known) = outside.get(&pid)
            {
                queue.push_back((pid, Some(*known)));
                continue;
            }
            // This list is no proof. The first one was gone through all the
            // same, for members. From then on the next list comes at once.
            if before.is_some() && !all_known && round > 0 {
                break;
            }
            until.check()?;
            at_step(Step::Scan);
            if let Some(Outsider { id, for_good: true }) = before
                && processes.id(pid)? == Some(id)
            {
                continue;
            }
            until.check()?;
            let seen = processes.look_at(pid)?;
            let was_known = |id| before.is_some_and(|before| before.id == id);
            match seen {
                Seen::Never(id) => {
                    let for_good = true;
                    outside.insert(pid, Outsider { id, for_good });
                    // Not asked if this list is no proof anyway.
                    all_known = all_known && (was_known(id) || processes.was_listed(pid, id)?);
                }
                Seen::Outside(id) => {
                    let for_good = false;
                    outside.insert(pid, Outsider { id, for_good });
                    all_known &= was_known(id);
                }
                Seen::Exited(id) => {
                    let for_good = true;
                    outside.insert(pid, Outsider { id, for_good });
                    all_known = false;
                }
                Seen::Vanished => {
                    outside.remove(&pid);
                    all_known = false;
                }
                Seen::Refused => {
                    outside.remove(&pid);
                    refused = true;
                }
                Seen::Member(member) => {
                    outside.remove(&pid);
                    members.push(member);
                }
            }
        }
        // Whoever was seen answers the question already, and so does a
        // refusal.
        let proof = if refused {
            Proof::Impossible
        } else if !members.is_empty() {
            Proof::None
        } else if all_known {
            Proof::Empty
        } else {
            continue;
        };
        return Ok(Look { members, proof });
    }
    Ok(Look {
        members: Vec::new(),
        proof: Proof::None,
    })
}

/// The session and state of process `pid`, or `None` if there is none or
/// `/proc` refuses to show it (`hidepid=1`).
#[cfg(target_os = "linux")]
fn read_member(pid: u32) -> io::Result<Option<(i64, Member)>> {
    match std::fs::read(proc_root().join(format!("{pid}/stat"))) {
        Ok(stat) => parse_member(pid, &stat).map(Some),
        Err(err)
            if matches!(
                err.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::PermissionDenied
            ) || err.raw_os_error() == Some(libc::ESRCH) =>
        {
            Ok(None)
        }
        Err(err) => Err(err),
    }
}

/// Parses `/proc/<pid>/stat`. Unlike the parser in [`crate::supervise`], it
/// reads every process on the machine, so it takes bytes (a process name can
/// be any) and a session of -1 (see [`session_members`]).
#[cfg(target_os = "linux")]
fn parse_member(pid: u32, stat: &[u8]) -> io::Result<(i64, Member)> {
    fn bad() -> io::Error {
        io::Error::new(io::ErrorKind::InvalidData, "malformed /proc/<pid>/stat")
    }
    let name_end = stat
        .iter()
        .rposition(|byte| *byte == b')')
        .ok_or_else(bad)?;
    let fields: Vec<&str> = std::str::from_utf8(&stat[name_end + 1..])
        .map_err(|_| bad())?
        .split_ascii_whitespace()
        .collect();
    // Field 3 of proc(5) is the first one after the name.
    let field = |number: usize| fields.get(number - 3).copied().ok_or_else(bad);
    let session: i64 = field(6)?.parse().map_err(|_| bad())?;
    let threads: u64 = field(20)?.parse().map_err(|_| bad())?;
    let start_time: u64 = field(22)?.parse().map_err(|_| bad())?;
    // A first thread that has exited is `Z` while others still run.
    let dead = match field(3)? {
        "X" | "x" => true,
        "Z" => threads <= 1,
        _ => false,
    };
    Ok((
        session,
        Member {
            pid,
            born: start_time,
            dead,
        },
    ))
}

/// The single questions that macOS's kernel answers. Each answer is about
/// whoever has the pid at that moment, and `None` if nobody has it.
#[cfg(any(target_os = "macos", test))]
trait Kernel {
    /// The list, and what the kernel's clock said just before it was made, or 0
    /// if that can't be told.
    fn list(&mut self, until: Deadline) -> io::Result<(Listing, u64)>;
    /// [`Unique::id`], also of a process that has exited.
    fn unique_id(&mut self, pid: u32) -> io::Result<Option<u64>>;
    /// `None` also if the process has exited.
    fn session(&mut self, pid: u32) -> io::Result<Option<u32>>;
    /// Whether it is there but has exited or is being torn down.
    fn is_past_exit(&mut self, pid: u32) -> io::Result<bool>;
    /// The process group, also of a process that has exited.
    fn group(&mut self, pid: u32) -> io::Result<Option<u32>>;
    fn members_of_group(&mut self, group: u32) -> io::Result<Vec<u32>>;
    /// What the kernel's clock said when the process was started, just after it
    /// got its pid. An error for most other users' processes.
    fn born(&mut self, pid: u32) -> io::Result<Option<u64>>;
}

/// Looks at one process. Exited processes have no session here, so no member
/// is `dead`. An error if it isn't finished when time runs out.
///
/// `leader` is the [`Unique::id`] of the session's leader, if it is known.
///
/// **How it is known that a process was never a member.** It gets its session
/// from its parent in the same step in which it gets its pid. After that only
/// `setsid` changes it, which makes it the leader of a new session with its own
/// pid as the number (XNU's `forkproc` and `enterpgrp`; `POSIX_SPAWN_SETSID` is
/// a `setsid` in the new process). At most that is undone, and it is back in
/// the session it came from ([`look_at_all`]). So these were never members:
///
/// - **Whoever is older than the session's leader.** The members are the leader
///   and what descends from it, and the kernel counts [`Unique::id`] up.
/// - **Whoever is in another session and doesn't lead it.** That is the session
///   it got at the start.
/// - **Whoever has exited, if its group belongs to such a session.** The kernel
///   doesn't tell the session of an exited process, but still its group, and a
///   group is in one session all its life ([`session_of_group`]).
///
/// The parent's id, which the kernel tells too, doesn't help: after an `exec`
/// it is that of the present parent, so launchd's for an orphan.
///
/// The calls aren't one step, so the id is read before and after them. A pid is
/// kept until its process is reaped, and an id is never given twice, so all the
/// answers in between are about this process.
#[cfg(any(target_os = "macos", test))]
fn look_at_process(
    kernel: &mut impl Kernel,
    pid: u32,
    sid: u32,
    leader: Option<u64>,
    until: Deadline,
) -> io::Result<Seen> {
    let mut look = || -> io::Result<Seen> {
        let Some(id) = kernel.unique_id(pid)? else {
            return Ok(Seen::Vanished);
        };
        if leader.is_some_and(|leader| id < leader) {
            return Ok(Seen::Never(id));
        }
        until.check()?;
        let session = kernel.session(pid)?;
        until.check()?;
        let seen = match session {
            Some(session) if session == sid => {
                if kernel.is_past_exit(pid)? {
                    Seen::Exited(id)
                } else {
                    Seen::Member(Member {
                        pid,
                        born: id,
                        dead: false,
                    })
                }
            }
            Some(session) if session == pid => Seen::Outside(id),
            Some(_) => Seen::Never(id),
            None if !kernel.is_past_exit(pid)? => Seen::Vanished,
            None => match session_of_group(kernel, pid, until)? {
                Some(session) if session != sid && session != pid => Seen::Never(id),
                _ => Seen::Exited(id),
            },
        };
        until.check()?;
        let same = kernel.unique_id(pid)? == Some(id);
        Ok(if same { seen } else { Seen::Vanished })
    };
    match look() {
        Err(err) if err.kind() == io::ErrorKind::PermissionDenied => Ok(Seen::Refused),
        seen => seen,
    }
}

/// The session of the group that `pid` is in, where `pid` has exited and hasn't
/// been reaped. `None` if nobody else in the group can tell.
///
/// `pid` keeps the group in being all the time, so its number can't come to
/// mean another one. Somebody else in it is asked for their session just after
/// they were seen in the group. In between they may have left both with
/// `setsid`. Then they lead a session, and the group isn't the one that has
/// their pid as its number: a process can't call `setsid` while there is such a
/// group.
#[cfg(any(target_os = "macos", test))]
fn session_of_group(
    kernel: &mut impl Kernel,
    pid: u32,
    until: Deadline,
) -> io::Result<Option<u32>> {
    until.check()?;
    let Some(group) = kernel.group(pid)? else {
        return Ok(None);
    };
    until.check()?;
    for other in kernel.members_of_group(group)? {
        if other == pid {
            continue;
        }
        until.check()?;
        let Some(id) = kernel.unique_id(other)? else {
            continue;
        };
        until.check()?;
        if kernel.group(other)? != Some(group) {
            continue;
        }
        until.check()?;
        let Some(session) = kernel.session(other)? else {
            continue;
        };
        let has_left = session == other && group != other;
        if has_left {
            continue;
        }
        until.check()?;
        if kernel.unique_id(other)? != Some(id) {
            continue;
        }
        until.check()?;
        let still_there = kernel.group(pid)? == Some(group);
        return Ok(still_there.then_some(session));
    }
    Ok(None)
}

/// [`Processes`] by asking a [`Kernel`] about session `sid`.
#[cfg(any(target_os = "macos", test))]
struct System<K> {
    kernel: K,
    sid: u32,
    /// The [`Unique::id`] of the session's leader, if it is known.
    leader: Option<u64>,
    until: Deadline,
    /// What the kernel's clock said just before the last list was made.
    listed: u64,
}

#[cfg(any(target_os = "macos", test))]
impl<K: Kernel> System<K> {
    fn new(kernel: K, sid: u32, leader: Option<u64>, until: Deadline) -> Self {
        Self {
            kernel,
            sid,
            leader,
            until,
            listed: 0,
        }
    }
}

#[cfg(any(target_os = "macos", test))]
impl<K: Kernel> Processes for System<K> {
    fn list(&mut self) -> io::Result<Listing> {
        let (listing, listed) = self.kernel.list(self.until)?;
        self.listed = listed;
        Ok(listing)
    }

    fn id(&mut self, pid: u32) -> io::Result<Option<u64>> {
        unless_refused(self.kernel.unique_id(pid))
    }

    fn look_at(&mut self, pid: u32) -> io::Result<Seen> {
        look_at_process(&mut self.kernel, pid, self.sid, self.leader, self.until)
    }

    /// A process that is older than the leader was there before any list. Any
    /// other had its pid if it was started before the list was asked for. The
    /// one that has the pid is asked when it was started, and then once more
    /// who it is.
    fn was_listed(&mut self, pid: u32, id: u64) -> io::Result<bool> {
        if self.leader.is_some_and(|leader| id < leader) {
            return Ok(true);
        }
        self.until.check()?;
        let born = unless_refused(self.kernel.born(pid))?;
        if born.is_none_or(|born| born >= self.listed) {
            return Ok(false);
        }
        self.until.check()?;
        Ok(self.id(pid)? == Some(id))
    }
}

/// `None` as well if the system refuses to say.
#[cfg(any(target_os = "macos", test))]
fn unless_refused<T>(answer: io::Result<Option<T>>) -> io::Result<Option<T>> {
    match answer {
        Err(err) if err.kind() == io::ErrorKind::PermissionDenied => Ok(None),
        answer => answer,
    }
}

/// The kernel of this Mac.
#[cfg(target_os = "macos")]
struct Xnu;

/// What was read in XNU is in 12377.121.6 (macOS 26) and 10002.61.3 (14.2).
#[cfg(target_os = "macos")]
impl Kernel for Xnu {
    /// The kernel makes the list in one go, under the lock that also covers
    /// starting and reaping (`proc_listpids`), so it is one moment's. But it
    /// chooses the list's size just before, and the newest come first: if many
    /// start in between, the oldest are cut off. launchd is the oldest of all.
    /// After it come those that have exited, which are gone soonest.
    fn list(&mut self, until: Deadline) -> io::Result<(Listing, u64)> {
        let (pids, listed) = macos_pids(until)?;
        let mut pids: Vec<u32> = pids
            .into_iter()
            // 0 is the kernel, and `getsid(0)` would be about this process.
            .filter_map(|pid| u32::try_from(pid).ok().filter(|pid| *pid > 0))
            .collect();
        let launchd = pids.iter().position(|pid| *pid == 1);
        if let Some(launchd) = launchd {
            pids.rotate_left(launchd + 1);
        }
        let whole = launchd.is_some();
        Ok((Listing { pids, whole }, listed))
    }

    fn unique_id(&mut self, pid: u32) -> io::Result<Option<u64>> {
        Ok(macos_unique(raw(pid)?)?.map(|unique| unique.id))
    }

    fn session(&mut self, pid: u32) -> io::Result<Option<u32>> {
        macos_session(raw(pid)?)
    }

    fn is_past_exit(&mut self, pid: u32) -> io::Result<bool> {
        crate::supervise::macos_is_past_exit(raw(pid)?)
    }

    fn group(&mut self, pid: u32) -> io::Result<Option<u32>> {
        macos_group(raw(pid)?)
    }

    fn members_of_group(&mut self, group: u32) -> io::Result<Vec<u32>> {
        macos_pids_of_group(group)
    }

    fn born(&mut self, pid: u32) -> io::Result<Option<u64>> {
        macos_born(raw(pid)?)
    }
}

#[cfg(target_os = "macos")]
fn raw(pid: u32) -> io::Result<libc::pid_t> {
    libc::pid_t::try_from(pid).map_err(io::Error::other)
}

#[cfg(target_os = "macos")]
unsafe extern "C" {
    /// `mach/mach_time.h`. (libc's is deprecated in favour of another crate.)
    safe fn mach_absolute_time() -> u64;
}

/// The clock that [`macos_born`] tells the time by. 0, before every birth, if
/// this process can't read it: a program for Intel on Apple silicon gets
/// another scale from `mach_absolute_time` (measured on macOS 27.0.1), on which
/// every birth would seem long ago.
#[cfg(target_os = "macos")]
fn macos_clock() -> u64 {
    if is_translated() {
        0
    } else {
        mach_absolute_time()
    }
}

/// Whether this process runs under Rosetta. Yes as well if that can't be told.
#[cfg(target_os = "macos")]
fn is_translated() -> bool {
    let mut translated: libc::c_int = 1;
    let mut size = size_of::<libc::c_int>();
    // SAFETY: the name ends in NUL, and the kernel writes at most `size` bytes
    // into `translated`.
    let failed = unsafe {
        libc::sysctlbyname(
            c"sysctl.proc_translated".as_ptr(),
            (&raw mut translated).cast(),
            &raw mut size,
            std::ptr::null_mut(),
            0,
        )
    };
    if failed == 0 {
        translated != 0
    } else {
        // An Intel Mac doesn't know the name.
        io::Error::last_os_error().raw_os_error() != Some(libc::ENOENT)
    }
}

/// The process group of process `raw_pid`, or `None` if there is none. An
/// exited one keeps its group until it is reaped (XNU's `reap_child_locked`),
/// but `getpgid` doesn't find it.
#[cfg(target_os = "macos")]
fn macos_group(raw_pid: libc::pid_t) -> io::Result<Option<u32>> {
    const INCLUDE_ZOMBIES: u64 = 1;
    let size = size_of::<libc::proc_bsdshortinfo>();
    // SAFETY: `proc_bsdshortinfo` holds only integers and an array of them, so
    // zero is a valid value, and `proc_pidinfo` writes at most `size` bytes.
    let (written, info) = unsafe {
        let mut info: libc::proc_bsdshortinfo = std::mem::zeroed();
        let written = libc::proc_pidinfo(
            raw_pid,
            libc::PROC_PIDT_SHORTBSDINFO,
            INCLUDE_ZOMBIES,
            (&raw mut info).cast(),
            size as libc::c_int,
        );
        (written, info)
    };
    if written <= 0 {
        return none_if_gone(io::Error::last_os_error());
    }
    if (written as usize) < size {
        return Err(io::Error::other("short proc_bsdshortinfo response"));
    }
    Ok(Some(info.pbsi_pgid))
}

/// The processes of a group that the kernel lists, exited ones too. Some may be
/// missing if there are many: the list is only used to find somebody to ask.
#[cfg(target_os = "macos")]
fn macos_pids_of_group(group: u32) -> io::Result<Vec<u32>> {
    /// `sys/proc_info.h`; libc doesn't define it.
    const PROC_PGRP_ONLY: u32 = 2;
    let mut pids: [libc::pid_t; 256] = [0; 256];
    // SAFETY: `pids` is valid for as many bytes of writes as it has, which is
    // all the kernel writes, and any bit pattern is a valid `pid_t`.
    let bytes = unsafe {
        libc::proc_listpids(
            PROC_PGRP_ONLY,
            group,
            pids.as_mut_ptr().cast(),
            size_of_val(&pids) as libc::c_int,
        )
    };
    let bytes = usize::try_from(bytes).map_err(|_| io::Error::last_os_error())?;
    let count = bytes / size_of::<libc::pid_t>();
    let pids = pids.iter().take(count);
    Ok(pids.filter_map(|pid| u32::try_from(*pid).ok()).collect())
}

/// When process `raw_pid` was started, on the clock of `mach_absolute_time`, or
/// `None` if there is none. The kernel reads the clock after it has given the
/// process its pid and before it shows it to anybody (XNU's `forkproc`), and
/// keeps the value over an `exec` and until the process is reaped. Another
/// user's process is an error, `EPERM`.
#[cfg(target_os = "macos")]
fn macos_born(raw_pid: libc::pid_t) -> io::Result<Option<u64>> {
    // SAFETY: `rusage_info_v0` holds only integers and an array of them, so
    // zero is a valid value, and the kernel writes one for this flavor.
    let (failed, info) = unsafe {
        let mut info: libc::rusage_info_v0 = std::mem::zeroed();
        let failed = libc::proc_pid_rusage(raw_pid, libc::RUSAGE_INFO_V0, (&raw mut info).cast());
        (failed, info)
    };
    if failed != 0 {
        return none_if_gone(io::Error::last_os_error());
    }
    // 0 would be a kernel that doesn't fill it in.
    Ok(Some(info.ri_proc_start_abstime).filter(|born| *born > 0))
}

#[cfg(target_os = "macos")]
fn none_if_gone<T>(err: io::Error) -> io::Result<Option<T>> {
    if err.raw_os_error() == Some(libc::ESRCH) {
        Ok(None)
    } else {
        Err(err)
    }
}

/// All pids, and the time just before the kernel was asked for them.
#[cfg(target_os = "macos")]
fn macos_pids(until: Deadline) -> io::Result<(Vec<libc::pid_t>, u64)> {
    // SAFETY: without a buffer, `proc_listallpids` only returns how many
    // processes there are.
    let count = unsafe { libc::proc_listallpids(std::ptr::null_mut(), 0) };
    let mut capacity = usize::try_from(count).unwrap_or(0) + 256;
    loop {
        until.check()?;
        let mut pids: Vec<libc::pid_t> = vec![0; capacity];
        let bytes = libc::c_int::try_from(std::mem::size_of_val(pids.as_slice()))
            .map_err(|_| io::Error::other("too many processes to list"))?;
        let listed = macos_clock();
        // SAFETY: `pids` is valid for `bytes` bytes of writes, which is all
        // the kernel writes, and any bit pattern is a valid `pid_t`.
        let count = unsafe { libc::proc_listallpids(pids.as_mut_ptr().cast(), bytes) };
        let count = match usize::try_from(count) {
            Ok(count) if count > 0 => count,
            _ => return Err(io::Error::last_os_error()),
        };
        // A full buffer may have left some out.
        if count < capacity {
            pids.truncate(count);
            return Ok((pids, listed));
        }
        capacity *= 2;
    }
}

/// The session of process `raw_pid`, or `None` if it has exited.
#[cfg(target_os = "macos")]
fn macos_session(raw_pid: libc::pid_t) -> io::Result<Option<u32>> {
    // SAFETY: `getsid` only reads kernel state.
    let session = unsafe { libc::getsid(raw_pid) };
    if let Ok(session) = u32::try_from(session) {
        return Ok(Some(session));
    }
    none_if_gone(io::Error::last_os_error())
}

// ---------------------------------------------------------------------------
// The pseudo-terminal
// ---------------------------------------------------------------------------

// `portable-pty` isn't used (change request CR-31). It marks the terminal's
// descriptors close-on-exec only after opening them, so a process started
// meanwhile on another thread (an agent, a check) could inherit the user's
// terminal. Its spawn also closes the pipe that reports a failed `exec`.

/// Opens a terminal of the given size: Atrium's side and the shell's side.
/// Both are close-on-exec from the start.
fn open_terminal(cols: u16, rows: u16) -> io::Result<(File, OwnedFd)> {
    let master = File::from(open_master()?);
    // SAFETY: `master` is an open pseudo-terminal master.
    check(unsafe { libc::grantpt(master.as_raw_fd()) })?;
    // SAFETY: as above.
    check(unsafe { libc::unlockpt(master.as_raw_fd()) })?;
    let shell_side = open_shell_side(&master)?;
    set_size(&master, cols, rows)?;
    Ok((master, shell_side))
}

fn check(rc: libc::c_int) -> io::Result<libc::c_int> {
    if rc == -1 {
        Err(io::Error::last_os_error())
    } else {
        Ok(rc)
    }
}

const TERMINAL_FLAGS: libc::c_int = libc::O_RDWR | libc::O_NOCTTY | libc::O_CLOEXEC;

/// Opened by path: `posix_openpt` does the same, but POSIX doesn't promise
/// that it takes `O_CLOEXEC`.
fn open_master() -> io::Result<OwnedFd> {
    // SAFETY: the path is a C string literal.
    let fd = check(unsafe { libc::open(c"/dev/ptmx".as_ptr(), TERMINAL_FLAGS) })?;
    // SAFETY: `open` just returned this descriptor; nothing else owns it.
    Ok(unsafe { OwnedFd::from_raw_fd(fd) })
}

#[cfg(target_os = "linux")]
fn open_shell_side(master: &File) -> io::Result<OwnedFd> {
    // SAFETY: `TIOCGPTPEER` takes open flags as its argument and returns a new
    // descriptor for the other side of this master.
    let fd = check(unsafe { libc::ioctl(master.as_raw_fd(), libc::TIOCGPTPEER, TERMINAL_FLAGS) })?;
    // SAFETY: the kernel just returned this descriptor; nothing else owns it.
    Ok(unsafe { OwnedFd::from_raw_fd(fd) })
}

#[cfg(target_os = "macos")]
fn open_shell_side(master: &File) -> io::Result<OwnedFd> {
    // `ptsname` without its shared buffer. `TIOCPTYGNAME` writes a C string
    // of at most 128 bytes (`sys/ttycom.h`).
    let mut name = [0u8; 128];
    // SAFETY: `name` has the 128 bytes that the request writes.
    check(unsafe {
        libc::ioctl(
            master.as_raw_fd(),
            libc::c_ulong::from(libc::TIOCPTYGNAME),
            name.as_mut_ptr(),
        )
    })?;
    let name = CStr::from_bytes_until_nul(&name)
        .map_err(|_| io::Error::other("terminal name isn't terminated"))?;
    // SAFETY: `name` is a C string that outlives the call.
    let fd = check(unsafe { libc::open(name.as_ptr(), TERMINAL_FLAGS) })?;
    // SAFETY: `open` just returned this descriptor; nothing else owns it.
    Ok(unsafe { OwnedFd::from_raw_fd(fd) })
}

fn set_size(master: &File, cols: u16, rows: u16) -> io::Result<()> {
    let size = libc::winsize {
        ws_row: rows,
        ws_col: cols,
        ws_xpixel: 0,
        ws_ypixel: 0,
    };
    // SAFETY: `TIOCSWINSZ` reads one `winsize`, which outlives the call.
    check(unsafe { libc::ioctl(master.as_raw_fd(), libc::TIOCSWINSZ, &raw const size) })?;
    Ok(())
}

fn set_nonblocking(master: &File) -> io::Result<()> {
    // SAFETY: reads the status flags of an open descriptor.
    let flags = check(unsafe { libc::fcntl(master.as_raw_fd(), libc::F_GETFL) })?;
    // SAFETY: sets the status flags of an open descriptor.
    check(unsafe { libc::fcntl(master.as_raw_fd(), libc::F_SETFL, flags | libc::O_NONBLOCK) })?;
    Ok(())
}

// ---------------------------------------------------------------------------
// In the child, between `fork` and `exec`: async-signal-safe calls only
// ---------------------------------------------------------------------------

#[cfg(target_os = "linux")]
const LAST_SIGNAL: libc::c_int = 64;
#[cfg(target_os = "macos")]
const LAST_SIGNAL: libc::c_int = 31;

#[cfg(target_os = "linux")]
const TAKE_TERMINAL: libc::c_ulong = libc::TIOCSCTTY;
#[cfg(target_os = "macos")]
const TAKE_TERMINAL: libc::c_ulong = libc::TIOCSCTTY as libc::c_ulong;

/// Default signals, a new session, and descriptor 0 (the terminal) as its
/// controlling terminal.
fn become_session_leader() -> io::Result<()> {
    // An ignored signal stays ignored across `exec`: a daemon started from a
    // background job would pass on an ignored `SIGINT`. The ones that can't be
    // set (`SIGKILL`, `SIGSTOP`, the C library's own) answer an error.
    for signal in 1..=LAST_SIGNAL {
        // SAFETY: `signal` is async-signal-safe, and `SIG_DFL` installs no
        // handler.
        unsafe { libc::signal(signal, libc::SIG_DFL) };
    }
    // SAFETY: `sigset_t` is plain data that `sigemptyset` initializes, and
    // `sigprocmask` reads it. All are async-signal-safe.
    unsafe {
        let mut none: libc::sigset_t = std::mem::zeroed();
        libc::sigemptyset(&raw mut none);
        check(libc::sigprocmask(
            libc::SIG_SETMASK,
            &raw const none,
            std::ptr::null_mut(),
        ))?;
    }
    // SAFETY: `setsid` takes nothing. It can't fail in a forked child, which
    // leads no group.
    check(unsafe { libc::setsid() })?;
    // SAFETY: descriptor 0 is the terminal, and the argument 0 means "don't
    // take it from another session".
    check(unsafe { libc::ioctl(0, TAKE_TERMINAL, 0) })?;
    Ok(())
}

/// What the child needs to find its descriptors, allocated before `fork`.
///
/// They are marked close-on-exec and not closed, because the standard
/// library's pipe that reports a failed `exec` is one of them.
#[cfg(target_os = "linux")]
struct DescriptorList;

#[cfg(target_os = "linux")]
impl DescriptorList {
    fn new() -> io::Result<Self> {
        Ok(Self)
    }

    fn close_above_stderr_on_exec(&mut self) -> io::Result<()> {
        // SAFETY: `close_range` with `CLOEXEC` (Linux 5.11) only sets a flag
        // on this process's descriptors.
        let rc = unsafe {
            libc::syscall(
                libc::SYS_close_range,
                3 as libc::c_uint,
                libc::c_uint::MAX,
                libc::CLOSE_RANGE_CLOEXEC,
            )
        };
        if rc == -1 {
            Err(io::Error::last_os_error())
        } else {
            Ok(())
        }
    }
}

#[cfg(target_os = "macos")]
struct DescriptorList {
    infos: Vec<libc::proc_fdinfo>,
}

#[cfg(target_os = "macos")]
impl DescriptorList {
    /// More than the child can have: what this process has room for now, and
    /// space for what other threads open until `fork`.
    fn new() -> io::Result<Self> {
        const SPARE: usize = 1024;
        // SAFETY: without a buffer, `PROC_PIDLISTFDS` only returns the number
        // of bytes it needs.
        let bytes = unsafe {
            libc::proc_pidinfo(
                libc::getpid(),
                libc::PROC_PIDLISTFDS,
                0,
                std::ptr::null_mut(),
                0,
            )
        };
        let bytes = match usize::try_from(bytes) {
            Ok(bytes) if bytes > 0 => bytes,
            _ => return Err(io::Error::last_os_error()),
        };
        let empty = libc::proc_fdinfo {
            proc_fd: 0,
            proc_fdtype: 0,
        };
        let count = bytes / size_of::<libc::proc_fdinfo>() + SPARE;
        Ok(Self {
            infos: vec![empty; count],
        })
    }

    fn close_above_stderr_on_exec(&mut self) -> io::Result<()> {
        let capacity = std::mem::size_of_val(self.infos.as_slice());
        let Ok(buffer_size) = libc::c_int::try_from(capacity) else {
            return Err(io::Error::from_raw_os_error(libc::EMFILE));
        };
        // SAFETY: `infos` is valid for `buffer_size` bytes of writes, which is
        // all the kernel writes, and its fields are plain integers. Both calls
        // are bare system calls.
        let written = unsafe {
            libc::proc_pidinfo(
                libc::getpid(),
                libc::PROC_PIDLISTFDS,
                0,
                self.infos.as_mut_ptr().cast(),
                buffer_size,
            )
        };
        let written = match usize::try_from(written) {
            Ok(written) if written > 0 => written,
            _ => return Err(io::Error::last_os_error()),
        };
        // A full buffer may have left some out, and one that is missed leaks.
        if written >= capacity {
            return Err(io::Error::from_raw_os_error(libc::EMFILE));
        }
        for info in &self.infos[..written / size_of::<libc::proc_fdinfo>()] {
            if info.proc_fd > 2 {
                // SAFETY: sets a flag on a descriptor of this process.
                check(unsafe { libc::fcntl(info.proc_fd, libc::F_SETFD, libc::FD_CLOEXEC) })?;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::cell::{Cell, RefCell};
    #[cfg(target_os = "linux")]
    use std::path::Path;
    use std::rc::Rc;

    use super::*;

    type Hook = Box<dyn FnMut(Step)>;

    thread_local! {
        /// How far this thread's clock is ahead of the real one.
        static AHEAD: Cell<Duration> = const { Cell::new(Duration::ZERO) };
        static HOOK: RefCell<Option<Hook>> = const { RefCell::new(None) };
        #[cfg(target_os = "linux")]
        static FAKE_PROC: RefCell<Option<PathBuf>> = const { RefCell::new(None) };
        /// What the system is to refuse to this thread.
        static REFUSED: Cell<Option<Refused>> = const { Cell::new(None) };
        static BLOCKS_HERE: Cell<bool> = const { Cell::new(false) };
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub(super) enum Refused {
        /// The reaper's thread.
        Thread,
        /// A signal to a process through its handle, as macOS before 14.2.
        SignalByHandle,
        /// A handle to a process.
        #[cfg(target_os = "linux")]
        Handle,
        /// A signal to a group through the handle of its leader.
        #[cfg(target_os = "linux")]
        GroupByHandle,
    }

    pub(super) fn refuse(what: Refused) -> io::Result<()> {
        if REFUSED.get() == Some(what) {
            return Err(io::Error::from_raw_os_error(libc::EAGAIN));
        }
        Ok(())
    }

    /// Whether [`Pty::close`] and a drop do their work on this thread, where
    /// the hooks and the clock are, and not on one of their own.
    pub(super) fn blocks_here() -> bool {
        BLOCKS_HERE.get()
    }

    /// For tests that go through the public functions. Ends with this value.
    struct OnThisThread;

    impl OnThisThread {
        fn new() -> Self {
            BLOCKS_HERE.set(true);
            Self
        }
    }

    impl Drop for OnThisThread {
        fn drop(&mut self) {
            BLOCKS_HERE.set(false);
            REFUSED.set(None);
            HOOK.set(None);
            AHEAD.set(Duration::ZERO);
        }
    }

    pub(super) fn at_step(step: Step) {
        // Taken out meanwhile: what the hook calls may get here too.
        if let Some(mut hook) = HOOK.take() {
            hook(step);
            HOOK.set(Some(hook));
        }
    }

    #[cfg(target_os = "linux")]
    pub(super) fn fake_proc() -> Option<PathBuf> {
        FAKE_PROC.with_borrow(Clone::clone)
    }

    pub(super) fn now() -> Instant {
        Instant::now() + AHEAD.get()
    }

    /// Shells that are to look as if the kernel held them up, and how often
    /// somebody tried to reap each. For every thread.
    static HELD_UP: Mutex<Vec<(u32, u32)>> = Mutex::new(Vec::new());

    /// Each attempt takes the thread that makes it an hour, so nobody's time is
    /// enough for a second one.
    pub(super) fn is_held_up(sid: u32) -> bool {
        let mut held_up = HELD_UP.lock().unwrap();
        let found = held_up.iter_mut().find(|(it, _)| *it == sid);
        if let Some((_, attempts)) = found {
            *attempts += 1;
            AHEAD.set(AHEAD.get() + Duration::from_secs(3600));
            return true;
        }
        false
    }

    /// A deadline that no test reaches.
    fn later() -> Deadline {
        Deadline::after(Duration::from_secs(600))
    }

    /// Uses up all the time there is at the first step for which `at` says so,
    /// given the steps up to it. Ends with this value.
    struct TimeRunsOut {
        /// The steps that were taken after that.
        after: Rc<RefCell<Vec<Step>>>,
    }

    impl TimeRunsOut {
        fn when(at: impl Fn(&[Step]) -> bool + 'static) -> Self {
            let after = Rc::new(RefCell::new(Vec::new()));
            let (late, mut steps) = (Rc::clone(&after), Vec::new());
            HOOK.set(Some(Box::new(move |step| {
                if !AHEAD.get().is_zero() {
                    late.borrow_mut().push(step);
                    return;
                }
                steps.push(step);
                if at(&steps) {
                    AHEAD.set(Duration::from_secs(3600));
                }
            })));
            Self { after }
        }

        /// Puts the clock right, and returns the steps that were taken after
        /// time ran out, or `None` if it never did.
        fn end(self) -> Option<Vec<Step>> {
            (!AHEAD.get().is_zero()).then(|| self.after.take())
        }
    }

    impl Drop for TimeRunsOut {
        fn drop(&mut self) {
            HOOK.set(None);
            AHEAD.set(Duration::ZERO);
        }
    }

    /// With the integration test that looks at another process, this shows
    /// that neither side is ever inheritable: the flag is part of the `open`.
    #[test]
    fn both_sides_are_close_on_exec() {
        let (master, shell_side) = open_terminal(80, 24).expect("open terminal");
        for fd in [master.as_raw_fd(), shell_side.as_raw_fd()] {
            // SAFETY: reads the flags of an open descriptor.
            let flags = check(unsafe { libc::fcntl(fd, libc::F_GETFD) }).expect("F_GETFD");
            assert_ne!(flags & libc::FD_CLOEXEC, 0);
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn members_are_parsed_whatever_their_name() {
        // Fields 3 to 22: state, ppid, pgrp, session, tty, tpgid, flags,
        // minflt, cminflt, majflt, cmajflt, utime, stime, cutime, cstime,
        // priority, nice, num_threads, itrealvalue, starttime.
        let stat = |state: &str, session: &str, threads: &str| {
            let mut bytes = b"42 (a) S 1 (\xff\n) ".to_vec();
            bytes.extend_from_slice(
                format!("{state} 1 7 {session} 0 -1 0 0 0 0 0 0 0 0 0 20 0 {threads} 0 987 1 2")
                    .as_bytes(),
            );
            parse_member(42, &bytes)
        };
        let member = |dead| Member {
            pid: 42,
            born: 987,
            dead,
        };
        assert_eq!(stat("S", "9", "1").unwrap(), (9, member(false)));
        assert_eq!(stat("T", "9", "1").unwrap(), (9, member(false)));
        assert_eq!(stat("Z", "9", "1").unwrap(), (9, member(true)));
        assert_eq!(stat("Z", "9", "2").unwrap(), (9, member(false)));
        assert_eq!(stat("X", "-1", "1").unwrap(), (-1, member(true)));
        assert!(stat("S", "x", "1").is_err());
        assert!(parse_member(42, b"42 no name").is_err());
        assert!(parse_member(42, b"42 (short) S 1 7").is_err());
    }

    /// The living members of session `sid`, without any knowledge of its
    /// leader.
    fn members_of(sid: u32) -> Vec<Member> {
        #[cfg(target_os = "linux")]
        let members = session_members(sid, later()).expect("members");
        #[cfg(target_os = "macos")]
        let members = {
            let until = later();
            let mut outside = HashMap::new();
            let mut system = System::new(Xnu, sid, None, until);
            let look = look_at_all(&mut system, &mut outside, None, until);
            look.expect("look").members
        };
        members
    }

    #[test]
    fn this_process_is_listed_in_its_own_session() {
        // SAFETY: `getsid(0)` only reads this process's session id.
        let sid = u32::try_from(unsafe { libc::getsid(0) }).expect("session id");
        let members = members_of(sid);
        let own = members
            .iter()
            .find(|member| member.pid == std::process::id());
        assert!(
            own.is_some_and(|own| !own.dead),
            "pid {} missing or dead in session {sid}: {members:?}",
            std::process::id()
        );
    }

    fn spawn_private_session_sleeper() -> std::process::Child {
        let mut command = Command::new("sleep");
        command
            .arg("600")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        // SAFETY: `setsid` is async-signal-safe and takes no arguments.
        unsafe {
            command.pre_exec(|| check(libc::setsid()).map(drop));
        }
        command.spawn().expect("spawn private session sleep")
    }

    #[test]
    fn only_the_listed_process_is_signalled() {
        let mut child = spawn_private_session_sleeper();
        let sid = child.id();
        let member = members_of(sid)
            .into_iter()
            .find(|member| member.pid == sid)
            .unwrap_or_else(|| panic!("child {sid} not listed in its private session"));
        let reused = Member {
            born: member.born + 1,
            ..member
        };
        signal_member(sid, &reused, &[libc::SIGKILL], later(), || true);
        signal_member(sid + 1, &member, &[libc::SIGKILL], later(), || true);
        signal_member(sid, &member, &[libc::SIGKILL], later(), || false);
        std::thread::sleep(Duration::from_millis(50));
        let untouched = child.try_wait().expect("try_wait").is_none();
        signal_member(sid, &member, &[libc::SIGKILL], later(), || true);
        let status = child.wait().expect("reap");
        assert!(untouched, "another process was signalled");
        assert_eq!(
            std::os::unix::process::ExitStatusExt::signal(&status),
            Some(libc::SIGKILL)
        );
    }

    #[test]
    fn a_reused_session_id_means_the_recorded_session_is_empty() {
        let mut child = spawn_private_session_sleeper();
        let sid = child.id();
        let identified = identify(sid);
        let result = identified.map(|found| {
            let leader = found.expect("private session leader must be identifiable");
            let proof = |start_time| {
                Session::new(
                    sid,
                    Leader::Recorded {
                        start_time,
                        pin: None,
                    },
                )
                .look(later())
                .expect("look")
                .proof
            };
            (
                leader.start_time,
                proof(leader.start_time),
                proof(leader.start_time.wrapping_add(1)),
            )
        });
        let _ = child.kill();
        let _ = child.wait();
        let (start_time, same, reused) = result.expect("identify private session leader");
        assert_ne!(
            same,
            Proof::Empty,
            "live leader pid={sid} start_time={start_time} must not prove empty"
        );
        assert_eq!(
            reused,
            Proof::Empty,
            "reused sid={sid} (start_time mismatch) must prove empty"
        );
    }

    /// Lists and answers that are given beforehand. The last list repeats.
    struct Script<'a, F> {
        lists: &'a [&'a [u32]],
        seen: F,
        rounds: usize,
        looked_at: Vec<u32>,
    }

    impl<F: Fn(u32) -> Seen> Processes for Script<'_, F> {
        fn list(&mut self) -> io::Result<Listing> {
            let list = self.lists[self.rounds.min(self.lists.len() - 1)];
            self.rounds += 1;
            // A list without process 1 stands for one that isn't whole.
            Ok(Listing {
                pids: list.to_vec(),
                whole: list.contains(&1),
            })
        }

        fn id(&mut self, pid: u32) -> io::Result<Option<u64>> {
            Ok(Some(u64::from(pid)))
        }

        fn look_at(&mut self, pid: u32) -> io::Result<Seen> {
            self.looked_at.push(pid);
            Ok((self.seen)(pid))
        }

        /// Whoever was listed has its pid as its id. Another id stands for a
        /// later process with that pid.
        fn was_listed(&mut self, pid: u32, id: u64) -> io::Result<bool> {
            Ok(id == u64::from(pid))
        }
    }

    /// Runs [`look_at_all`] over a script, and returns the look, the pids
    /// looked at, and how many lists it took.
    fn scripted(
        except: Option<u32>,
        lists: &[&[u32]],
        seen: impl Fn(u32) -> Seen,
    ) -> (Look, Vec<u32>, usize) {
        let mut script = Script {
            lists,
            seen,
            rounds: 0,
            looked_at: Vec::new(),
        };
        let mut outside = HashMap::new();
        let look = look_at_all(&mut script, &mut outside, except, later()).expect("look");
        (look, script.looked_at, script.rounds)
    }

    fn member(pid: u32, dead: bool) -> Seen {
        Seen::Member(Member { pid, born: 1, dead })
    }

    fn outside(pid: u32) -> Seen {
        Seen::Outside(u64::from(pid))
    }

    fn never(pid: u32) -> Seen {
        Seen::Never(u64::from(pid))
    }

    /// A member starts another process and then exits, or leaves with
    /// `setsid`, before it is looked at. The first list has only the parent,
    /// and the look at it finds nobody in the session. The last parent was
    /// reaped too, and another process has its pid, one that was never a
    /// member.
    #[test]
    fn a_member_that_hides_its_child_is_found_out() {
        for parent in [
            Seen::Vanished,
            outside(50),
            Seen::Exited(50),
            Seen::Never(1050),
        ] {
            let (look, ..) = scripted(None, &[&[1, 50], &[1, 50, 51]], |pid| match pid {
                50 => parent,
                51 => member(51, false),
                _ => never(pid),
            });
            assert!(look.proof != Proof::Empty, "{parent:?}");
            assert_eq!(look.members.len(), 1, "{parent:?}");
        }
        // The child did the same: one round more.
        let (look, ..) = scripted(None, &[&[1, 50], &[1, 51], &[1, 52]], |pid| match pid {
            50 | 51 => Seen::Vanished,
            52 => member(52, false),
            _ => never(pid),
        });
        assert_eq!(look.members.len(), 1);
    }

    /// A process that led another session is back: a `setpgid` or an `exec`
    /// that began before its `setsid` has undone that. And one that had led
    /// another session has exited: it may have been back as well, and have
    /// started somebody.
    #[test]
    fn a_leader_is_looked_at_after_each_list() {
        for then in [member(50, false), Seen::Exited(50)] {
            let looks = Cell::new(0);
            let lists: &[&[u32]] = &[&[1, 50], &[1, 50], &[1, 50, 51]];
            let (look, _, rounds) = scripted(None, lists, |pid| match pid {
                50 => {
                    looks.set(looks.get() + 1);
                    if looks.get() == 1 { outside(50) } else { then }
                }
                51 => member(51, false),
                _ => never(pid),
            });
            assert!(look.proof != Proof::Empty, "{then:?}");
            assert_eq!(look.members.len(), 1, "{then:?}");
            assert_eq!(rounds, if then == Seen::Exited(50) { 3 } else { 2 });
        }
    }

    /// Processes of others that start all the time don't prevent the proof.
    #[test]
    fn others_starting_and_exiting_dont_prevent_the_proof() {
        // Nobody was ever a member: one list is enough.
        let (look, looked_at, rounds) = scripted(None, &[&[1, 2, 60]], never);
        assert!(look.proof == Proof::Empty);
        assert_eq!((looked_at, rounds), (vec![1, 2, 60], 1));

        // 2 leads a session, so there is another list, after which it is asked
        // again. The others aren't, and 61, which is new, is asked first.
        let (look, looked_at, rounds) =
            scripted(None, &[&[1, 2, 60], &[1, 2, 60, 61]], |pid| match pid {
                2 => outside(pid),
                _ => never(pid),
            });
        assert!(look.proof == Proof::Empty);
        assert_eq!((looked_at, rounds), (vec![1, 2, 60, 61, 2], 2));

        // 60 had gone; by the second list 62 is new.
        let (look, looked_at, rounds) =
            scripted(None, &[&[1, 60, 61], &[1, 61, 62]], |pid| match pid {
                60 => Seen::Vanished,
                _ => never(pid),
            });
        assert!(look.proof == Proof::Empty);
        assert_eq!((looked_at, rounds), (vec![1, 60, 61, 62], 2));

        // 60 had exited, and by the second list it still isn't reaped.
        let (look, looked_at, rounds) =
            scripted(None, &[&[1, 60], &[1, 60, 61]], |pid| match pid {
                60 => Seen::Exited(60),
                _ => never(pid),
            });
        assert!(look.proof == Proof::Empty);
        assert_eq!((looked_at, rounds), (vec![1, 60, 61], 2));

        // Of a list that is no proof, those that are known are only gone
        // through the first time.
        let looks = Cell::new(0);
        let lists: &[&[u32]] = &[&[1, 2], &[1, 2, 60], &[1, 2, 61]];
        let (look, looked_at, rounds) = scripted(None, lists, |pid| match pid {
            2 => {
                looks.set(looks.get() + 1);
                outside(pid)
            }
            60 => Seen::Vanished,
            _ => never(pid),
        });
        assert!(look.proof == Proof::Empty);
        assert_eq!((looked_at, rounds), (vec![1, 2, 60, 61, 2], 3));
        assert_eq!(looks.get(), 2);
    }

    /// Every list takes 40 ms and has a process that the last one didn't have,
    /// so no list is ever a proof.
    struct Churn {
        lists: u32,
    }

    impl Processes for Churn {
        fn list(&mut self) -> io::Result<Listing> {
            self.lists += 1;
            AHEAD.set(AHEAD.get() + Duration::from_millis(40));
            Ok(Listing {
                pids: vec![1, 100 + self.lists],
                whole: true,
            })
        }

        fn id(&mut self, pid: u32) -> io::Result<Option<u64>> {
            Ok(Some(u64::from(pid)))
        }

        fn look_at(&mut self, pid: u32) -> io::Result<Seen> {
            Ok(outside(pid))
        }

        fn was_listed(&mut self, _: u32, _: u64) -> io::Result<bool> {
            Ok(true)
        }
    }

    /// Review round 2. The rounds of one look end when time runs out, and so
    /// does a round under way.
    #[test]
    fn persistent_outside_cache_keeps_proof_sound_across_looks() {
        struct Reusing {
            lists: Vec<Vec<u32>>,
            ids: HashMap<u32, u64>,
            members: Vec<u32>,
            rounds: usize,
            looked_at: Vec<u32>,
        }
        impl Processes for Reusing {
            fn list(&mut self) -> io::Result<Listing> {
                let list = self.lists[self.rounds.min(self.lists.len() - 1)].clone();
                self.rounds += 1;
                Ok(Listing {
                    whole: list.contains(&1),
                    pids: list,
                })
            }
            fn id(&mut self, pid: u32) -> io::Result<Option<u64>> {
                Ok(self.ids.get(&pid).copied())
            }
            fn look_at(&mut self, pid: u32) -> io::Result<Seen> {
                self.looked_at.push(pid);
                let Some(&id) = self.ids.get(&pid) else {
                    return Ok(Seen::Vanished);
                };
                if self.members.contains(&pid) {
                    Ok(Seen::Member(Member {
                        pid,
                        born: id,
                        dead: false,
                    }))
                } else {
                    Ok(Seen::Never(id))
                }
            }
            /// As for another user's process: that isn't told.
            fn was_listed(&mut self, _: u32, _: u64) -> io::Result<bool> {
                Ok(false)
            }
        }

        let mut cache = HashMap::new();
        // First look: leader 70 is excepted, outsiders 1 and 20 get cached.
        let mut procs = Reusing {
            lists: vec![vec![1, 20, 70]],
            ids: HashMap::from([(1, 1), (20, 200), (70, 700)]),
            members: vec![70],
            rounds: 0,
            looked_at: Vec::new(),
        };
        let look1 = look_at_all(&mut procs, &mut cache, Some(70), later()).expect("look 1");
        assert_eq!(look1.proof, Proof::Empty);
        assert_eq!(procs.rounds, 2);

        // Second look after releasing leader 70: 70 is NOT in cache, so while
        // it is still alive it is detected as a member without re-looking up 1 or 20.
        procs.rounds = 0;
        procs.looked_at.clear();
        let look2 = look_at_all(&mut procs, &mut cache, None, later()).expect("look 2");
        assert_eq!(look2.proof, Proof::None);
        assert_eq!(look2.members.len(), 1);
        assert_eq!(look2.members[0].pid, 70);
        assert_eq!(procs.looked_at, vec![70]);

        // Third look: pid 20 is reused by a NEW session member (different id).
        // Cached entry (20 -> 200) must not hide the new process (20 -> 201).
        procs.lists = vec![vec![1, 20]];
        procs.ids = HashMap::from([(1, 1), (20, 201)]);
        procs.members = vec![20];
        procs.rounds = 0;
        procs.looked_at.clear();
        let look3 = look_at_all(&mut procs, &mut cache, None, later()).expect("look 3");
        assert_eq!(look3.proof, Proof::None);
        assert_eq!(look3.members.len(), 1);
        assert_eq!(look3.members[0].pid, 20);
        assert_eq!(procs.looked_at, vec![20]);

        // Fourth look: only cached outsider 1 remains -> proven empty in 1 round.
        procs.lists = vec![vec![1]];
        procs.ids = HashMap::from([(1, 1)]);
        procs.members.clear();
        procs.rounds = 0;
        procs.looked_at.clear();
        let look4 = look_at_all(&mut procs, &mut cache, None, later()).expect("look 4");
        assert_eq!(look4.proof, Proof::Empty);
        assert_eq!(procs.rounds, 1);
        assert!(procs.looked_at.is_empty());
    }

    #[test]
    fn a_look_at_all_ends_when_time_runs_out() {
        let mut churn = Churn { lists: 0 };
        let until = Deadline::after(Duration::from_secs(2));
        let mut cache = HashMap::new();
        let look = look_at_all(&mut churn, &mut cache, None, until);
        AHEAD.set(Duration::ZERO);
        let err = look.expect_err("no proof");
        assert_eq!(err.kind(), io::ErrorKind::TimedOut);
        assert!((1..=50).contains(&churn.lists), "{} lists", churn.lists);

        // During the second list, which would be the proof.
        let mut script = Script {
            lists: &[&[1, 60, 61]],
            seen: outside,
            rounds: 0,
            looked_at: Vec::new(),
        };
        let time = TimeRunsOut::when(|steps| steps.len() == 5);
        let mut cache = HashMap::new();
        let look = look_at_all(&mut script, &mut cache, None, later());
        assert_eq!(time.end(), Some(vec![]));
        assert_eq!(look.expect_err("cut short").kind(), io::ErrorKind::TimedOut);
        assert_eq!(script.rounds, 2);
    }

    /// One thing that can happen in a [`World`].
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum Event {
        /// The oldest member gets a child, which isn't visible yet.
        Fork,
        Birth,
        /// The oldest member does this. It has a child in the session.
        Setsid,
        Exit,
        /// The oldest member gets a group of its own.
        Setpgid,
        /// A process that has exited is gone, which frees its pid.
        Reap,
        /// A process that left the session exits and is reaped at once.
        OutsiderExits,
        /// Another session starts a process, or its oldest one ends.
        BuildStarts,
        BuildEnds,
    }

    /// A process of a [`World`].
    #[derive(Debug, Clone, Copy)]
    struct Proc {
        pid: u32,
        id: u64,
        session: u32,
        group: u32,
        born: u64,
        exited: bool,
    }

    /// The session that is looked at in a [`World`]. Its leader has gone.
    const SID: u32 = 9;
    /// The process that starts all the time others, in its own session.
    const BUILDER: u32 = 2;

    /// A [`Kernel`] with a session that is one lineage without end: its member
    /// gets a child, the child becomes visible, and the member leaves the
    /// session or exits. Next to it there is a build.
    ///
    /// Something can happen before each answer. `choose` gets the number of
    /// possible events, and says which one happens, or 0 for none.
    struct World<F> {
        /// All that are visible, the newest first.
        procs: Vec<Proc>,
        unborn: Option<Proc>,
        last_id: u64,
        clock: u64,
        events_left: u32,
        choose: F,
    }

    impl<F: FnMut(usize) -> usize> World<F> {
        /// A member if there is a `lineage`, launchd and the builder. The
        /// session's leader had 5 as its id.
        fn new(lineage: bool, events: u32, choose: F) -> Self {
            let old = |pid, id| Proc {
                pid,
                id,
                session: pid,
                group: pid,
                born: id,
                exited: false,
            };
            let member = Proc {
                session: SID,
                group: SID,
                ..old(50, 6)
            };
            let mut procs = vec![member, old(BUILDER, 3), old(1, 1)];
            if !lineage {
                procs.remove(0);
            }
            Self {
                procs,
                unborn: None,
                last_id: 6,
                clock: 10,
                events_left: events,
                choose,
            }
        }

        fn run(&mut self) {
            self.clock += 1;
            while self.events_left > 0 {
                let possible = self.possible();
                let Some(event) = (self.choose)(possible.len()).checked_sub(1) else {
                    return;
                };
                self.events_left -= 1;
                self.clock += 1;
                self.happen(possible[event]);
            }
        }

        fn find(&self, which: impl Fn(&Proc) -> bool) -> Option<usize> {
            self.procs.iter().rposition(which)
        }

        /// The oldest of each kind.
        fn oldest_member(&self) -> Option<usize> {
            self.find(|it| it.session == SID && !it.exited)
        }

        fn left(&self) -> Option<usize> {
            self.find(|it| it.session == it.pid && it.pid >= 50)
        }

        fn build(&self) -> Option<usize> {
            self.find(|it| it.session == BUILDER && it.pid != BUILDER)
        }

        fn possible(&self) -> Vec<Event> {
            let mut possible = Vec::new();
            let is_member = |it: &&Proc| it.session == SID && !it.exited;
            let members = self.procs.iter().filter(is_member).count();
            if let Some(oldest) = self.oldest_member() {
                let oldest = self.procs[oldest];
                let leads_a_group = oldest.group == oldest.pid;
                match self.unborn {
                    Some(_) => possible.push(Event::Birth),
                    None if members == 1 => {
                        possible.push(Event::Fork);
                        if !leads_a_group {
                            possible.push(Event::Setpgid);
                        }
                    }
                    None => {
                        possible.push(Event::Exit);
                        // The kernel refuses it to the leader of a group.
                        if !leads_a_group {
                            possible.push(Event::Setsid);
                        }
                    }
                }
            }
            if self.find(|it| it.exited).is_some() {
                possible.push(Event::Reap);
            }
            if self.left().is_some() {
                possible.push(Event::OutsiderExits);
            }
            possible.push(match self.build() {
                Some(_) => Event::BuildEnds,
                None => Event::BuildStarts,
            });
            possible
        }

        fn child_of(&mut self, parent: Proc) -> Proc {
            // The lowest number that nothing has, so that they are reused at
            // once.
            let all = || self.procs.iter().chain(&self.unborn);
            let taken = |pid| all().any(|it| [it.pid, it.group, it.session].contains(&pid));
            let pid = (50..).find(|pid| !taken(*pid)).expect("a free pid");
            self.last_id += 1;
            Proc {
                pid,
                id: self.last_id,
                born: self.clock,
                ..parent
            }
        }

        fn happen(&mut self, event: Event) {
            let oldest = self.oldest_member();
            match event {
                Event::Fork => {
                    let parent = self.procs[oldest.expect("a member")];
                    self.unborn = Some(self.child_of(parent));
                }
                Event::Birth => self.procs.insert(0, self.unborn.take().expect("a child")),
                Event::Setsid | Event::Setpgid => {
                    let it = &mut self.procs[oldest.expect("a member")];
                    it.group = it.pid;
                    if event == Event::Setsid {
                        it.session = it.pid;
                    }
                }
                Event::Exit => self.procs[oldest.expect("a member")].exited = true,
                Event::Reap => {
                    let exited = self.find(|it| it.exited).expect("one that has exited");
                    self.procs.remove(exited);
                }
                Event::OutsiderExits => {
                    let left = self.left().expect("one that has left");
                    self.procs.remove(left);
                }
                Event::BuildStarts => {
                    let builder = self.find(|it| it.pid == BUILDER).expect("the builder");
                    let child = self.child_of(self.procs[builder]);
                    self.procs.insert(0, child);
                }
                Event::BuildEnds => {
                    let child = self.build().expect("one of the build");
                    self.procs.remove(child);
                }
            }
        }

        /// Whoever has `pid` now, after whatever happens before the answer.
        fn ask(&mut self, pid: u32) -> Option<Proc> {
            self.run();
            self.procs.iter().find(|it| it.pid == pid).copied()
        }
    }

    impl<F: FnMut(usize) -> usize> Kernel for World<F> {
        fn list(&mut self, _: Deadline) -> io::Result<(Listing, u64)> {
            self.run();
            let listed = self.clock;
            self.run();
            let pids = self.procs.iter().map(|it| it.pid).collect();
            Ok((Listing { pids, whole: true }, listed))
        }

        fn unique_id(&mut self, pid: u32) -> io::Result<Option<u64>> {
            Ok(self.ask(pid).map(|it| it.id))
        }

        fn session(&mut self, pid: u32) -> io::Result<Option<u32>> {
            let it = self.ask(pid).filter(|it| !it.exited);
            Ok(it.map(|it| it.session))
        }

        fn is_past_exit(&mut self, pid: u32) -> io::Result<bool> {
            Ok(self.ask(pid).is_some_and(|it| it.exited))
        }

        fn group(&mut self, pid: u32) -> io::Result<Option<u32>> {
            Ok(self.ask(pid).map(|it| it.group))
        }

        fn members_of_group(&mut self, group: u32) -> io::Result<Vec<u32>> {
            self.run();
            let members = self.procs.iter().filter(|it| it.group == group);
            Ok(members.map(|it| it.pid).collect())
        }

        fn born(&mut self, pid: u32) -> io::Result<Option<u64>> {
            Ok(self.ask(pid).map(|it| it.born))
        }
    }

    /// One look at the session in `world`, which knows the leader's id or
    /// doesn't.
    fn look_at_world(world: World<impl FnMut(usize) -> usize>, leader: Option<u64>) -> Look {
        let mut system = System::new(world, SID, leader, later());
        look_at_all(&mut system, &mut HashMap::new(), None, later()).expect("look")
    }

    /// A living session is never taken for an empty one. This tries every way
    /// to place up to `EVENTS` events between the answers that a look gets.
    /// What isn't among them is one thread that undoes or hides what another
    /// does: see [`look_at_all`].
    #[test]
    fn a_lineage_that_hides_or_leaves_is_never_taken_for_empty() {
        const EVENTS: u32 = 4;
        let mut looks = 0_u64;
        for leader in [None, Some(5)] {
            // Each entry is a choice, and how many there were.
            let mut schedule: Vec<(usize, usize)> = Vec::new();
            loop {
                let mut step = 0;
                let mut world = World::new(true, EVENTS, |possible| {
                    if step == schedule.len() {
                        schedule.push((0, possible));
                    }
                    step += 1;
                    schedule[step - 1].0
                });
                // One event is spared: the member is inside `fork`.
                world.happen(Event::Fork);
                let look = look_at_world(world, leader);
                looks += 1;
                assert_ne!(look.proof, Proof::Empty, "{leader:?} {schedule:?}");
                // The next schedule, as an odometer.
                while let Some((choice, possible)) = schedule.last_mut() {
                    if *choice < *possible {
                        *choice += 1;
                        break;
                    }
                    schedule.pop();
                }
                if schedule.is_empty() {
                    break;
                }
            }
        }
        println!("{looks} looks");
        assert!(looks > 10_000, "{looks}");
    }

    /// Numbers that look random, the same in every run (xorshift).
    fn noise(seed: u64) -> impl FnMut(usize) -> usize {
        let mut state = seed * 2 + 1;
        move |below| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            (state >> 16) as usize % below
        }
    }

    /// The same with many more events, of which it tries some.
    #[test]
    fn a_long_lineage_is_never_taken_for_empty() {
        for seed in 0..30_000 {
            let mut noise = noise(seed);
            // From something before nearly every answer to hardly anything.
            let calm = 1 + seed as usize % 12;
            let world = World::new(true, 200, move |possible| {
                let choice = noise(possible + calm);
                if choice < possible { choice + 1 } else { 0 }
            });
            let look = look_at_world(world, (seed % 2 == 0).then_some(5));
            assert_ne!(look.proof, Proof::Empty, "seed {seed}");
        }
    }

    /// Where the lineage has ended, a build next to it never prevents the
    /// proof, although one of its processes is always there, and the next one
    /// takes its place before every fourth answer or so.
    #[test]
    fn a_build_doesnt_prevent_the_proof() {
        for seed in 0..2_000 {
            let mut noise = noise(seed);
            let mut running = false;
            // The only event there is: one starts, or the one that runs ends.
            let mut world = World::new(false, u32::MAX, move |_| {
                let happens = !running || noise(4) == 0;
                running ^= happens;
                usize::from(happens)
            });
            // Other sessions, so that going through a list takes a while.
            let builder = world.procs[0];
            world.procs.extend((10..40).map(|pid| Proc {
                pid,
                session: pid,
                group: pid,
                ..builder
            }));
            let look = look_at_world(world, Some(5));
            assert_eq!(look.proof, Proof::Empty, "seed {seed}");
        }
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum Question {
        Id,
        Session,
        IsPastExit,
        Group,
        Born,
        List,
        MembersOfGroup,
    }

    /// A [`Kernel`] with fixed answers, except that one process can be replaced
    /// right after a given answer about its pid.
    struct Table {
        procs: Vec<Proc>,
        then: Option<(Question, Proc)>,
        refuses: Option<Question>,
        asked: Vec<Question>,
        /// All the time there is is used up during this question (from 1).
        last: Option<usize>,
    }

    impl Table {
        fn new(procs: &[Proc]) -> Self {
            Self {
                procs: procs.to_vec(),
                then: None,
                refuses: None,
                asked: Vec::new(),
                last: None,
            }
        }

        fn note(&mut self, question: Question) {
            self.asked.push(question);
            if self.last == Some(self.asked.len()) {
                AHEAD.set(Duration::from_secs(3600));
            }
        }

        fn ask(&mut self, question: Question, pid: u32) -> io::Result<Option<Proc>> {
            self.note(question);
            if self.refuses == Some(question) {
                return Err(io::Error::from_raw_os_error(libc::EPERM));
            }
            let found = self.procs.iter_mut().find(|it| it.pid == pid);
            let answer = found.as_deref().copied();
            if let (Some(found), Some((after, then))) = (found, self.then)
                && (after, then.pid) == (question, pid)
            {
                *found = then;
                self.then = None;
            }
            Ok(answer)
        }
    }

    impl Kernel for Table {
        fn list(&mut self, _: Deadline) -> io::Result<(Listing, u64)> {
            self.note(Question::List);
            let pids = self.procs.iter().map(|it| it.pid).collect();
            Ok((Listing { pids, whole: true }, 100))
        }

        fn unique_id(&mut self, pid: u32) -> io::Result<Option<u64>> {
            Ok(self.ask(Question::Id, pid)?.map(|it| it.id))
        }

        fn session(&mut self, pid: u32) -> io::Result<Option<u32>> {
            let it = self.ask(Question::Session, pid)?;
            Ok(it.filter(|it| !it.exited).map(|it| it.session))
        }

        fn is_past_exit(&mut self, pid: u32) -> io::Result<bool> {
            let it = self.ask(Question::IsPastExit, pid)?;
            Ok(it.is_some_and(|it| it.exited))
        }

        fn group(&mut self, pid: u32) -> io::Result<Option<u32>> {
            Ok(self.ask(Question::Group, pid)?.map(|it| it.group))
        }

        fn members_of_group(&mut self, group: u32) -> io::Result<Vec<u32>> {
            self.note(Question::MembersOfGroup);
            let members = self.procs.iter().filter(|it| it.group == group);
            Ok(members.map(|it| it.pid).collect())
        }

        fn born(&mut self, pid: u32) -> io::Result<Option<u64>> {
            Ok(self.ask(Question::Born, pid)?.map(|it| it.born))
        }
    }

    /// Whichever question time runs out in, the kernel isn't asked another one.
    #[test]
    fn nothing_is_asked_after_time_ran_out() {
        /// Puts the clock right, also if the test fails.
        struct Clock;
        impl Drop for Clock {
            fn drop(&mut self) {
                AHEAD.set(Duration::ZERO);
            }
        }
        let ask = |last| {
            let _clock = Clock;
            let mut table = Table::new(&[
                // Has exited. Of its group, 61 has exited as well, and 62 tells
                // the session.
                exited(proc(60, 2, 60)),
                exited(proc(61, 2, 60)),
                proc(62, 2, 60),
                // Leads a session, so there is a second list.
                proc(2, 2, 2),
                proc(1, 1, 1),
            ]);
            table.last = last;
            let mut system = System::new(table, SID, None, later());
            let look = look_at_all(&mut system, &mut HashMap::new(), None, later());
            (look.map(|look| look.proof), system.kernel.asked)
        };
        let (proof, all) = ask(None);
        assert_eq!(proof.expect("time enough"), Proof::Empty);
        for question in [
            Question::Id,
            Question::Session,
            Question::IsPastExit,
            Question::Group,
            Question::Born,
            Question::List,
            Question::MembersOfGroup,
        ] {
            assert!(all.contains(&question), "{question:?} is never asked");
        }
        for last in 1..all.len() {
            let (proof, asked) = ask(Some(last));
            assert_eq!(asked, all[..last], "time ran out in question {last}");
            let err = proof.expect_err("cut short");
            assert_eq!(err.kind(), io::ErrorKind::TimedOut);
        }
    }

    /// A process whose id is its pid.
    fn proc(pid: u32, session: u32, group: u32) -> Proc {
        Proc {
            pid,
            id: u64::from(pid),
            session,
            group,
            born: u64::from(pid),
            exited: false,
        }
    }

    fn exited(it: Proc) -> Proc {
        Proc { exited: true, ..it }
    }

    /// What the answers of the system mean for one process, and that changes
    /// between two answers don't mislead.
    #[test]
    fn who_was_never_a_member() {
        use Question::{Group, Id, IsPastExit, Session};
        let builder = proc(2, 2, 2);
        let look = |table: &mut Table, leader| {
            look_at_process(table, 60, SID, leader, later()).expect("look")
        };
        let (never, outside, exited_one) = (never(60), outside(60), Seen::Exited(60));
        let member = Seen::Member(Member {
            pid: 60,
            born: 60,
            dead: false,
        });
        for (what, procs, then, seen) in [
            ("elsewhere", vec![proc(60, 2, 2)], None, never),
            ("leads a session", vec![proc(60, 60, 60)], None, outside),
            ("a member", vec![proc(60, SID, 60)], None, member),
            (
                "a member that exits just now",
                vec![proc(60, SID, 60)],
                Some((Session, exited(proc(60, SID, 60)))),
                exited_one,
            ),
            ("gone", vec![], None, Seen::Vanished),
            (
                "exited, in the builder's group",
                vec![exited(proc(60, 2, 2)), builder],
                None,
                never,
            ),
            (
                "exited, led a group that somebody else is still in",
                vec![exited(proc(60, 2, 60)), proc(61, 2, 60)],
                None,
                never,
            ),
            (
                "exited, a member",
                vec![exited(proc(60, SID, SID)), proc(61, SID, SID)],
                None,
                exited_one,
            ),
            (
                "exited, alone in its group",
                vec![exited(proc(60, 2, 60)), builder],
                None,
                exited_one,
            ),
            (
                "exited, led a session that it may have made itself",
                vec![exited(proc(60, 60, 60)), proc(61, 60, 60)],
                None,
                exited_one,
            ),
            (
                "exited, a member, and the other one leaves the session",
                vec![exited(proc(60, SID, SID)), proc(61, SID, SID)],
                Some((Group, proc(61, 61, 61))),
                exited_one,
            ),
            (
                "exited, a member, and the other one's pid is reused",
                vec![exited(proc(60, SID, SID)), proc(61, SID, SID)],
                Some((
                    Group,
                    Proc {
                        id: 99,
                        ..proc(61, 2, 2)
                    },
                )),
                exited_one,
            ),
            (
                "exited, and was changing its group",
                vec![exited(proc(60, 2, 2)), builder],
                Some((Group, exited(proc(60, 2, 60)))),
                exited_one,
            ),
            (
                "gone, and its pid is reused",
                vec![proc(60, SID, SID)],
                Some((
                    Id,
                    Proc {
                        id: 99,
                        ..proc(60, 2, 2)
                    },
                )),
                Seen::Vanished,
            ),
            (
                "exited and gone, and its pid is reused",
                vec![exited(proc(60, SID, SID)), builder],
                Some((
                    IsPastExit,
                    Proc {
                        id: 99,
                        ..exited(proc(60, 2, 2))
                    },
                )),
                Seen::Vanished,
            ),
        ] {
            let mut table = Table::new(&procs);
            table.then = then;
            assert_eq!(look(&mut table, None), seen, "{what}");
            assert_eq!(table.then.map(|_| ()), None, "{what}: nothing changed");
            // Younger than the leader: the same.
            let mut table = Table::new(&procs);
            table.then = then;
            assert_eq!(look(&mut table, Some(59)), seen, "{what}");
        }

        // Older than the leader: whatever it did since, and nothing is asked.
        for it in [proc(60, 60, 60), exited(proc(60, 60, 60))] {
            let mut table = Table::new(&[it]);
            assert_eq!(look(&mut table, Some(61)), never);
            assert_eq!(table.asked, [Id]);
        }
        // The leader itself.
        let mut table = Table::new(&[exited(proc(60, SID, SID))]);
        assert_eq!(look(&mut table, Some(60)), exited_one);

        for question in [Id, Session, IsPastExit] {
            let mut table = Table::new(&[exited(proc(60, 2, 60))]);
            table.refuses = Some(question);
            assert_eq!(look(&mut table, None), Seen::Refused);
        }
    }

    /// A process counts as listed only if it had its pid before the list was
    /// asked for (at 100), and only if that is known.
    #[test]
    fn a_later_process_with_a_listed_pid_isnt_the_listed_one() {
        let it = |born| Proc {
            born,
            ..proc(60, 2, 2)
        };
        let later_one = Proc { id: 99, ..it(50) };
        let refuses = Some(Question::Born);
        for (procs, leader, then, refuses, listed) in [
            (vec![it(99)], None, None, None, true),
            (vec![it(100)], None, None, None, false),
            (vec![it(101)], Some(59), None, None, false),
            (vec![], None, None, None, false),
            (vec![it(99)], None, None, refuses, false),
            // Another one has the pid, and tells when it was started.
            (vec![later_one], None, None, None, false),
            (
                vec![it(99)],
                None,
                Some((Question::Born, later_one)),
                None,
                false,
            ),
            // Older than the leader, so older than any list.
            (vec![], Some(61), None, refuses, true),
        ] {
            let mut table = Table::new(&procs);
            (table.then, table.refuses) = (then, refuses);
            let mut system = System::new(table, SID, leader, later());
            system.list().expect("list");
            let answer = system.was_listed(60, 60).expect("answer");
            assert_eq!(answer, listed, "{procs:?} {leader:?} {then:?}");
        }
    }

    /// What the proof takes from XNU's source, asked of the system that this
    /// runs on, whose source may not be published yet.
    #[cfg(target_os = "macos")]
    #[test]
    fn this_kernel_answers_as_its_source_says() {
        /// More than any pid, and so than any session's number.
        const NO_SESSION: u32 = u32::MAX;
        if is_translated() {
            // Then births aren't used: see `macos_clock`.
            assert_eq!(macos_clock(), 0);
            return;
        }
        let mut xnu = Xnu;
        let me = std::process::id();
        let my_id = xnu.unique_id(me).expect("ask").expect("my id");
        let my_group = xnu.group(me).expect("ask");
        let mut last_id = my_id;
        for round in 0..50 {
            let before = mach_absolute_time();
            let mut child = Command::new("/bin/cat")
                .stdin(Stdio::piped())
                .stdout(Stdio::null())
                .spawn()
                .expect("spawn");
            let after = mach_absolute_time();
            let pid = child.id();
            let id = xnu.unique_id(pid).expect("ask").expect("its id");
            let born = xnu.born(pid).expect("ask").expect("its birth");
            let session = xnu.session(pid).expect("ask");
            // A list isn't whole if many start at that moment.
            let limit = Instant::now() + Duration::from_secs(60);
            let (listing, listed) = loop {
                let (listing, listed) = xnu.list(later()).expect("list");
                if listing.whole {
                    break (listing, listed);
                }
                assert!(Instant::now() < limit, "no list is whole");
                std::thread::sleep(Duration::from_millis(1));
            };
            // Its input ends, and it exits. It isn't reaped yet.
            drop(child.stdin.take());
            while xnu.session(pid).expect("ask").is_some() {
                std::thread::sleep(Duration::from_millis(1));
            }
            let exited = (
                xnu.is_past_exit(pid).expect("ask"),
                xnu.unique_id(pid).expect("ask"),
                xnu.group(pid).expect("ask"),
                xnu.born(pid).expect("ask"),
            );
            // I am in its group, so I tell its session.
            let seen = look_at_process(&mut xnu, pid, NO_SESSION, None, later()).expect("look");
            child.wait().expect("reap");

            assert!(id > last_id, "round {round}: {id} after {last_id}");
            last_id = id;
            assert!((before..after).contains(&born), "{before} {born} {after}");
            assert!(born < listed && listing.pids.contains(&pid));
            assert_eq!(session, xnu.session(me).expect("ask"));
            assert_eq!(exited, (true, Some(id), my_group, Some(born)));
            assert_eq!(seen, Seen::Never(id));
            assert_ne!(xnu.unique_id(pid).expect("ask"), Some(id));
        }
        // An older process, and one of another user.
        assert!(xnu.unique_id(1).expect("ask").expect("launchd's id") < my_id);
        assert_eq!(xnu.session(1).expect("ask"), Some(1));
    }

    /// A process that takes a pid over after its owner was checked isn't
    /// signalled. An `exec` in that moment only takes another try.
    #[test]
    fn a_signal_never_reaches_a_process_that_took_the_pid_over() {
        let member = Unique { id: 7, version: 70 };
        let replaced = Unique { id: 8, version: 80 };
        let after_exec = Unique { id: 7, version: 90 };
        for (next, sent, reached) in [
            (Some(replaced), false, None),
            (None, false, None),
            (Some(after_exec), true, Some(7)),
        ] {
            let owner = std::cell::Cell::new(Some(member));
            let mut hit = None;
            let answer = signal_by_version(
                member.id,
                Some(later()),
                || Ok(owner.get()),
                |version| {
                    // It happens just before the first signal arrives.
                    if owner.get() == Some(member) {
                        owner.set(next);
                    }
                    // What the kernel does.
                    match owner.get() {
                        Some(now) if now.version == version => {
                            hit = Some(now.id);
                            Ok(())
                        }
                        _ => Err(io::Error::from_raw_os_error(libc::ESRCH)),
                    }
                },
            );
            assert_eq!((answer, hit), (sent, reached), "{next:?}");
        }
    }

    /// Review round 3. Time runs out while the version is read, or while a
    /// signal is refused. Nothing is sent or read after that, unless there is
    /// no deadline: then the attempts are counted.
    #[test]
    fn a_signal_by_version_ends_when_time_runs_out() {
        let hour = Duration::from_secs(3600);
        for (slow_read, until, calls) in [
            (true, Some(later()), (1, 0)),
            (false, Some(later()), (1, 1)),
            (true, None, (8, 8)),
            (false, None, (8, 8)),
        ] {
            let (mut reads, mut sent) = (0, 0);
            let answer = signal_by_version(
                7,
                until,
                || {
                    reads += 1;
                    if slow_read {
                        AHEAD.set(AHEAD.get() + hour);
                    }
                    Ok(Some(Unique { id: 7, version: 1 }))
                },
                |_| {
                    sent += 1;
                    AHEAD.set(AHEAD.get() + hour);
                    Err(io::Error::from_raw_os_error(libc::ESRCH))
                },
            );
            AHEAD.set(Duration::ZERO);
            assert_eq!((answer, reads, sent), (false, calls.0, calls.1));
        }
    }

    /// Without proof the answer is "not empty", and a process that is dead
    /// but not reaped still counts, except for the shell itself.
    #[test]
    fn a_look_without_proof_or_with_a_zombie_isnt_empty() {
        let (look, ..) = scripted(None, &[&[1, 60]], |_| Seen::Vanished);
        assert!(look.members.is_empty() && look.proof != Proof::Empty);

        let zombies = |pid| {
            if pid == 1 {
                outside(pid)
            } else {
                member(pid, true)
            }
        };
        assert!(scripted(None, &[&[1, 70]], zombies).0.proof != Proof::Empty);
        assert!(scripted(Some(70), &[&[1, 70]], zombies).0.proof == Proof::Empty);
    }

    /// A list that isn't whole proves nothing, and the next one is used. A
    /// refused answer proves nothing either, but doesn't hide the others.
    #[test]
    fn a_partial_list_or_a_refusal_proves_nothing() {
        let (look, _, rounds) = scripted(None, &[&[60], &[1, 60, 61]], |pid| match pid {
            61 => member(61, false),
            _ => outside(pid),
        });
        assert_eq!((look.members.len(), rounds), (1, 2));
        assert!(scripted(None, &[&[60]], outside).0.proof != Proof::Empty);

        let refusing = |pid| match pid {
            60 => Seen::Refused,
            61 => member(61, false),
            _ => outside(pid),
        };
        let (look, _, rounds) = scripted(None, &[&[1, 60]], refusing);
        assert_eq!(look.proof, Proof::Impossible);
        assert_eq!(rounds, 1, "asking again doesn't help");
        assert_eq!(scripted(None, &[&[1, 60, 61]], refusing).0.members.len(), 1);
    }

    /// A folder that the code under test takes for `/proc`, on this thread. It
    /// shows only what is put there. `nspid` is this process's pids, from the
    /// namespace it belongs to inwards: one if that is this process's own.
    #[cfg(target_os = "linux")]
    struct FakeProc(PathBuf);

    #[cfg(target_os = "linux")]
    impl FakeProc {
        fn new(nspid: &str) -> Self {
            static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
            let folder = std::env::temp_dir().join(format!(
                "atrium-pty-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
            ));
            std::fs::create_dir_all(folder.join("self")).expect("create");
            std::fs::write(folder.join("self/status"), format!("NSpid:\t{nspid}\n"))
                .expect("status");
            FAKE_PROC.set(Some(folder.clone()));
            Self(folder)
        }

        /// Claims that the running process `pid` is in session `sid`.
        fn claim(folder: &Path, pid: u32, sid: u32) {
            let fields = format!("S 1 7 {sid} 0 -1 0 0 0 0 0 0 0 0 0 20 0 1 0 987 1 2");
            std::fs::create_dir_all(folder.join(pid.to_string())).expect("create");
            std::fs::write(
                folder.join(format!("{pid}/stat")),
                format!("{pid} (x) {fields}"),
            )
            .expect("stat");
        }
    }

    #[cfg(target_os = "linux")]
    impl Drop for FakeProc {
        fn drop(&mut self) {
            HOOK.set(None);
            FAKE_PROC.set(None);
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// A process of this test that has nothing to do with any terminal.
    #[cfg(target_os = "linux")]
    struct Victim(std::process::Child);

    #[cfg(target_os = "linux")]
    impl Victim {
        fn new() -> Self {
            Self(Command::new("sleep").arg("600").spawn().expect("sleep"))
        }

        fn assert_untouched(&mut self) {
            // Time for a signal to arrive.
            std::thread::sleep(Duration::from_millis(50));
            let exit = self.0.try_wait().expect("try_wait");
            assert_eq!(exit, None, "an unrelated process was killed");
        }
    }

    #[cfg(target_os = "linux")]
    impl Drop for Victim {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    /// A shell that has run `script` and exited, unreaped, and the one process
    /// that it left behind.
    #[cfg(target_os = "linux")]
    const SESSION_FIXTURE: &str = "ATRIUM_TEST_SESSION_FIXTURE";

    #[cfg(target_os = "linux")]
    #[derive(Clone, Copy, Debug)]
    struct FixtureSpec {
        ignore_hup: bool,
        same_group: usize,
        own_group: usize,
        stay_alive: bool,
    }

    #[cfg(target_os = "linux")]
    fn pgid_of(pid: u32) -> u32 {
        let raw = libc::pid_t::try_from(pid).expect("pid");
        // SAFETY: `getpgid` only reads kernel state.
        u32::try_from(unsafe { libc::getpgid(raw) }).expect("getpgid")
    }

    #[cfg(target_os = "linux")]
    fn fixture_value(spec: FixtureSpec) -> String {
        format!(
            "{}:{}:{}:{}",
            u8::from(spec.ignore_hup),
            spec.same_group,
            spec.own_group,
            u8::from(spec.stay_alive),
        )
    }

    #[cfg(target_os = "linux")]
    fn fixture_command(spec: FixtureSpec) -> Command {
        let mut command = Command::new(std::env::current_exe().expect("test program"));
        command
            .args(["--exact", "pty::tests::session_fixture"])
            .env(SESSION_FIXTURE, fixture_value(spec))
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        command
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn session_fixture() {
        let Some(raw) = std::env::var_os(SESSION_FIXTURE) else {
            return;
        };
        let raw = raw.to_string_lossy();
        let mut parts = raw.split(':');
        let ignore_hup = parts.next() == Some("1");
        let same_group: usize = parts.next().expect("same_group").parse().expect("usize");
        let own_group: usize = parts.next().expect("own_group").parse().expect("usize");
        let stay_alive = parts.next() == Some("1");
        if ignore_hup {
            // SAFETY: `SIG_IGN` installs no handler; children inherit it across `exec`.
            unsafe { libc::signal(libc::SIGHUP, libc::SIG_IGN) };
        }
        for _ in 0..same_group {
            #[allow(clippy::zombie_processes)]
            let _ = Command::new("sleep")
                .arg("600")
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .expect("spawn same-group sleep");
        }
        for _ in 0..own_group {
            let mut cmd = Command::new("sleep");
            cmd.arg("600")
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .process_group(0);
            #[allow(clippy::zombie_processes)]
            let _ = cmd.spawn().expect("spawn own-group sleep");
        }
        if stay_alive {
            loop {
                std::thread::sleep(Duration::from_secs(600));
            }
        }
    }

    #[cfg(target_os = "linux")]
    fn exited_fixture(spec: FixtureSpec) -> (Arc<Shell>, Vec<Member>) {
        assert!(!spec.stay_alive);
        let shell = own_session(fixture_command(spec));
        wait_for(|| shell.exit().expect("exit").is_some());
        let members = look_at(&shell).members;
        let expected = spec.same_group + spec.own_group;
        assert_eq!(
            members.len(),
            expected,
            "fixture {spec:?} sid={} members={members:?}",
            shell.sid
        );
        let in_same = members
            .iter()
            .filter(|m| pgid_of(m.pid) == shell.sid)
            .count();
        let in_own = members
            .iter()
            .filter(|m| pgid_of(m.pid) != shell.sid)
            .count();
        assert_eq!(
            (in_same, in_own),
            (spec.same_group, spec.own_group),
            "fixture {spec:?} sid={} pgids={:?}",
            shell.sid,
            members
                .iter()
                .map(|m| (m.pid, pgid_of(m.pid)))
                .collect::<Vec<_>>()
        );
        (Arc::new(shell), members)
    }

    #[cfg(target_os = "linux")]
    fn exited_one(spec: FixtureSpec) -> (Arc<Shell>, Member) {
        let (shell, members) = exited_fixture(spec);
        assert_eq!(members.len(), 1, "{spec:?}");
        (shell, members[0])
    }

    #[cfg(target_os = "linux")]
    fn shell_with_a_job() -> (Arc<Shell>, Member, ProcessIdentity) {
        let spec = FixtureSpec {
            ignore_hup: false,
            same_group: 0,
            own_group: 1,
            stay_alive: true,
        };
        let shell = Arc::new(own_session(fixture_command(spec)));
        wait_for(|| members_of(shell.sid).len() == 2);
        let recorded = identify(shell.sid).expect("identify").expect("running");
        let job = members_of(shell.sid)
            .into_iter()
            .find(|member| member.pid != shell.sid)
            .expect("job member");
        assert_ne!(
            pgid_of(job.pid),
            shell.sid,
            "job {} must be in its own process group (sid={})",
            job.pid,
            shell.sid
        );
        (shell, job, recorded)
    }

    #[cfg(target_os = "linux")]
    #[track_caller]
    fn wait_for(mut condition: impl FnMut() -> bool) {
        let deadline = Instant::now() + Duration::from_secs(20);
        while !condition() {
            assert!(Instant::now() < deadline, "it never happened");
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    #[cfg(target_os = "linux")]
    fn is_alive(member: &Member) -> bool {
        matches!(
            read_member(member.pid),
            Ok(Some((_, now))) if now.born == member.born && !now.dead
        )
    }

    /// Review round 1, finding 1. `/proc` never shows the session's last
    /// member, so the shell is reaped to ask the kernel. From then on the
    /// number may be another session's, and `/proc` lists one of its processes.
    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn nobody_is_signalled_once_the_shell_is_reaped() {
        // In a group of its own, which the shell's number doesn't reach.
        let (shell, hidden) = exited_one(FixtureSpec {
            ignore_hup: false,
            same_group: 0,
            own_group: 1,
            stay_alive: false,
        });
        let mut victim = Victim::new();
        let fake = FakeProc::new("7");
        let (folder, pid, sid) = (fake.0.clone(), victim.0.id(), shell.sid);
        HOOK.set(Some(Box::new(move |step| {
            if step == Step::Released {
                FakeProc::claim(&folder, pid, sid);
            }
        })));
        let cleanup = shell.close(Duration::ZERO);
        let claimed = fake.0.join(pid.to_string()).exists();
        drop(fake);
        let untouched = is_alive(&hidden);
        // Before any assertion, so that a failure leaves nothing running.
        signal_member(sid, &hidden, &[libc::SIGKILL], later(), || true);

        assert!(claimed, "the shell wasn't reaped");
        victim.assert_untouched();
        assert!(untouched);
        assert_eq!(cleanup, Cleanup::Unverified);
        assert_eq!(shell.close(Duration::ZERO), Cleanup::Verified);
    }

    /// The other side of the same: the shell isn't reaped at the first look
    /// that sees nobody, so a member that is seen only later is still killed.
    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn a_member_missed_at_first_is_still_killed() {
        let (shell, missed) = exited_one(FixtureSpec {
            ignore_hup: false,
            same_group: 0,
            own_group: 1,
            stay_alive: false,
        });
        let fake = FakeProc::new("7");
        let folder = fake.0.clone();
        let mut looks = 0;
        HOOK.set(Some(Box::new(move |step| {
            looks += u32::from(step == Step::Look);
            // `/proc` shows it from the sixth look on, as long as it is there.
            let stat = std::fs::read(format!("/proc/{}/stat", missed.pid));
            let entry = folder.join(missed.pid.to_string());
            match stat {
                Ok(stat) if looks > 5 => {
                    std::fs::create_dir_all(&entry).expect("create");
                    std::fs::write(entry.join("stat"), stat).expect("stat");
                }
                _ => {
                    let _ = std::fs::remove_dir_all(entry);
                }
            }
        })));
        let cleanup = shell.close(Duration::ZERO);
        drop(fake);
        let survived = is_alive(&missed);
        signal_member(shell.sid, &missed, &[libc::SIGKILL], later(), || true);
        assert!(!survived);
        assert_eq!(cleanup, Cleanup::Verified);
    }

    /// Finding 1 in recovery: the recorded shell ends after one of its jobs was
    /// looked up and before that is signalled. Nothing pins the number then.
    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn recovery_signals_nobody_once_the_leader_is_gone() {
        let (shell, job, recorded) = shell_with_a_job();
        let sid = shell.sid;
        let ended = Arc::clone(&shell);
        HOOK.set(Some(Box::new(move |step| {
            let _state = ended.lock();
            if step == Step::Checked && !ended.is_reaped() {
                ended.kill();
                while !ended.reap() {
                    std::thread::sleep(Duration::from_millis(1));
                }
            }
        })));
        let cleanup = kill_recorded_session(&recorded);
        HOOK.set(None);
        let untouched = is_alive(&job);
        signal_member(sid, &job, &[libc::SIGKILL], later(), || true);

        assert!(shell.is_reaped(), "the job was never looked up");
        assert!(untouched, "signalled by a number that nothing pinned");
        assert_eq!(cleanup, Cleanup::Unverified);
        assert_eq!(shell.close(Duration::ZERO), Cleanup::Verified);
    }

    #[cfg(target_os = "linux")]
    fn count(steps: &[Step], step: Step) -> usize {
        steps.iter().filter(|it| **it == step).count()
    }

    /// Review round 2. Time runs out during the scan for the hang-up (the
    /// first look) or for the kill (the second). Nobody is looked at or
    /// signalled after that, in a close and when a terminal is dropped.
    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn a_close_ends_when_time_runs_out_during_a_scan() {
        for (abandon, look) in [(false, 1), (false, 2), (true, 1), (true, 2)] {
            let (shell, job) = exited_one(FixtureSpec {
                ignore_hup: true,
                same_group: 0,
                own_group: 1,
                stay_alive: false,
            });
            let time = TimeRunsOut::when(move |steps| {
                steps.last() == Some(&Step::Scan) && count(steps, Step::Look) == look
            });
            let cleanup = if abandon {
                shell.abandon();
                None
            } else {
                Some(shell.close(Duration::ZERO))
            };
            let reaped = shell.is_reaped();
            let untouched = is_alive(&job);
            let after = time.end();
            if abandon {
                // Nobody does it any more.
                signal_member(shell.sid, &job, &[libc::SIGKILL], later(), || true);
            }
            let next_close = shell.close(Duration::ZERO);

            assert_eq!(after, Some(vec![]), "abandon {abandon}, look {look}");
            assert!(untouched, "abandon {abandon}, look {look}");
            assert_eq!(cleanup, (!abandon).then_some(Cleanup::Unverified));
            // A close leaves the shell unreaped, so that the next one can still
            // kill. An abandoned one is closed by nobody.
            assert_eq!(reaped, abandon);
            assert_eq!(next_close, Cleanup::Verified);
        }
    }

    /// A terminal is dropped and time runs out while its shell still runs. The
    /// shell is killed and also reaped: nobody else would do that.
    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn a_dropped_shell_is_reaped_when_time_runs_out() {
        let (shell, job, _) = shell_with_a_job();
        let time = TimeRunsOut::when(|steps| steps.last() == Some(&Step::Scan));
        shell.abandon();
        let after = time.end();
        let reaped = shell.is_reaped();
        signal_member(shell.sid, &job, &[libc::SIGKILL], later(), || true);

        assert_eq!(after, Some(vec![]));
        assert!(reaped, "left as a zombie");
        assert_eq!(shell.close(Duration::ZERO), Cleanup::Verified);
    }

    /// Review round 3. Checking a member used the time up, when hanging up (the
    /// first look) or killing (the second): neither that member nor the next
    /// one is signalled.
    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn a_close_ends_when_time_runs_out_while_checking_a_member() {
        for (look, ignore_hup) in [
            // A hang-up would end these.
            (1, false),
            (2, true),
        ] {
            let (shell, jobs) = exited_fixture(FixtureSpec {
                ignore_hup,
                same_group: 0,
                own_group: 2,
                stay_alive: false,
            });
            let time = TimeRunsOut::when(move |steps| {
                steps.last() == Some(&Step::Checked) && count(steps, Step::Look) == look
            });
            let cleanup = shell.close(Duration::ZERO);
            let after = time.end();
            // Time for a signal to arrive.
            std::thread::sleep(Duration::from_millis(50));
            let untouched = jobs.iter().filter(|job| is_alive(job)).count();
            let next_close = shell.close(Duration::ZERO);

            assert_eq!(after, Some(vec![]), "look {look}");
            assert_eq!((jobs.len(), untouched), (2, 2), "look {look}");
            assert_eq!(cleanup, Cleanup::Unverified);
            assert_eq!(next_close, Cleanup::Verified);
        }
    }

    /// Time runs out between the two signals of one member, which is stopped:
    /// it isn't continued any more, so it doesn't see the first one either.
    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn a_close_ends_when_time_runs_out_between_two_signals() {
        let (shell, job) = exited_one(FixtureSpec {
            ignore_hup: false,
            same_group: 0,
            own_group: 1,
            stay_alive: false,
        });
        signal_member(shell.sid, &job, &[libc::SIGSTOP], later(), || true);
        let is_stopped = || {
            std::fs::read_to_string(format!("/proc/{}/stat", job.pid))
                .is_ok_and(|stat| stat.contains(") T "))
        };
        wait_for(is_stopped);
        let time = TimeRunsOut::when(|steps| steps.last() == Some(&Step::Signalled));
        let cleanup = shell.close(Duration::ZERO);
        let after = time.end();
        std::thread::sleep(Duration::from_millis(50));
        let still_stopped = is_stopped();
        let next_close = shell.close(Duration::ZERO);

        assert_eq!(after, Some(vec![]));
        assert!(still_stopped);
        assert_eq!(cleanup, Cleanup::Unverified);
        assert_eq!(next_close, Cleanup::Verified);
    }

    /// Review round 3. Terminals are dropped whose shells the kernel holds up
    /// for longer than anybody waits for them. They are reaped once they do
    /// exit, all by one thread, which lets go of them then and waits for more.
    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn a_shell_that_exits_late_is_still_reaped() {
        let reapers = || {
            std::fs::read_dir("/proc/self/task")
                .expect("threads")
                .filter_map(|task| std::fs::read_to_string(task.ok()?.path().join("comm")).ok())
                .filter(|name| name.trim_end() == "atrium-pty-reap")
                .count()
        };
        REAPER.start().expect("start the reaper");
        let shells: Vec<Arc<Shell>> = (0..3)
            .map(|_| {
                let mut command = Command::new("sleep");
                command.arg("600");
                Arc::new(own_session(command))
            })
            .collect();
        for shell in &shells {
            HELD_UP.lock().unwrap().push((shell.sid, 0));
            shell.abandon();
            AHEAD.set(Duration::ZERO);
        }
        let attempts = || HELD_UP.lock().unwrap().clone();
        let before = attempts();
        // Each is still being tried, again and again.
        wait_for(|| (attempts().iter().zip(&before)).all(|(now, before)| now.1 >= before.1 + 3));
        let threads = reapers();
        let unreaped = shells.iter().filter(|shell| !shell.is_reaped()).count();
        // As a pending `wait_exited` sees it, before and after.
        let exits = || -> Vec<Option<libc::c_int>> {
            let exit = |shell: &Arc<Shell>| shell.exit().expect("exit").and_then(|it| it.signal);
            shells.iter().map(exit).collect()
        };
        let exits_before = exits();

        HELD_UP.lock().unwrap().clear();
        wait_for(|| shells.iter().all(|shell| shell.is_reaped()));
        wait_for(|| shells.iter().all(|shell| Arc::strong_count(shell) == 1));
        assert_eq!((threads, unreaped, reapers()), (1, 3, 1));
        assert!(
            exits_before
                .iter()
                .all(|sig| matches!(*sig, Some(libc::SIGHUP | libc::SIGKILL))),
            "expected SIGHUP or SIGKILL from abandon, got {exits_before:?}"
        );
        assert_eq!(exits(), exits_before);
        for shell in &shells {
            assert!(!is_taken(shell.sid).expect("ask"));
            assert_eq!(shell.close(Duration::ZERO), Cleanup::Verified);
        }
    }

    /// Whoever still waits for a dropped terminal's shell doesn't keep the
    /// terminal open, and is still told how the shell exited.
    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn waiting_for_a_shell_doesnt_keep_its_terminal_open() {
        let (pty, reader, writer) = Pty::spawn(PtySpec {
            program: PathBuf::from("/bin/sh"),
            args: vec!["-c".into(), "trap '' HUP; read line".into()],
            cwd: std::env::temp_dir(),
            env: Vec::new(),
            cols: 80,
            rows: 24,
        })
        .expect("spawn");
        let master = Weak::clone(&pty.shell.master);
        let pending = pty.wait_exited();
        drop((reader, writer));
        assert!(master.upgrade().is_some());
        drop(pty);
        wait_for(|| master.upgrade().is_none());
        pending.await.expect("how it exited");
    }

    /// `/bin/sh` running `script` on a terminal, through the public function.
    fn open(script: &str) -> io::Result<(Pty, PtyReader, PtyWriter)> {
        Pty::spawn(PtySpec {
            program: PathBuf::from("/bin/sh"),
            args: vec!["-c".into(), script.into()],
            cwd: std::env::temp_dir(),
            env: vec![("PATH".into(), "/usr/bin:/bin".into())],
            cols: 80,
            rows: 24,
        })
    }

    /// What another part of this process might do: waits for the child to exit
    /// and reaps it, without telling anybody.
    #[cfg(target_os = "linux")]
    fn reap_behind_our_back(pid: u32) {
        let pid = libc::pid_t::try_from(pid).expect("pid");
        // SAFETY: waits for a child of this process; no status is asked for.
        let reaped = unsafe { libc::waitpid(pid, std::ptr::null_mut(), 0) };
        assert_eq!(reaped, pid);
    }

    /// Review round 4. Something else reaps the shell, before a close or a drop
    /// or at some point of it. From then on the number may be anybody's, and
    /// nobody is signalled: not the members that were found before, not the
    /// group, not the pid. Also if time runs out when it is found out, and if
    /// groups can only be signalled by number.
    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn nobody_is_signalled_once_something_else_reaped_the_shell() {
        // One job in the shell's group, and one in a group of its own.
        let fixture = FixtureSpec {
            ignore_hup: true,
            same_group: 1,
            own_group: 1,
            stay_alive: false,
        };
        let exe = std::env::current_exe().expect("test program");
        let path_env = std::env::var_os("PATH").unwrap_or_default();
        let moments = [
            None,
            Some(Step::Look),
            Some(Step::Scan),
            Some(Step::Checked),
        ];
        for (case, moment) in (0..).zip(moments.into_iter().flat_map(|it| [it; 8])) {
            let (is_drop, is_late) = (case & 1 != 0, case & 2 != 0);
            let by_number = case & 4 != 0;
            let case = format!("{moment:?} drop {is_drop} late {is_late} number {by_number}");
            let here = OnThisThread::new();
            let (mut pty, reader, writer) = Pty::spawn(PtySpec {
                program: exe.clone(),
                args: vec!["--exact".into(), "pty::tests::session_fixture".into()],
                cwd: std::env::temp_dir(),
                env: vec![
                    ("PATH".into(), path_env.clone()),
                    (SESSION_FIXTURE.into(), fixture_value(fixture).into()),
                ],
                cols: 80,
                rows: 24,
            })
            .expect("spawn");
            let sid = pty.identity.pid;
            pty.wait_exited().await.expect("exit");
            let mut jobs = members_of(sid);
            jobs.retain(|job| job.pid != sid);
            assert_eq!(jobs.len(), 2, "{case}: jobs={jobs:?}");
            let in_same = jobs.iter().filter(|j| pgid_of(j.pid) == sid).count();
            let in_own = jobs.iter().filter(|j| pgid_of(j.pid) != sid).count();
            assert_eq!((in_same, in_own), (1, 1), "{case}: sid={sid} jobs={jobs:?}");

            if by_number {
                REFUSED.set(Some(Refused::GroupByHandle));
            }
            // What was done after the shell was reaped.
            let after = Rc::new(RefCell::new(Vec::new()));
            let mut reaped = moment.is_none();
            if reaped {
                reap_behind_our_back(sid);
            }
            let steps = Rc::clone(&after);
            HOOK.set(Some(Box::new(move |step| {
                if reaped {
                    steps.borrow_mut().push(step);
                } else if Some(step) == moment {
                    reaped = true;
                    reap_behind_our_back(sid);
                }
                // Otherwise after a few more questions, to save the test's time.
                let asked = count(&steps.borrow(), Step::Look) >= 3;
                if (is_late && step == Step::Lost) || asked {
                    AHEAD.set(Duration::from_secs(3600));
                }
            })));
            let mut cleanup = None;
            let mut pty = if is_drop {
                drop(pty);
                None
            } else {
                cleanup = Some(pty.close(Duration::ZERO).await);
                Some(pty)
            };
            drop(here);
            // Time for a signal to arrive.
            std::thread::sleep(Duration::from_millis(20));
            let untouched = jobs.iter().filter(|job| is_alive(job)).count();
            for job in &jobs {
                signal_member(sid, job, &[libc::SIGKILL], later(), || true);
            }
            let mut next_close = None;
            if let Some(pty) = &mut pty {
                next_close = Some(pty.close(Duration::ZERO).await);
            }
            drop((pty, reader, writer));

            let after = after.take();
            let is_signal = |step: &&Step| matches!(step, Step::Signalled | Step::ByNumber(_));
            assert_eq!(after.iter().find(is_signal), None, "{case}: {after:?}");
            assert_eq!(count(&after, Step::Lost), 1, "{case}: {after:?}");
            assert_eq!((jobs.len(), untouched), (2, 2), "{case}");
            if !is_drop {
                assert_eq!(cleanup, Some(Cleanup::Unverified), "{case}");
                assert_eq!(next_close, Some(Cleanup::Verified), "{case}");
            }
        }
    }

    /// A pending [`Pty::wait_exited`] ends if something else reaps the shell,
    /// and what it found out counts for the close: nobody is asked twice.
    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn a_shell_that_something_else_reaped_has_exited() {
        let _here = OnThisThread::new();
        let (mut pty, _reader, _writer) = open("exit 3").expect("spawn");
        reap_behind_our_back(pty.identity.pid);
        let exit = pty.wait_exited().await.expect("exit");
        assert_eq!(exit, LeaderExit::default());
        assert_eq!(pty.close(Duration::ZERO).await, Cleanup::Verified);
    }

    /// The shell's group is reached through the shell's handle, and by its
    /// number where the kernel can't do that.
    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn the_shells_group_is_signalled_either_way() {
        for refused in [None, Some(Refused::GroupByHandle)] {
            let _here = OnThisThread::new();
            let (shell, job) = exited_one(FixtureSpec {
                ignore_hup: false,
                same_group: 1,
                own_group: 0,
                stay_alive: false,
            });
            REFUSED.set(refused);
            let steps = Rc::new(RefCell::new(Vec::new()));
            let seen = Rc::clone(&steps);
            HOOK.set(Some(Box::new(move |step| seen.borrow_mut().push(step))));
            shell.signal_group(&[libc::SIGKILL], later());
            wait_for(|| !is_alive(&job));
            HOOK.set(None);
            let number = -libc::pid_t::try_from(shell.sid).expect("pid");
            if refused.is_some() {
                assert_eq!(steps.take(), [Step::ByNumber(number)]);
            } else {
                // Not empty before Linux 6.9.
                println!("with a handle: {:?}", steps.take());
            }
            assert_eq!(shell.close(Duration::ZERO), Cleanup::Verified);
        }
    }

    /// No shell is started if what will be needed for it can't be had. The
    /// next attempt works.
    #[tokio::test]
    async fn no_shell_starts_without_what_it_needs() {
        for what in [Refused::Thread, Refused::SignalByHandle] {
            let here = OnThisThread::new();
            REFUSED.set(Some(what));
            let started = Rc::new(Cell::new(false));
            let seen = Rc::clone(&started);
            HOOK.set(Some(Box::new(move |_| seen.set(true))));
            let refused = open("exit 0").map(drop);
            drop(here);
            let err = refused.expect_err("refused");
            if what == Refused::Thread {
                assert_eq!(err.raw_os_error(), Some(libc::EAGAIN), "{err}");
            } else {
                assert_eq!(err.kind(), io::ErrorKind::Unsupported, "{err}");
                assert!(err.to_string().contains("macOS 14.2"), "{err}");
            }
            assert!(!started.get(), "{what:?}");

            let (mut pty, _reader, _writer) = open("exit 0").expect("spawn");
            assert_eq!(pty.close(Duration::ZERO).await, Cleanup::Verified);
        }
    }

    /// Recovery on macOS before 14.2 (D-256): it touches nobody, the shell
    /// included, and still finds out that a session is empty.
    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn recovery_signals_nobody_where_it_isnt_safe() {
        let here = OnThisThread::new();
        let (shell, job, recorded) = shell_with_a_job();
        REFUSED.set(Some(Refused::SignalByHandle));
        let steps = Rc::new(RefCell::new(Vec::new()));
        let seen = Rc::clone(&steps);
        HOOK.set(Some(Box::new(move |step| seen.borrow_mut().push(step))));
        let cleanup = kill_recorded_session(&recorded);
        HOOK.set(None);
        let untouched = is_alive(&job) && shell.exit().expect("exit").is_none();
        // Whether it was stopped.
        let stat = std::fs::read_to_string(format!("/proc/{}/stat", shell.sid)).expect("stat");
        REFUSED.set(None);
        let closed = shell.close(Duration::ZERO);
        REFUSED.set(Some(Refused::SignalByHandle));
        let emptied = kill_recorded_session(&recorded);
        drop(here);

        assert_eq!(cleanup, Cleanup::Unverified);
        assert_eq!(steps.take(), []);
        assert!(untouched);
        assert!(!stat.contains(") T "), "{stat}");
        assert_eq!((closed, emptied), (Cleanup::Verified, Cleanup::Verified));
    }

    /// A shell that can't be held on to is ended and reaped, and so is one whose
    /// pid may already be somebody else's, whose identity must not be recorded.
    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn a_shell_that_cant_be_held_on_to_is_an_error() {
        const LOST: &str = "reaped by something else";
        for (refused, script, reaped_before, message) in [
            (Some(Refused::Handle), "sleep 600 & wait", None, "no handle"),
            (None, "exit 0", Some(true), LOST),
            // Found first, and only then reaped.
            (None, "sleep 0.5", Some(false), LOST),
        ] {
            let here = OnThisThread::new();
            REFUSED.set(refused);
            let pid = Rc::new(Cell::new(0));
            let seen = Rc::clone(&pid);
            HOOK.set(Some(Box::new(move |step| match step {
                Step::Spawned(pid) => {
                    seen.set(pid);
                    if reaped_before == Some(true) {
                        reap_behind_our_back(pid);
                    }
                }
                Step::Identified(pid) if reaped_before == Some(false) => {
                    reap_behind_our_back(pid);
                }
                _ => {}
            })));
            let err = open(script).map(drop).expect_err(message);
            drop(here);
            assert!(err.to_string().contains(message), "{err}");
            assert_ne!(pid.get(), 0);
            wait_for(|| !is_taken(pid.get()).expect("ask"));
        }
    }

    /// Set for [`ignoring_sigchld`] when it runs as a process of its own.
    #[cfg(target_os = "linux")]
    const IGNORING_SIGCHLD: &str = "ATRIUM_TEST_IGNORING_SIGCHLD";

    /// Not a test by itself: the process that the next one starts. What it
    /// changes is the whole process's.
    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn ignoring_sigchld() {
        if std::env::var_os(IGNORING_SIGCHLD).is_none() {
            return;
        }
        for (handler, flags, works) in [
            (libc::SIG_IGN, 0, false),
            (libc::SIG_DFL, libc::SA_NOCLDWAIT, false),
            (libc::SIG_DFL, 0, true),
        ] {
            // SAFETY: zero is a valid `sigaction`, and no handler is installed.
            unsafe {
                let mut action: libc::sigaction = std::mem::zeroed();
                action.sa_sigaction = handler;
                action.sa_flags = flags;
                check(libc::sigaction(
                    libc::SIGCHLD,
                    &raw const action,
                    std::ptr::null_mut(),
                ))
                .expect("sigaction");
            }
            match open("exit 0") {
                Ok((mut pty, ..)) => {
                    assert!(works, "{handler} {flags}");
                    assert_eq!(pty.close(Duration::ZERO).await, Cleanup::Verified);
                }
                Err(err) => assert!(!works && err.to_string().contains("SIGCHLD"), "{err}"),
            }
        }
    }

    /// No terminal is opened while the kernel itself would reap the shell.
    #[cfg(target_os = "linux")]
    #[test]
    fn no_shell_starts_while_sigchld_is_ignored() {
        let status = helper("ignoring_sigchld", IGNORING_SIGCHLD).status();
        assert!(status.expect("run").success());
    }

    /// Time runs out when the shell has just been reaped, before the kernel is
    /// asked. That isn't a proof, although the session is empty.
    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn time_running_out_is_never_verified() {
        let (shell, members) = exited_fixture(FixtureSpec {
            ignore_hup: false,
            same_group: 0,
            own_group: 0,
            stay_alive: false,
        });
        assert_eq!(members, []);
        let time = TimeRunsOut::when(|steps| steps.last() == Some(&Step::Released));
        let cleanup = shell.close(Duration::ZERO);
        assert_eq!(time.end(), Some(vec![]));
        assert_eq!(cleanup, Cleanup::Unverified);
        assert!(shell.is_reaped());
        assert_eq!(shell.close(Duration::ZERO), Cleanup::Verified);
    }

    /// Recovery: time runs out during the first scan. The shell, which was
    /// stopped for it, is let go, and nobody is signalled after that.
    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn recovery_lets_the_shell_go_when_time_runs_out() {
        let (shell, job, recorded) = shell_with_a_job();
        let time = TimeRunsOut::when(|steps| steps.last() == Some(&Step::Scan));
        let cleanup = kill_recorded_session(&recorded);
        let after = time.end();
        let untouched = is_alive(&job);
        wait_for(|| shell.exit().expect("exit").is_some());
        let exit = shell.exit().expect("exit");
        let next_close = shell.close(Duration::ZERO);

        assert_eq!(after, Some(vec![Step::Released]));
        assert_eq!(cleanup, Cleanup::Unverified);
        assert!(untouched);
        assert_eq!(exit.and_then(|exit| exit.signal), Some(libc::SIGKILL));
        assert_eq!(next_close, Cleanup::Verified);
    }

    /// Finding 2. `/proc` belongs to another pid namespace, where a process of
    /// the session has the number that an unrelated process has here.
    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn processes_of_another_pid_namespace_are_never_signalled() {
        for abandon in [false, true] {
            let (shell, job) = exited_one(FixtureSpec {
                ignore_hup: false,
                same_group: 1,
                own_group: 0,
                stay_alive: false,
            });
            let mut victim = Victim::new();
            let fake = FakeProc::new("5007\t7");
            FakeProc::claim(&fake.0, victim.0.id(), shell.sid);
            let cleanup = if abandon {
                shell.abandon();
                shell.close(Duration::ZERO)
            } else {
                shell.close(Duration::ZERO)
            };
            drop(fake);
            victim.assert_untouched();
            // The shell's own group needs no `/proc`, nor does the proof.
            assert!(!is_alive(&job));
            assert_eq!(cleanup, Cleanup::Verified);
        }

        let mut command = Command::new("sleep");
        command.arg("600");
        let shell = own_session(command);
        let recorded = identify(shell.sid).expect("identify").expect("running");
        let mut victim = Victim::new();
        let fake = FakeProc::new("5007\t7");
        FakeProc::claim(&fake.0, victim.0.id(), shell.sid);
        FakeProc::claim(&fake.0, shell.sid, shell.sid);
        let cleanup = kill_recorded_session(&recorded);
        drop(fake);
        let exit = shell.exit().expect("exit");
        let closed = shell.close(Duration::ZERO);
        victim.assert_untouched();
        assert_eq!(cleanup, Cleanup::Unverified);
        assert_eq!(exit, None, "the recorded shell was killed");
        assert_eq!(closed, Cleanup::Verified);
    }

    /// A session of its own that runs `program`, which its caller closes.
    #[cfg(target_os = "linux")]
    fn own_session(mut command: Command) -> Shell {
        // SAFETY: `signal` with `SIG_DFL` and `setsid` are async-signal-safe
        // and touch no memory. Resetting `SIGHUP` matches `become_session_leader`
        // when the test runner itself runs with `SIGHUP` ignored.
        unsafe {
            command.pre_exec(|| {
                libc::signal(libc::SIGHUP, libc::SIG_DFL);
                check(libc::setsid()).map(drop)
            });
        }
        let pid = command.spawn().expect("spawn").id();
        Shell::new(pid, Weak::new())
    }

    #[cfg(target_os = "linux")]
    fn look_at(shell: &Shell) -> Look {
        let _state = shell.lock();
        let mut session = Session::new(shell.sid, Leader::Own(shell));
        session.look(later()).expect("look")
    }

    /// This test program, running only the helper `name` with `variable` set.
    #[cfg(target_os = "linux")]
    fn helper(name: &str, variable: &str) -> Command {
        let mut command = Command::new(std::env::current_exe().expect("test program"));
        command
            .args(["--exact", &format!("pty::tests::{name}")])
            .env(variable, "1")
            .stdout(std::process::Stdio::null());
        command
    }

    /// A number stays taken as long as a session has a member, whichever
    /// group that is in, also after the leader has been reaped.
    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn a_session_id_is_taken_until_the_last_member_is_gone() {
        for own_group in [false, true] {
            let spec = FixtureSpec {
                ignore_hup: false,
                same_group: usize::from(!own_group),
                own_group: usize::from(own_group),
                stay_alive: false,
            };
            let (shell, _) = exited_one(spec);
            let deadline = Instant::now() + Duration::from_secs(20);
            assert_eq!(look_at(&shell).members.len(), 1, "{spec:?}");
            // Reaped although a member is left, as if it hadn't been seen.
            assert!(shell.reap());
            let members = members_of(shell.sid);
            assert_eq!(members.len(), 1, "{spec:?}");
            assert!(is_taken(shell.sid).expect("ask"), "{spec:?}");
            assert_eq!(look_at(&shell).proof, Proof::None, "{spec:?}");

            signal_member(shell.sid, &members[0], &[libc::SIGKILL], later(), || true);
            while look_at(&shell).proof != Proof::Empty {
                assert!(Instant::now() < deadline, "the session goes on");
                std::thread::sleep(Duration::from_millis(1));
            }
            assert!(!is_taken(shell.sid).expect("ask"), "{spec:?}");
        }
    }

    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn a_close_after_the_shell_was_reaped_signals_nobody() {
        let (shell, _) = exited_one(FixtureSpec {
            ignore_hup: false,
            same_group: 1,
            own_group: 0,
            stay_alive: false,
        });
        while !shell.reap() {
            std::thread::sleep(Duration::from_millis(1));
        }
        assert_eq!(shell.close(Duration::ZERO), Cleanup::Unverified);
        let members = members_of(shell.sid);
        assert!(matches!(members[..], [Member { dead: false, .. }]));
        signal_member(shell.sid, &members[0], &[libc::SIGKILL], later(), || true);
        assert_eq!(shell.close(Duration::ZERO), Cleanup::Verified);
    }

    /// Set for [`exec_from_a_thread`] when it runs as a process of its own.
    #[cfg(target_os = "linux")]
    const EXEC_FROM_A_THREAD: &str = "ATRIUM_TEST_EXEC_FROM_A_THREAD";

    /// Not a test: the process that the next one starts. A thread that isn't
    /// the first one replaces the process with a new copy of it, forever.
    #[cfg(target_os = "linux")]
    #[test]
    fn exec_from_a_thread() {
        if std::env::var_os(EXEC_FROM_A_THREAD).is_none() {
            return;
        }
        let failed = std::thread::spawn(|| helper("exec_from_a_thread", EXEC_FROM_A_THREAD).exec());
        panic!("exec: {:?}", failed.join());
    }

    /// While a thread other than the first calls `exec`, Linux reports no
    /// session for the living process. It must not count as gone.
    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn a_member_in_the_middle_of_an_exec_isnt_missed() {
        let shell = own_session(helper("exec_from_a_thread", EXEC_FROM_A_THREAD));
        let recorded = || {
            let mut session = Session::new(
                shell.sid,
                Leader::Recorded {
                    start_time: read_member(shell.sid).unwrap().unwrap().1.born,
                    pin: None,
                },
            );
            session.look(later()).expect("look")
        };
        let (mut without_session, mut proofs) = (0, 0);
        let end = Instant::now() + Duration::from_millis(1500);
        while Instant::now() < end {
            for _ in 0..200 {
                let seen = read_member(shell.sid).expect("read");
                without_session += u32::from(matches!(seen, Some((-1, _))));
            }
            let proof = look_at(&shell).proof;
            proofs += u32::from(proof == Proof::Empty);
            proofs += u32::from(recorded().proof == Proof::Empty);
        }
        println!("seen without a session: {without_session} times");
        assert!(shell.exit().expect("exit").is_none(), "it ended early");
        assert_eq!(proofs, 0, "a living session counted as empty");
        assert_eq!(shell.close(Duration::ZERO), Cleanup::Verified);
    }

    /// Set for [`a_chain_of_processes`] when it runs as a process of its own.
    #[cfg(target_os = "linux")]
    const CHAIN: &str = "ATRIUM_TEST_CHAIN";

    /// Not a test: the process that the next one starts. Each process starts
    /// one more and exits, forever.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_chain_of_processes() {
        if std::env::var_os(CHAIN).is_none() {
            return;
        }
        loop {
            // SAFETY: from here on every process only calls `fork` and
            // `_exit`, which are async-signal-safe.
            match unsafe { libc::fork() } {
                0 => {}
                // SAFETY: as above.
                _ => unsafe { libc::_exit(0) },
            }
        }
    }

    /// The hardest session to see: at any moment it has one or two processes,
    /// each of which lives for a fraction of a millisecond. Many looks miss
    /// them all, and none of those may take the session for empty, also once
    /// the shell has been reaped.
    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn a_chain_of_short_lived_members_never_looks_empty() {
        let shell = own_session(helper("a_chain_of_processes", CHAIN));
        let unseen = (0..100)
            .filter(|_| look_at(&shell).members.is_empty())
            .count();
        println!("{unseen} of 100 looks saw nobody");
        while !shell.reap() {
            std::thread::sleep(Duration::from_millis(1));
        }
        let (mut looks, mut proofs) = (0, 0);
        let end = Instant::now() + Duration::from_millis(1500);
        while Instant::now() < end {
            looks += 1;
            proofs += u32::from(look_at(&shell).proof == Proof::Empty);
        }
        println!("{looks} looks, {proofs} said empty");
        // They share a process group, and the kernel signals a group at once,
        // so none escapes.
        let group = -i32::try_from(shell.sid).expect("pid");
        // SAFETY: `kill` has no memory-safety preconditions. The chain keeps
        // the group's id from being reused.
        let killed = unsafe { libc::kill(group, libc::SIGKILL) };
        assert_eq!(killed, 0, "the chain ended by itself");
        assert_eq!(proofs, 0, "a living session counted as empty");
        assert_eq!(shell.close(Duration::ZERO), Cleanup::Verified);
    }

    #[test]
    fn the_login_shell_is_found_whatever_the_first_buffer() {
        let shell = login_shell().expect("login shell");
        assert!(shell.is_absolute());
        for first_size in [0, 1, 7, 64 * 1024] {
            let again = passwd_shell(crate::current_euid(), first_size).expect("login shell");
            assert_eq!(again, shell, "first buffer of {first_size}");
        }
    }

    #[test]
    fn a_user_without_an_entry_has_no_login_shell() {
        // Outside the ranges that systems give out; -1 itself is reserved.
        let err = passwd_shell(u32::MAX - 7, 1024).expect_err("no such user");
        assert_eq!(err.kind(), io::ErrorKind::NotFound, "{err}");
    }

    #[test]
    fn an_empty_shell_field_is_bin_sh_and_a_relative_one_an_error() {
        assert_eq!(shell_from_entry(b"").unwrap(), PathBuf::from("/bin/sh"));
        let odd = shell_from_entry(b"/opt/\xffsh").unwrap();
        assert_eq!(odd.as_os_str().as_bytes(), b"/opt/\xffsh");
        let err = shell_from_entry(b"fish").expect_err("relative");
        assert_eq!(err.kind(), io::ErrorKind::InvalidData);
    }
}
