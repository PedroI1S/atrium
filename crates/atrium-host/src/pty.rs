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
//!   report its session any more, so it doesn't count there. The shell itself
//!   stays unreaped until the session is empty. That keeps its pid, and so
//!   the session id, from being reused while members are looked up and
//!   signalled.
//! - **`Verified` is proven.** A member could start another process and exit
//!   while every process is being looked at, hiding both. So seeing nobody
//!   counts only if no process started anywhere during the look; otherwise
//!   the look is repeated. A system that never pauses starting processes can
//!   therefore delay the answer, or turn it into `Unverified`.
//! - **Signals hit only members.** Each process is looked up again right
//!   before it is signalled. On Linux this goes through a pidfd, which closes
//!   the race with pid reuse. macOS has no such handle, so a pid reused in
//!   the few instructions between that check and `kill` would be hit.
//! - **If processes can't be listed reliably** (no `/proc`, or one mounted
//!   with `hidepid`), the cleanup is `Unverified`.

use std::ffi::{CStr, OsStr, OsString};
use std::fs::File;
use std::io::{self, Read, Write};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::path::PathBuf;
use std::pin::Pin;
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::task::{Context, Poll, ready};
use std::time::{Duration, Instant};

use atrium_protocol::thread::Cleanup;
use tokio::io::unix::AsyncFd;
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};

use crate::supervise::{
    LeaderExit, ProcessIdentity, SESSION_DRAIN_TIMEOUT, identify, identify_shell, shell_exit,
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
/// session on a thread of its own and reports nothing.
#[derive(Debug)]
pub struct Pty {
    pub identity: ProcessIdentity,
    shell: Arc<Shell>,
}

/// The terminal's output. Never back-pressures the shell: the daemon drains
/// it continuously (S10).
///
/// The end of the file means that no process has the terminal open any more.
/// It is **not** the shell's exit: a background job left behind keeps the
/// terminal open. [`Pty::wait_exited`] tells the exit.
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
    /// otherwise.
    pub fn spawn(spec: PtySpec) -> io::Result<(Pty, PtyReader, PtyWriter)> {
        if tokio::runtime::Handle::try_current().is_err() {
            return Err(io::Error::other("Pty::spawn needs a Tokio runtime"));
        }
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
        let child = command.spawn()?;
        // Closes this process's copies of the shell's side, without which the
        // reader would never see the end of the file.
        drop(command);

        let pid = child.id();
        let shell = Arc::new(Shell {
            sid: pid,
            master: Arc::clone(&master),
            state: Mutex::new(ShellState {
                child,
                reaped: false,
            }),
            reaped_exit: Mutex::new(None),
        });
        let path_env = spec
            .env
            .iter()
            .rev()
            .find_map(|(name, value)| (name == "PATH").then_some(value.as_os_str()));
        let identity = identify_shell(pid, &spec.program, &spec.cwd, path_env).and_then(|found| {
            if found.pgid == pid {
                Ok(found)
            } else {
                Err(io::Error::other(format!(
                    "terminal shell {pid} has pgid {}, expected {pid}",
                    found.pgid
                )))
            }
        });
        let identity = match identity {
            Ok(identity) => identity,
            Err(err) => {
                shell.abandon();
                return Err(err);
            }
        };
        Ok((
            Pty { identity, shell },
            PtyReader {
                master: Arc::clone(&master),
            },
            PtyWriter { master },
        ))
    }

    /// Sets the terminal's size; the foreground job gets `SIGWINCH`.
    pub fn resize(&self, cols: u16, rows: u16) -> io::Result<()> {
        set_size(self.shell.master.get_ref(), cols, rows)
    }

    /// Waits for the shell to exit, and says how, **without reaping it**:
    /// [`Pty::close`] must still follow (S13). Jobs may outlive the shell.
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
    /// Takes up to `grace` between the two signals and then up to
    /// `GROUP_DRAIN_TIMEOUT` (2 s), and returns as soon as the session is
    /// empty. Stopped processes are continued so that they see the `SIGHUP`.
    /// Keep draining the [`PtyReader`] meanwhile: a shell may wait for its
    /// last output to be read before it exits.
    ///
    /// Once polled it runs to the end, even if the future is dropped. Calling
    /// it again is safe: it returns `Verified` at once after a verified close,
    /// and tries again after an unverified one.
    pub fn close(&mut self, grace: Duration) -> crate::BoxFuture<'_, Cleanup> {
        let shell = Arc::clone(&self.shell);
        Box::pin(async move {
            tokio::task::spawn_blocking(move || shell.close(grace))
                .await
                .unwrap_or(Cleanup::Unverified)
        })
    }
}

impl Drop for Pty {
    fn drop(&mut self) {
        if self.shell.state.try_lock().is_ok_and(|state| state.reaped) {
            return;
        }
        let shell = Arc::clone(&self.shell);
        let spawned = std::thread::Builder::new()
            .name("atrium-pty-drop".to_owned())
            .spawn(move || shell.abandon());
        if spawned.is_err() {
            self.shell.abandon();
        }
    }
}

/// Recovery: [`crate::supervise::kill_recorded`]'s rules with the session in
/// place of the group.
///
/// - The shell still matches `recorded`: every member of its session is
///   `SIGKILL`ed until the session is empty (`Verified`) or
///   `GROUP_DRAIN_TIMEOUT` passes (`Unverified`).
/// - The shell is gone: nothing is killed. `Verified` if the session is empty
///   or empties within `GROUP_DRAIN_TIMEOUT`, `Unverified` otherwise.
/// - The pid belongs to another process, the shell can't be inspected, or
///   `recorded` isn't a session leader's: `Unverified`, nothing killed.
///
/// Blocks for up to `GROUP_DRAIN_TIMEOUT`; async callers should use
/// `tokio::task::spawn_blocking`.
pub fn kill_recorded_session(recorded: &ProcessIdentity) -> Cleanup {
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
    let kill = match identify(sid) {
        Err(_) => return Cleanup::Unverified,
        Ok(Some(live)) if live != *recorded => return Cleanup::Unverified,
        Ok(Some(_)) => true,
        Ok(None) => false,
    };
    let session = Session {
        sid,
        leader: Leader::Recorded {
            start_time: recorded.start_time,
        },
    };
    match session.wait_until_empty(SESSION_DRAIN_TIMEOUT, kill) {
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
    master: Master,
    /// Held for the whole of a close. Nobody signals the session without it,
    /// and the shell is reaped under it, so no one can signal a session id
    /// that has been given back.
    state: Mutex<ShellState>,
    /// How the shell exited, once it has been reaped. Held for a moment
    /// around each look at the unreaped shell and around reaping it, so that
    /// nobody looks at a pid that has been given back. Always taken after
    /// `state`, never before it.
    reaped_exit: Mutex<Option<LeaderExit>>,
}

#[derive(Debug)]
struct ShellState {
    child: Child,
    /// The session was empty and the shell has been reaped: `sid` may belong
    /// to somebody else now.
    reaped: bool,
}

impl Shell {
    fn lock(&self) -> MutexGuard<'_, ShellState> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// [`Pty::close`], blocking.
    fn close(&self, grace: Duration) -> Cleanup {
        let mut state = self.lock();
        self.close_locked(&mut state, grace)
    }

    fn close_locked(&self, state: &mut ShellState, grace: Duration) -> Cleanup {
        if state.reaped {
            return Cleanup::Verified;
        }
        let session = Session {
            sid: self.sid,
            leader: Leader::Unreaped {
                master: &self.master,
            },
        };
        let emptied = session
            .hang_up()
            .and_then(|()| session.wait_until_empty(grace, false))
            .and_then(|emptied| {
                Ok(emptied || session.wait_until_empty(SESSION_DRAIN_TIMEOUT, true)?)
            });
        if matches!(emptied, Ok(true)) && self.reap(state) {
            Cleanup::Verified
        } else {
            Cleanup::Unverified
        }
    }

    /// Reaps the shell if it has exited, and says whether it did.
    fn reap(&self, state: &mut ShellState) -> bool {
        let mut reaped_exit = self.lock_reaped_exit();
        if let Ok(Some(status)) = state.child.try_wait() {
            *reaped_exit = Some(LeaderExit {
                exit_code: status.code(),
                signal: status.signal(),
            });
            state.reaped = true;
        }
        state.reaped
    }

    fn lock_reaped_exit(&self) -> MutexGuard<'_, Option<LeaderExit>> {
        self.reaped_exit
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// How the shell exited, or `None` while it runs. Doesn't wait for a
    /// close that is under way.
    fn exit(&self) -> io::Result<Option<LeaderExit>> {
        match *self.lock_reaped_exit() {
            Some(exit) => Ok(Some(exit)),
            None => shell_exit(self.sid),
        }
    }

    /// Kills the session without a grace period and reaps the shell, for a
    /// terminal that nobody will close.
    fn abandon(&self) {
        let mut state = self.lock();
        if self.close_locked(&mut state, Duration::ZERO) == Cleanup::Unverified {
            // Nothing signals this session again, so its id may be released.
            let _ = state.child.kill();
            self.reap(&mut state);
        }
    }
}

/// A session by id, and what ties that id to the shell.
struct Session<'a> {
    sid: u32,
    leader: Leader<'a>,
}

enum Leader<'a> {
    /// An unreaped child of this process: the id can't be reused.
    Unreaped {
        #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
        master: &'a Master,
    },
    /// Started by an earlier daemon. The kernel keeps the id taken as long as
    /// the session has a member, so a leader with another start time means
    /// that the recorded session is empty.
    Recorded { start_time: u64 },
}

/// A process of a session.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Member {
    pid: u32,
    start_time: u64,
    /// Exited but not reaped: there is nothing left to signal.
    dead: bool,
}

/// One look at a session. Looking at every process isn't atomic.
#[derive(Debug)]
struct Look {
    /// Whoever was seen, the leader first: once it is dead it starts nothing
    /// new.
    members: Vec<Member>,
    /// No process started during the look, anywhere. Otherwise a member may
    /// have started another and exited before it was looked at, hiding both.
    complete: bool,
}

impl Look {
    /// Whether this look proves that the session has no member.
    fn proves_empty(&self) -> bool {
        self.members.is_empty() && self.complete
    }
}

impl Session<'_> {
    /// Whoever is left. An unreaped shell that has exited isn't counted.
    fn look(&self) -> io::Result<Look> {
        match self.leader {
            Leader::Unreaped { .. } => {
                // Asked before listing: a shell that had exited by then can't
                // start a process that the listing would miss.
                let exited = shell_exit(self.sid)?.is_some();
                let mut look = look_at_session(self.sid)?;
                let members = &mut look.members;
                if exited {
                    members.retain(|member| member.pid != self.sid);
                } else if members.first().is_none_or(|first| first.pid != self.sid) {
                    // Exiting: no longer listed, but not gone.
                    members.insert(
                        0,
                        Member {
                            pid: self.sid,
                            start_time: 0,
                            dead: true,
                        },
                    );
                }
                Ok(look)
            }
            Leader::Recorded { start_time } => {
                let look = look_at_session(self.sid)?;
                let reused = look
                    .members
                    .first()
                    .is_some_and(|first| first.pid == self.sid && first.start_time != start_time);
                Ok(if reused {
                    Look {
                        members: Vec::new(),
                        complete: true,
                    }
                } else {
                    look
                })
            }
        }
    }

    /// `SIGHUP` to every member, then `SIGCONT`, without which a stopped
    /// process wouldn't see it.
    fn hang_up(&self) -> io::Result<()> {
        for member in self.look()?.members {
            signal_member(self.sid, &member, &[libc::SIGHUP, libc::SIGCONT]);
        }
        Ok(())
    }

    /// Waits up to `wait` for the session to empty, and says whether it did.
    /// With `kill`, every member found on the way gets `SIGKILL`.
    ///
    /// It never says so without proof. On a system that starts processes all
    /// the time it can therefore take longer, or miss the deadline.
    fn wait_until_empty(&self, wait: Duration, kill: bool) -> io::Result<bool> {
        const LONGEST_PAUSE: Duration = Duration::from_millis(50);
        let deadline = Instant::now() + wait;
        let mut pause = Duration::from_millis(2);
        loop {
            let look = self.look()?;
            if look.proves_empty() {
                return Ok(true);
            }
            if kill {
                for member in &look.members {
                    signal_member(self.sid, member, &[libc::SIGKILL]);
                }
                self.discard_output();
            }
            let now = Instant::now();
            if now >= deadline {
                return Ok(false);
            }
            if look.members.is_empty() {
                // Nobody was seen: look again soon, for a quiet moment.
                pause = Duration::from_millis(1);
            }
            std::thread::sleep(pause.min(deadline - now));
            pause = (pause * 2).min(LONGEST_PAUSE);
        }
    }

    /// On macOS a session leader's exit waits until its terminal's output has
    /// been read (`ttywait` in XNU's `proc_exit`). The processes have had
    /// their grace period and are being killed, so a reader that has stopped
    /// doesn't get to hold that up.
    #[cfg(target_os = "macos")]
    fn discard_output(&self) {
        if let Leader::Unreaped { master } = self.leader {
            let mut sink = [0u8; 4096];
            // Non-blocking, so this ends when there is nothing to read. Bounded
            // because a process that can't be killed may go on writing.
            for _ in 0..256 {
                if !matches!(master.get_ref().read(&mut sink), Ok(n) if n > 0) {
                    break;
                }
            }
        }
    }

    #[cfg(not(target_os = "macos"))]
    fn discard_output(&self) {}
}

/// Every process whose session is `sid`, the leader first. An error if the
/// list can't be trusted.
#[cfg(target_os = "linux")]
fn look_at_session(sid: u32) -> io::Result<Look> {
    let started = crate::supervise::processes_started()?;
    let members = session_members(sid)?;
    Ok(Look {
        members,
        complete: crate::supervise::processes_started()? == started,
    })
}

#[cfg(target_os = "linux")]
fn session_members(sid: u32) -> io::Result<Vec<Member>> {
    let mut members = Vec::new();
    let mut init_seen = false;
    for entry in std::fs::read_dir("/proc")? {
        let name = entry?.file_name();
        let Some(pid) = name.to_str().and_then(|name| name.parse::<u32>().ok()) else {
            continue;
        };
        init_seen |= pid == 1;
        if let Some((session, member)) = read_member(pid)?
            && session == i64::from(sid)
        {
            members.push(member);
        }
    }
    // Every pid namespace has a process 1. If it isn't listed, `/proc` hides
    // other users' processes (`hidepid`), and the session may have some.
    if !init_seen {
        return Err(io::Error::other("/proc doesn't list every process"));
    }
    members.sort_by_key(|member| member.pid != sid);
    Ok(members)
}

/// The session and state of process `pid`, or `None` if there is none.
#[cfg(target_os = "linux")]
fn read_member(pid: u32) -> io::Result<Option<(i64, Member)>> {
    match std::fs::read(format!("/proc/{pid}/stat")) {
        Ok(stat) => parse_member(pid, &stat).map(Some),
        Err(err)
            if err.kind() == io::ErrorKind::NotFound || err.raw_os_error() == Some(libc::ESRCH) =>
        {
            Ok(None)
        }
        Err(err) => Err(err),
    }
}

/// Parses `/proc/<pid>/stat`. Unlike the parser in [`crate::supervise`], it
/// reads every process on the machine, so it takes bytes (a process name can
/// be any) and a session of -1 (the kernel's answer for one being reaped).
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
            start_time,
            dead,
        },
    ))
}

/// Sends `signals` to `member` if it is still that process and still in
/// session `sid`. Failures are left to show as a session that doesn't empty.
#[cfg(target_os = "linux")]
fn signal_member(sid: u32, member: &Member, signals: &[libc::c_int]) {
    let Ok(raw_pid) = i32::try_from(member.pid) else {
        return;
    };
    if member.dead || raw_pid <= 1 {
        return;
    }
    // SAFETY: `pidfd_open` takes a positive pid and no flags, and returns a
    // new descriptor or -1.
    let raw_fd = unsafe { libc::syscall(libc::SYS_pidfd_open, raw_pid, 0) };
    let Ok(raw_fd) = libc::c_int::try_from(raw_fd) else {
        return;
    };
    if raw_fd < 0 {
        return;
    }
    // SAFETY: `raw_fd` was just returned by `pidfd_open` (which sets
    // close-on-exec), is non-negative, and nothing else owns it.
    let pidfd = unsafe { OwnedFd::from_raw_fd(raw_fd) };
    // The listed process existed before the pidfd was opened. If it still
    // exists now, the pidfd can't be for another one.
    let unchanged = matches!(
        read_member(member.pid),
        Ok(Some((session, now))) if session == i64::from(sid) && now.start_time == member.start_time
    );
    if !unchanged {
        return;
    }
    for signal in signals {
        // SAFETY: `pidfd` is an open pidfd, and a null `siginfo_t` makes the
        // kernel fill it in as `kill` does.
        unsafe {
            libc::syscall(
                libc::SYS_pidfd_send_signal,
                pidfd.as_raw_fd(),
                *signal,
                std::ptr::null::<libc::siginfo_t>(),
                0,
            );
        }
    }
}

/// Every process whose session is `sid`, the leader first. Exited processes
/// have no session here, so none is `dead`.
#[cfg(target_os = "macos")]
fn look_at_session(sid: u32) -> io::Result<Look> {
    let mut before = macos_pids()?;
    before.sort_unstable();
    let members = macos_members(sid, &before)?;
    // Each list is one moment's. Without a new pid in the second one, whoever
    // runs then was in the first one too, and was looked at while running.
    let complete = macos_pids()?
        .iter()
        .all(|pid| before.binary_search(pid).is_ok());
    Ok(Look { members, complete })
}

#[cfg(target_os = "macos")]
fn macos_members(sid: u32, pids: &[libc::pid_t]) -> io::Result<Vec<Member>> {
    let mut members = Vec::new();
    for &raw_pid in pids {
        // 0 is the kernel, and `getsid(0)` would be about this process.
        let Some(pid) = u32::try_from(raw_pid).ok().filter(|pid| *pid > 0) else {
            continue;
        };
        if macos_session(raw_pid)? != Some(sid) {
            continue;
        }
        if let Some(start_time) = crate::supervise::macos_start_time(raw_pid)? {
            members.push(Member {
                pid,
                start_time,
                dead: false,
            });
        }
    }
    members.sort_by_key(|member| member.pid != sid);
    Ok(members)
}

#[cfg(target_os = "macos")]
fn macos_pids() -> io::Result<Vec<libc::pid_t>> {
    // SAFETY: without a buffer, `proc_listallpids` only returns how many
    // processes there are.
    let count = unsafe { libc::proc_listallpids(std::ptr::null_mut(), 0) };
    let mut capacity = usize::try_from(count).unwrap_or(0) + 256;
    loop {
        let mut pids: Vec<libc::pid_t> = vec![0; capacity];
        let bytes = libc::c_int::try_from(std::mem::size_of_val(pids.as_slice()))
            .map_err(|_| io::Error::other("too many processes to list"))?;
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
            return Ok(pids);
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
    let err = io::Error::last_os_error();
    if err.raw_os_error() == Some(libc::ESRCH) {
        Ok(None)
    } else {
        Err(err)
    }
}

/// Sends `signals` to `member` if it is still that process and still in
/// session `sid`. Failures are left to show as a session that doesn't empty.
#[cfg(target_os = "macos")]
fn signal_member(sid: u32, member: &Member, signals: &[libc::c_int]) {
    let Ok(raw_pid) = i32::try_from(member.pid) else {
        return;
    };
    if member.dead || raw_pid <= 1 {
        return;
    }
    for signal in signals {
        let unchanged = matches!(macos_session(raw_pid), Ok(Some(session)) if session == sid)
            && matches!(
                crate::supervise::macos_start_time(raw_pid),
                Ok(Some(start_time)) if start_time == member.start_time
            );
        if !unchanged {
            return;
        }
        // SAFETY: `raw_pid > 1`, so this addresses one process, which was a
        // member of the session just now. `kill` has no memory-safety
        // preconditions.
        unsafe { libc::kill(raw_pid, *signal) };
    }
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
    use super::*;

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
            start_time: 987,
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

    #[test]
    fn this_process_is_listed_in_its_own_session() {
        // SAFETY: `getsid(0)` only reads this process's session id.
        let sid = u32::try_from(unsafe { libc::getsid(0) }).expect("session id");
        let own = identify(std::process::id())
            .expect("identify")
            .expect("running");
        let members = look_at_session(sid).expect("look").members;
        assert!(members.contains(&Member {
            pid: own.pid,
            start_time: own.start_time,
            dead: false,
        }));
    }

    /// A pid that now belongs to another process (here: with another start
    /// time) or another session isn't signalled.
    #[test]
    fn only_the_listed_process_is_signalled() {
        let mut child = Command::new("sleep").arg("600").spawn().expect("sleep");
        let identity = identify(child.id()).expect("identify").expect("running");
        // SAFETY: `getsid` only reads kernel state.
        let sid = u32::try_from(unsafe { libc::getsid(0) }).expect("session id");
        let member = Member {
            pid: identity.pid,
            start_time: identity.start_time,
            dead: false,
        };
        let reused = Member {
            start_time: member.start_time + 1,
            ..member
        };
        signal_member(sid, &reused, &[libc::SIGKILL]);
        signal_member(sid + 1, &member, &[libc::SIGKILL]);
        std::thread::sleep(Duration::from_millis(50));
        let untouched = child.try_wait().expect("try_wait").is_none();
        signal_member(sid, &member, &[libc::SIGKILL]);
        let status = child.wait().expect("reap");
        assert!(untouched, "another process was signalled");
        assert_eq!(
            std::os::unix::process::ExitStatusExt::signal(&status),
            Some(libc::SIGKILL)
        );
    }

    /// A recorded session whose id now leads another process is empty, and
    /// the new one isn't listed.
    #[test]
    fn a_reused_session_id_means_the_recorded_session_is_empty() {
        // SAFETY: `getsid(0)` only reads this process's session id.
        let sid = u32::try_from(unsafe { libc::getsid(0) }).expect("session id");
        let Some(leader) = look_at_session(sid)
            .expect("look")
            .members
            .into_iter()
            .find(|member| member.pid == sid)
        else {
            // The leader of the session that runs the tests may be gone.
            return;
        };
        let session = |start_time| Session {
            sid,
            leader: Leader::Recorded { start_time },
        };
        let look = session(leader.start_time).look().unwrap();
        assert!(!look.members.is_empty() && !look.proves_empty());
        assert!(
            session(leader.start_time + 1)
                .look()
                .unwrap()
                .proves_empty()
        );
    }

    /// Seeing nobody is proof only if nothing started meanwhile.
    #[test]
    fn an_incomplete_look_proves_nothing() {
        let look = |members: &[Member], complete| Look {
            members: members.to_vec(),
            complete,
        };
        let dead = Member {
            pid: 42,
            start_time: 1,
            dead: true,
        };
        assert!(look(&[], true).proves_empty());
        assert!(!look(&[], false).proves_empty());
        assert!(!look(&[dead], true).proves_empty());

        // On a real system: a quiet look succeeds sooner or later.
        // SAFETY: `getsid(0)` only reads this process's session id.
        let sid = u32::try_from(unsafe { libc::getsid(0) }).expect("session id");
        let deadline = Instant::now() + Duration::from_secs(20);
        while !look_at_session(sid).expect("look").complete {
            assert!(Instant::now() < deadline, "no look was complete");
        }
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
