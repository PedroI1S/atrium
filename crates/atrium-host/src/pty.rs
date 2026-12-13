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
//!   report its session any more, so it doesn't count there. The shell stays
//!   unreaped as long as any other member is seen. That keeps its pid, and so
//!   the session id, from being reused while members are looked up and
//!   signalled.
//! - **`Verified` is proven.** No look at all processes proves that a session
//!   is empty: a member can start another process and exit while it is being
//!   looked for, hiding both. On Linux the proof is the kernel's answer that
//!   the session's id is free again (see `Session::look`). It doesn't depend
//!   on how busy the system is, nor on which processes `/proc` shows. macOS
//!   has no such question; `look_at_all` describes what is done there.
//! - **Signals hit only members.** Each process is looked up again right
//!   before it is signalled. On Linux this goes through a pidfd, which closes
//!   the race with pid reuse. macOS has no such handle, so a pid reused in
//!   the few instructions between that check and `kill` would be hit.
//! - **If `/proc` hides processes** (`hidepid`), those can't be ended, but
//!   they still keep the answer from being `Verified`.

#[cfg(any(target_os = "macos", test))]
use std::collections::HashSet;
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
                emptied: false,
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
    let mut session = Session {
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
    /// The shell has been reaped. On Linux that can come before the session
    /// is known to be empty (see [`Session::look`]); `sid` is then taken only
    /// as long as the session has members.
    reaped: bool,
    /// The session was empty: `sid` may belong to somebody else now.
    emptied: bool,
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
        if state.emptied {
            return Cleanup::Verified;
        }
        let pinned = !state.reaped;
        let mut session = Session {
            sid: self.sid,
            leader: Leader::Own { shell: self, state },
        };
        let emptied = if pinned {
            session
                .hang_up()
                .and_then(|()| session.wait_until_empty(grace, false))
                .and_then(|emptied| {
                    Ok(emptied || session.wait_until_empty(SESSION_DRAIN_TIMEOUT, true)?)
                })
        } else {
            // An earlier close reaped the shell and then ran out of time. `sid`
            // may have been given back since, and taken by a session whose
            // leader is gone too. So nobody is signalled any more.
            session.wait_until_empty(SESSION_DRAIN_TIMEOUT, false)
        };
        if matches!(emptied, Ok(true)) && self.reap(state) {
            state.emptied = true;
            Cleanup::Verified
        } else {
            Cleanup::Unverified
        }
    }

    /// Reaps the shell if it has exited, and says whether it has been reaped.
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
    /// A child of this process. The id can't be reused before it is reaped.
    Own {
        shell: &'a Shell,
        /// Only Linux reaps the shell during a look.
        #[cfg_attr(target_os = "macos", allow(dead_code))]
        state: &'a mut ShellState,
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

/// The start time of a member that the system doesn't tell. It matches no
/// process, so such a member isn't signalled.
const UNKNOWN_START: u64 = 0;

/// What a look at a session found.
#[derive(Debug)]
struct Look {
    /// Whoever was seen, the leader first: once it is dead it starts nothing
    /// new. Looking at every process isn't atomic, so somebody may be missing.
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
    /// Whoever is left. An unreaped shell that has exited isn't counted.
    ///
    /// **Proof.** The kernel keeps a number taken while any process has it as
    /// its pid, its group or its session, and a new process gets its session
    /// in the same step in which it appears. So once the shell is reaped, its
    /// number is free exactly when the session is empty, and one question
    /// answers that at once ([`is_taken`]). No look at all processes could:
    /// a member may start another and exit while it is being looked for. And
    /// since the shell itself also keeps the number, it is reaped when nobody
    /// else is seen. If somebody was missed, the number stays theirs.
    #[cfg(target_os = "linux")]
    fn look(&mut self) -> io::Result<Look> {
        let mut members = session_members(self.sid)?;
        let reused = match &mut self.leader {
            Leader::Own { shell, state } => {
                if !state.reaped {
                    if shell_exit(self.sid)?.is_some() {
                        members.retain(|member| member.pid != self.sid);
                    } else if members.first().is_none_or(|first| first.pid != self.sid) {
                        members.insert(0, exiting(self.sid));
                    }
                    if !members.is_empty() || !shell.reap(state) {
                        return Ok(Look {
                            members,
                            proof: Proof::None,
                        });
                    }
                }
                // Whoever has the pid of a reaped process is another one.
                read_member(self.sid)?.is_some()
            }
            // A session's leader can't change its session. (-1: see
            // `session_members`.)
            Leader::Recorded { start_time } => {
                read_member(self.sid)?.is_some_and(|(session, now)| {
                    session != -1
                        && (session != i64::from(self.sid) || now.start_time != *start_time)
                })
            }
        };
        // Not if `/proc` is another pid namespace's, with other pids.
        let reused = reused && crate::supervise::proc_has_our_pids()?;
        if reused {
            members.clear();
        }
        let empty = members.is_empty() && (reused || !is_taken(self.sid)?);
        Ok(Look {
            members,
            proof: if empty { Proof::Empty } else { Proof::None },
        })
    }

    /// Whoever is left. An unreaped shell that has exited isn't counted. For
    /// the proof see [`look_at_all`].
    #[cfg(target_os = "macos")]
    fn look(&mut self) -> io::Result<Look> {
        let look_at_session = |except| {
            let mut look = look_at_all(except, all_pids, |pid| look_at_process(pid, self.sid))?;
            look.members.sort_by_key(|member| member.pid != self.sid);
            io::Result::Ok(look)
        };
        match &self.leader {
            Leader::Own { .. } => {
                // Asked before listing: a shell that had exited by then can't
                // start a process that the listing would miss.
                let exited = shell_exit(self.sid)?.is_some();
                let mut look = look_at_session(exited.then_some(self.sid))?;
                let first = look.members.first();
                if !exited && first.is_none_or(|first| first.pid != self.sid) {
                    look.members.insert(0, exiting(self.sid));
                    look.proof = Proof::None;
                }
                Ok(look)
            }
            Leader::Recorded { start_time } => {
                let look = look_at_session(None)?;
                let reused = look.members.first().is_some_and(|first| {
                    first.pid == self.sid
                        && first.start_time != UNKNOWN_START
                        && first.start_time != *start_time
                });
                Ok(if reused {
                    Look {
                        members: Vec::new(),
                        proof: Proof::Empty,
                    }
                } else {
                    look
                })
            }
        }
    }

    /// `SIGHUP` to every member, then `SIGCONT`, without which a stopped
    /// process wouldn't see it.
    fn hang_up(&mut self) -> io::Result<()> {
        for member in self.look()?.members {
            signal_member(self.sid, &member, &[libc::SIGHUP, libc::SIGCONT]);
        }
        Ok(())
    }

    /// Waits up to `wait` for the session to empty, and says whether it did.
    /// With `kill`, every member found on the way gets `SIGKILL`.
    ///
    /// It never says so without proof ([`Session::look`]).
    fn wait_until_empty(&mut self, wait: Duration, kill: bool) -> io::Result<bool> {
        const LONGEST_PAUSE: Duration = Duration::from_millis(50);
        let deadline = Instant::now() + wait;
        let mut pause = Duration::from_millis(2);
        loop {
            let look = self.look()?;
            match look.proof {
                Proof::Empty => return Ok(true),
                // Nobody to wait for, and waiting won't bring a proof.
                #[cfg(any(target_os = "macos", test))]
                Proof::Impossible if look.members.is_empty() => return Ok(false),
                _ => {}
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
                // Nobody was seen, only without proof: look again soon.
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
        if let Leader::Own { shell, .. } = &self.leader {
            let mut sink = [0u8; 4096];
            // Non-blocking, so this ends when there is nothing to read. Bounded
            // because a process that can't be killed may go on writing.
            for _ in 0..256 {
                if !matches!(shell.master.get_ref().read(&mut sink), Ok(n) if n > 0) {
                    break;
                }
            }
        }
    }

    #[cfg(not(target_os = "macos"))]
    fn discard_output(&self) {}
}

/// The shell when it is no longer listed but hasn't finished exiting.
fn exiting(sid: u32) -> Member {
    Member {
        pid: sid,
        start_time: UNKNOWN_START,
        dead: true,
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
/// (the kernel then says -1 for its session).
#[cfg(target_os = "linux")]
fn session_members(sid: u32) -> io::Result<Vec<Member>> {
    let mut members = Vec::new();
    for entry in std::fs::read_dir("/proc")? {
        let name = entry?.file_name();
        let Some(pid) = name.to_str().and_then(|name| name.parse::<u32>().ok()) else {
            continue;
        };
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
    /// Not in the session.
    Other,
    /// Gone, or on its way: whose it was can't be told any more.
    Vanished,
    /// The same, but it stays listed until its parent reaps it. It starts
    /// nothing from now on, so one look at it is enough.
    Exited,
    /// There, but the system won't say whose it is. Looking again won't help.
    Refused,
}

/// The pids of all processes.
#[cfg(any(target_os = "macos", test))]
struct Listing {
    pids: Vec<u32>,
    /// Every process that was there at the moment of the list is in it.
    whole: bool,
}

/// Looks at every process until no member can have been missed. `except` is
/// the pid of a shell that is known to have exited. For macOS, where a list is
/// one moment's and nothing better is known; compiled elsewhere for its tests.
///
/// **Why a round with a whole list in which nothing had vanished is proof**,
/// if nobody was seen: every process there was at the moment of that list is
/// in it, and each of them was looked at, in this round or an earlier one, and
/// wasn't a member. (Once outside, always outside: no process can join an
/// existing session.) So at that moment the session had no member, and without
/// one it gets no new one.
///
/// Where a process had gone before it was looked at, it may have been a
/// member that left a child behind. The next round lists again and looks only
/// at those it doesn't know. That takes far less time than the first, so few
/// vanish during it or none. But where others start very short-lived processes
/// without a pause, every round can have one, and a close can be late or
/// unverified. (It relies on a pid not being reused within one look, a few
/// milliseconds: macOS hands them out in order.)
#[cfg(any(target_os = "macos", test))]
fn look_at_all(
    except: Option<u32>,
    mut list: impl FnMut() -> io::Result<Listing>,
    mut look_at: impl FnMut(u32) -> io::Result<Seen>,
) -> io::Result<Look> {
    /// Then the caller decides whether there is time to start again.
    const ROUNDS: usize = 64;
    let mut known: HashSet<u32> = except.into_iter().collect();
    let mut members = Vec::new();
    let mut refused = false;
    for _ in 0..ROUNDS {
        let listing = list()?;
        let mut missed = !listing.whole;
        for pid in listing.pids {
            if known.contains(&pid) {
                continue;
            }
            match look_at(pid)? {
                Seen::Vanished => {
                    missed = true;
                    continue;
                }
                Seen::Exited => missed = true,
                Seen::Refused => refused = true,
                Seen::Member(member) => members.push(member),
                Seen::Other => {}
            }
            known.insert(pid);
        }
        // Whoever was seen answers the question already, and so does a
        // refusal.
        if refused {
            return Ok(Look {
                members,
                proof: Proof::Impossible,
            });
        }
        if !missed || !members.is_empty() {
            let proof = if members.is_empty() {
                Proof::Empty
            } else {
                Proof::None
            };
            return Ok(Look { members, proof });
        }
    }
    Ok(Look {
        members,
        proof: Proof::None,
    })
}

/// The session and state of process `pid`, or `None` if there is none or
/// `/proc` refuses to show it (`hidepid=1`).
#[cfg(target_os = "linux")]
fn read_member(pid: u32) -> io::Result<Option<(i64, Member)>> {
    match std::fs::read(format!("/proc/{pid}/stat")) {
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

/// Exited processes have no session here, so no member is `dead`.
#[cfg(target_os = "macos")]
fn look_at_process(pid: u32, sid: u32) -> io::Result<Seen> {
    let Ok(raw_pid) = libc::pid_t::try_from(pid) else {
        return Ok(Seen::Other);
    };
    let session = match macos_session(raw_pid) {
        Err(err) if err.kind() == io::ErrorKind::PermissionDenied => return Ok(Seen::Refused),
        session => session?,
    };
    match session {
        Some(session) if session != sid => return Ok(Seen::Other),
        Some(_) => {
            let start_time = match crate::supervise::macos_start_time(raw_pid) {
                // Another user's, such as a `sudo`: a member all the same.
                Err(err) if err.kind() == io::ErrorKind::PermissionDenied => Some(UNKNOWN_START),
                start_time => start_time?,
            };
            if let Some(start_time) = start_time {
                return Ok(Seen::Member(Member {
                    pid,
                    start_time,
                    dead: false,
                }));
            }
        }
        None => {
            if crate::supervise::macos_is_past_exit(raw_pid)? {
                return Ok(Seen::Exited);
            }
        }
    }
    Ok(Seen::Vanished)
}

/// The kernel makes the list in one go, under the lock that also covers
/// starting and reaping (XNU's `proc_listpids`), so it is one moment's. But it
/// chooses the list's size just before, and the newest come first: if many
/// start in between, the oldest are cut off. launchd is the oldest of all.
#[cfg(target_os = "macos")]
fn all_pids() -> io::Result<Listing> {
    let pids: Vec<u32> = macos_pids()?
        .into_iter()
        // 0 is the kernel, and `getsid(0)` would be about this process.
        .filter_map(|pid| u32::try_from(pid).ok().filter(|pid| *pid > 0))
        .collect();
    let whole = pids.contains(&1);
    Ok(Listing { pids, whole })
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
        let start_time = identify(sid)
            .expect("identify")
            .map_or(0, |it| it.start_time);
        let mut session = Session {
            sid,
            leader: Leader::Recorded { start_time },
        };
        let members = session.look().expect("look").members;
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
        let Some(leader) = identify(sid).expect("identify") else {
            // The leader of the session that runs the tests may be gone.
            return;
        };
        let session = |start_time| Session {
            sid,
            leader: Leader::Recorded { start_time },
        };
        let look = session(leader.start_time).look().unwrap();
        assert!(!look.members.is_empty() && look.proof != Proof::Empty);
        assert!(session(leader.start_time + 1).look().unwrap().proof == Proof::Empty);
    }

    /// Runs [`look_at_all`] over scripted lists (the last one repeats), and
    /// returns the look, the pids looked at, and how many lists it took.
    fn scripted(
        except: Option<u32>,
        lists: &[&[u32]],
        seen: impl Fn(u32) -> Seen,
    ) -> (Look, Vec<u32>, usize) {
        let (mut rounds, mut looked_at) = (0, Vec::new());
        let look = look_at_all(
            except,
            || {
                let list = lists[rounds.min(lists.len() - 1)];
                rounds += 1;
                // A list without process 1 stands for one that isn't whole.
                Ok(Listing {
                    pids: list.to_vec(),
                    whole: list.contains(&1),
                })
            },
            |pid| {
                looked_at.push(pid);
                Ok(seen(pid))
            },
        )
        .expect("look");
        (look, looked_at, rounds)
    }

    fn member(pid: u32, dead: bool) -> Seen {
        Seen::Member(Member {
            pid,
            start_time: 1,
            dead,
        })
    }

    /// A member starts another process and exits before it is looked at: the
    /// first list has only the parent, and the look at it finds nothing.
    #[test]
    fn a_member_that_hides_its_child_is_found_out() {
        for gone in [Seen::Vanished, Seen::Exited] {
            let (look, ..) = scripted(None, &[&[1, 50], &[1, 50, 51]], |pid| match pid {
                50 => gone,
                51 => member(51, false),
                _ => Seen::Other,
            });
            assert!(look.proof != Proof::Empty);
            assert_eq!(look.members.len(), 1, "{gone:?}");
        }
        // The child did the same: one round more.
        let (look, ..) = scripted(None, &[&[1, 50], &[1, 51], &[1, 52]], |pid| match pid {
            50 | 51 => Seen::Vanished,
            52 => member(52, false),
            _ => Seen::Other,
        });
        assert_eq!(look.members.len(), 1);
    }

    /// Processes of others that start all the time don't prevent the proof,
    /// and nobody is looked at twice.
    #[test]
    fn others_starting_and_exiting_dont_prevent_the_proof() {
        // New ones in the only list that matters, all of them identified.
        let (look, _, rounds) = scripted(None, &[&[1, 2, 60, 61]], |_| Seen::Other);
        assert!(look.proof == Proof::Empty);
        assert_eq!(rounds, 1);

        // 60 had gone; by the second round 62 is new and is identified.
        let (look, looked_at, rounds) =
            scripted(None, &[&[1, 60, 61], &[1, 61, 62]], |pid| match pid {
                60 => Seen::Vanished,
                _ => Seen::Other,
            });
        assert!(look.proof == Proof::Empty);
        assert_eq!((looked_at, rounds), (vec![1, 60, 61, 62], 2));

        // A zombie that stays listed takes one more round, not all of them.
        let (look, looked_at, _) = scripted(None, &[&[1, 60]], |pid| match pid {
            60 => Seen::Exited,
            _ => Seen::Other,
        });
        assert!(look.proof == Proof::Empty);
        assert_eq!(looked_at, [1, 60]);
    }

    /// Without proof the answer is "not empty", and a process that is dead
    /// but not reaped still counts, except for the shell itself.
    #[test]
    fn a_look_without_proof_or_with_a_zombie_isnt_empty() {
        let (look, ..) = scripted(None, &[&[1, 60]], |_| Seen::Vanished);
        assert!(look.members.is_empty() && look.proof != Proof::Empty);

        let zombies = |pid| {
            if pid == 1 {
                Seen::Other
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
            _ => Seen::Other,
        });
        assert_eq!((look.members.len(), rounds), (1, 2));
        assert!(scripted(None, &[&[60]], |_| Seen::Other).0.proof != Proof::Empty);

        let refusing = |pid| match pid {
            60 => Seen::Refused,
            61 => member(61, false),
            _ => Seen::Other,
        };
        let (look, _, rounds) = scripted(None, &[&[1, 60]], refusing);
        assert_eq!(look.proof, Proof::Impossible);
        assert_eq!(rounds, 1, "asking again doesn't help");
        assert_eq!(scripted(None, &[&[1, 60, 61]], refusing).0.members.len(), 1);
    }

    /// A session of its own that runs `program`, which its caller reaps
    /// through [`Session::look`].
    #[cfg(target_os = "linux")]
    fn own_session(mut command: Command) -> Shell {
        // SAFETY: `setsid` is async-signal-safe and touches no memory.
        unsafe {
            command.pre_exec(|| check(libc::setsid()).map(drop));
        }
        let child = command.spawn().expect("spawn");
        let (master, _shell_side) = open_terminal(80, 24).expect("open terminal");
        Shell {
            sid: child.id(),
            // SAFETY: as in `Pty::spawn`: the descriptor is the file's own and
            // stays the same while it is registered.
            master: Arc::new(unsafe { AsyncFd::register(master) }.expect("register")),
            state: Mutex::new(ShellState {
                child,
                reaped: false,
                emptied: false,
            }),
            reaped_exit: Mutex::new(None),
        }
    }

    #[cfg(target_os = "linux")]
    fn look_at(shell: &Shell) -> Look {
        let mut state = shell.lock();
        let mut session = Session {
            sid: shell.sid,
            leader: Leader::Own {
                shell,
                state: &mut state,
            },
        };
        session.look().expect("look")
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
        for script in ["sleep 600 &", "set -m; sleep 600 &"] {
            let mut command = Command::new("/bin/sh");
            command.args(["-c", script]);
            let shell = own_session(command);
            let deadline = Instant::now() + Duration::from_secs(20);
            while shell.exit().expect("exit").is_none() {
                assert!(Instant::now() < deadline, "the shell goes on");
                std::thread::sleep(Duration::from_millis(1));
            }
            assert_eq!(look_at(&shell).members.len(), 1, "{script}");
            // Reaped although a member is left, as if it hadn't been seen.
            assert!(shell.reap(&mut shell.lock()));
            let members = session_members(shell.sid).expect("members");
            assert_eq!(members.len(), 1, "{script}");
            assert!(is_taken(shell.sid).expect("ask"), "{script}");
            assert_eq!(look_at(&shell).proof, Proof::None, "{script}");

            signal_member(shell.sid, &members[0], &[libc::SIGKILL]);
            while look_at(&shell).proof != Proof::Empty {
                assert!(Instant::now() < deadline, "the session goes on");
                std::thread::sleep(Duration::from_millis(1));
            }
            assert!(!is_taken(shell.sid).expect("ask"), "{script}");
        }
    }

    /// After the shell has been reaped without proof, a later close signals
    /// nobody: the id may be another session's by then.
    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn a_close_after_the_shell_was_reaped_signals_nobody() {
        let mut command = Command::new("/bin/sh");
        command.args(["-c", "sleep 600 &"]);
        let shell = own_session(command);
        while !shell.reap(&mut shell.lock()) {
            std::thread::sleep(Duration::from_millis(1));
        }
        assert_eq!(shell.close(Duration::ZERO), Cleanup::Unverified);
        let members = session_members(shell.sid).expect("members");
        assert!(matches!(members[..], [Member { dead: false, .. }]));
        signal_member(shell.sid, &members[0], &[libc::SIGKILL]);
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
            let mut session = Session {
                sid: shell.sid,
                leader: Leader::Recorded {
                    start_time: read_member(shell.sid).unwrap().unwrap().1.start_time,
                },
            };
            session.look().expect("look")
        };
        let (mut without_session, mut proofs) = (0, 0);
        let end = Instant::now() + Duration::from_millis(1500);
        while Instant::now() < end {
            for _ in 0..200 {
                let seen = read_member(shell.sid).expect("read");
                without_session += u32::from(matches!(seen, Some((-1, _))));
            }
            proofs += u32::from(look_at(&shell).proof == Proof::Empty);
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
    /// them all, and none of those may take the session for empty.
    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn a_chain_of_short_lived_members_never_looks_empty() {
        let shell = own_session(helper("a_chain_of_processes", CHAIN));
        let (mut looks, mut unseen, mut proofs) = (0, 0, 0);
        let end = Instant::now() + Duration::from_millis(1500);
        while Instant::now() < end {
            let look = look_at(&shell);
            looks += 1;
            unseen += u32::from(look.members.is_empty());
            proofs += u32::from(look.proof == Proof::Empty);
        }
        // They share a process group, and the kernel signals a group at once,
        // so none escapes.
        let group = -i32::try_from(shell.sid).expect("pid");
        // SAFETY: `kill` has no memory-safety preconditions. The chain keeps
        // the group's id from being reused.
        let killed = unsafe { libc::kill(group, libc::SIGKILL) };
        assert_eq!(killed, 0, "the chain ended by itself");
        println!("{looks} looks, {unseen} saw nobody, {proofs} said empty");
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
