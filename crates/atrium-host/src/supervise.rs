//! Process supervision shared by every adapter and the daemon's crash
//! recovery (contract §10).
//!
//! - Every provider process starts as the leader of its own process group, so
//!   tool descendants are killed with it. Process groups don't contain
//!   descendants that deliberately detach (`setsid`); that's documented, not
//!   solved, until the sandbox.
//! - Identity is pid + start time + executable. A recorded identity that no
//!   longer matches is never killed: the thread becomes
//!   `Interrupted { cleanup: Unverified }`.

use std::io;
#[cfg(target_os = "linux")]
use std::path::Path;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use atrium_protocol::thread::Cleanup;
use serde::{Deserialize, Serialize};

/// Enough to recognise a process again after a daemon restart.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProcessIdentity {
    pub pid: u32,
    /// The process group id; equals `pid` for processes started here.
    pub pgid: u32,
    /// Platform start time (macOS `proc_pidinfo` start, Linux `/proc/<pid>/stat`
    /// field 22), in the platform's units. Only compared for equality.
    pub start_time: u64,
    pub executable: PathBuf,
}

/// A child started by [`spawn_group`].
#[derive(Debug)]
pub struct SupervisedChild {
    pub child: tokio::process::Child,
    pub identity: ProcessIdentity,
}

/// How a supervised process ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Termination {
    pub exit_code: Option<i32>,
    /// The group had to be killed after the grace period.
    pub killed: bool,
}

const GROUP_DRAIN_TIMEOUT: Duration = Duration::from_secs(2);
#[cfg(target_os = "macos")]
const MACOS_EPERM_EXIT_POLL: Duration = Duration::from_millis(50);

/// Spawns `command` as the leader of a new process group, with
/// `kill_on_drop`, and records its identity.
pub fn spawn_group(command: tokio::process::Command) -> io::Result<SupervisedChild> {
    spawn_recorded(command).map_err(|failure| failure.error)
}

/// Why [`spawn_recorded`] gave no process, and whether one is left (CR-33).
#[derive(Debug)]
pub struct SpawnFailure {
    pub error: io::Error,
    /// `Verified`: no process was started. `Unverified`: one was, or may have
    /// been. It was killed if its pid is known, and not seen to be gone.
    pub cleanup: Cleanup,
}

/// [`spawn_group`] for a caller that has recorded its intent (S13): after a
/// failure it may clear the record only if `cleanup` is `Verified`.
pub fn spawn_recorded(
    mut command: tokio::process::Command,
) -> Result<SupervisedChild, SpawnFailure> {
    let left = |error| SpawnFailure {
        error,
        cleanup: Cleanup::Unverified,
    };
    let raw_program = PathBuf::from(command.as_std().get_program());
    let raw_cwd = command.as_std().get_current_dir().map(PathBuf::from);
    let path = ChildPath::of(command.as_std());

    command.kill_on_drop(true);
    command.process_group(0);

    let mut child = command.spawn().map_err(|error| SpawnFailure {
        cleanup: cleanup_after_spawn_error(&error),
        error,
    })?;
    let Some(pid) = child.id() else {
        return Err(left(io::Error::other("spawned child has no pid")));
    };

    match identify_spawned(pid, &raw_program, raw_cwd.as_deref(), &path) {
        Ok(identity) if identity.pgid == pid => Ok(SupervisedChild { child, identity }),
        Ok(identity) => {
            let _ = signal_group(pid, libc::SIGKILL);
            let _ = child.start_kill();
            Err(left(io::Error::other(format!(
                "spawned child {pid} has pgid {}, expected {pid}",
                identity.pgid
            ))))
        }
        Err(err) => {
            let _ = signal_group(pid, libc::SIGKILL);
            let _ = child.start_kill();
            Err(left(err))
        }
    }
}

/// Tokio's `spawn` starts the process and then registers it and its pipes with
/// the event loop. If that fails, the process runs on and its pid is lost. Such
/// an error is the kernel's (no memory, too many watches) or Tokio's own (the
/// runtime is shutting down), which has no `errno`. The only error without one
/// from before the process is std's, for a NUL byte in the command.
fn cleanup_after_spawn_error(error: &io::Error) -> Cleanup {
    match error.raw_os_error() {
        Some(libc::ENOMEM | libc::ENOSPC) => Cleanup::Unverified,
        None if error.kind() != io::ErrorKind::InvalidInput => Cleanup::Unverified,
        _ => Cleanup::Verified,
    }
}

/// After the adapter's provider-specific soft stop: waits up to `grace` for
/// the leader, then `SIGKILL`s the whole group and the leader itself (by pid,
/// in case it has moved to another process group), and only then reaps the
/// leader (so neither its pid nor the group id can be reused in between; an
/// early exit is seen with `WNOWAIT`, without reaping). Also kills the group
/// when the leader exited on its own but descendants remain.
///
/// The caller must **not** reap `child.child` itself first (adapters call
/// `terminate`, never `wait` or `try_wait`); reaping the leader early would
/// release its pid and process group id for reuse before they can be
/// signalled. Returns `Ok` only once the process group is verified empty
/// (`ESRCH`).
///
/// How long it takes: up to `grace`, then the reap of the `SIGKILL`ed leader
/// (prompt, unless the kernel holds it, e.g. in uninterruptible sleep), then
/// up to 2 s for the rest of the group to drain. On macOS, a group kill that
/// answers `EPERM` while the leader is exiting adds up to 50 ms
/// (`MACOS_EPERM_EXIT_POLL`).
pub async fn terminate(child: &mut SupervisedChild, grace: Duration) -> io::Result<Termination> {
    let (pid, pgid) = check_unreaped_leader(child)?;
    let exited_in_grace = wait_until_exited_no_reap(pid, grace).await?;
    let macos_zombie_eperm = kill_group_while_unreaped(pid, pgid).await?;
    kill_leader_while_unreaped(&mut child.child)?;

    let status = child.child.wait().await?;
    wait_for_group_drain(pgid, GROUP_DRAIN_TIMEOUT).await;

    finish_termination(pgid, macos_zombie_eperm, status, exited_in_grace)
}

/// Blocking variant of [`terminate`] that does not use any tokio runtime
/// reactor. Safe to call from `Drop` on a plain thread even while the runtime
/// that spawned `child` is blocked or shutting down.
///
/// Follows the same order as [`terminate`]: check for an early exit without
/// reaping (`WNOWAIT`), `SIGKILL` the group and then the leader by pid while
/// the leader is unreaped, wait for and reap the leader without touching a
/// tokio reactor (through `waitid(WNOWAIT)` + [`tokio::process::Child::try_wait`],
/// so `Child` marks itself reaped and `kill_on_drop` does not act again), then
/// verify the group is empty (`ESRCH`).
///
/// The caller must **not** reap `child.child` first, through tokio or
/// otherwise (`waitpid(-1)` included): only a reap through tokio is detected,
/// and any other one releases the pid and group id before they are signalled.
///
/// It blocks the calling thread for up to `grace`, then for the reap of the
/// `SIGKILL`ed leader (prompt, but unbounded if the kernel holds the leader,
/// e.g. in uninterruptible sleep), then for up to 2 s while the rest of the
/// group drains. On macOS, a group kill that answers `EPERM` while the leader
/// is exiting adds up to 50 ms (`MACOS_EPERM_EXIT_POLL`).
pub fn terminate_blocking(child: &mut SupervisedChild, grace: Duration) -> io::Result<Termination> {
    let (pid, pgid) = check_unreaped_leader(child)?;
    let exited_in_grace = wait_until_exited_no_reap_sync(pid, grace)?;
    let macos_zombie_eperm = kill_group_while_unreaped_blocking(pid, pgid)?;
    kill_leader_while_unreaped(&mut child.child)?;

    let status = reap_leader_blocking(&mut child.child, pid)?;
    wait_for_group_drain_sync(pgid, GROUP_DRAIN_TIMEOUT);

    finish_termination(pgid, macos_zombie_eperm, status, exited_in_grace)
}

/// How the leader of a supervised group exited (M2 stage 1 contract §3.5,
/// CR-29). Both `None`: it exited, in a way the system didn't report.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct LeaderExit {
    pub exit_code: Option<i32>,
    pub signal: Option<i32>,
}

/// The longest pause between two looks at a running leader.
const EXIT_POLL_MAX: Duration = Duration::from_millis(50);

/// Waits for the leader to exit **without reaping it**, so its pid and group id
/// stay pinned and [`terminate`] must still follow (S13). Safe to drop at any
/// point: select it against a deadline, a cancel or the output.
///
/// Descendants may outlive the leader, and output ending says nothing about
/// either.
pub async fn wait_exited(child: &SupervisedChild) -> io::Result<LeaderExit> {
    let (pid, _) = check_unreaped_leader(child)?;
    let mut step = Duration::from_millis(1);
    loop {
        if let Some(exit) = peek_exit(pid)? {
            return Ok(exit);
        }
        tokio::time::sleep(step).await;
        step = (step * 2).min(EXIT_POLL_MAX);
    }
}

/// Asks the whole group to stop with `SIGTERM`, while the leader is unreaped.
/// It kills nothing: [`terminate`] must still follow. A group that has already
/// exited is not an error.
///
/// To give the whole group a grace period, wait for [`wait_group_exited`] with
/// that deadline and then call `terminate` with none. `terminate`'s own grace
/// is the leader's only: once the leader has exited it kills the rest at once.
pub fn request_stop(child: &SupervisedChild) -> io::Result<()> {
    let (_, pgid) = check_unreaped_leader(child)?;
    match signal_group(pgid, libc::SIGTERM) {
        Ok(()) => Ok(()),
        Err(err) if err.raw_os_error() == Some(libc::ESRCH) => Ok(()),
        // XNU answers `EPERM` for a group with only exiting or unreaped members,
        // also for a moment before `WNOWAIT` sees the exit (see
        // `try_kill_group`). Nothing is lost if it meant anything else: this
        // only asks, and `terminate` reports a group it can't kill.
        Err(err) if cfg!(target_os = "macos") && err.raw_os_error() == Some(libc::EPERM) => Ok(()),
        Err(err) => Err(err),
    }
}

/// Waits until no member of the group is alive, the leader included, **without
/// reaping the leader**: [`terminate`] must still follow (S13). Safe to drop at
/// any point.
///
/// It never returns early: a look that can't rule out a living member counts as
/// one. So it can return late, and never where other processes can't be seen
/// (Linux `hidepid`): always give it a deadline.
///
/// Once it is dropped, by a deadline or otherwise, the look that is under way
/// on another thread ends within one read of `/proc`, so it doesn't hold up a
/// runtime that is shutting down.
pub async fn wait_group_exited(child: &SupervisedChild) -> io::Result<()> {
    let (_, pgid) = check_unreaped_leader(child)?;
    wait_exited(child).await?;
    wait_until_dead(move |stop| platform_look_at_group(pgid, stop)).await
}

/// Looks, with pauses, until one look says [`GroupLook::Dead`].
async fn wait_until_dead(
    look: impl Fn(&LookStop) -> io::Result<GroupLook> + Clone + Send + 'static,
) -> io::Result<()> {
    let waiting = StopOnDrop::default();
    let mut step = Duration::from_millis(1);
    loop {
        // Looking reads every process's entry on Linux: not on a runtime thread.
        // There it can't be interrupted, only told to stop.
        let (look, stop) = (look.clone(), waiting.0.clone());
        let look = tokio::task::spawn_blocking(move || look(&stop));
        match look.await.map_err(io::Error::other)?? {
            GroupLook::Dead => return Ok(()),
            GroupLook::Alive => {
                tokio::time::sleep(step).await;
                step = (step * 2).min(EXIT_POLL_MAX);
            }
            // Nobody was seen: look again soon.
            #[cfg(target_os = "linux")]
            GroupLook::Unsure => tokio::time::sleep(Duration::from_millis(1)).await,
        }
    }
}

/// Tells a look that nobody waits for it any more.
#[derive(Debug, Clone, Default)]
struct LookStop(Arc<AtomicBool>);

impl LookStop {
    /// An error once nobody waits any more, to leave a look with: half a look
    /// proves nothing.
    fn check(&self) -> io::Result<()> {
        if self.0.load(Ordering::Acquire) {
            Err(io::Error::other("nobody waits for this look any more"))
        } else {
            Ok(())
        }
    }
}

/// Held by the wait that the looks are for.
#[derive(Debug, Default)]
struct StopOnDrop(LookStop);

impl Drop for StopOnDrop {
    fn drop(&mut self) {
        self.0.0.store(true, Ordering::Release);
    }
}

/// What one look at a process group proves.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum GroupLook {
    /// Every member has exited.
    Dead,
    /// A member is alive, or the look can't rule it out.
    Alive,
    /// None was seen, but processes kept starting meanwhile.
    #[cfg(target_os = "linux")]
    Unsure,
}

fn check_unreaped_leader(child: &SupervisedChild) -> io::Result<(u32, u32)> {
    if child.child.id().is_none() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "supervised child leader was already reaped before terminate",
        ));
    }
    Ok((child.identity.pid, child.identity.pgid))
}

enum GroupKillOutcome {
    Done,
    #[cfg(target_os = "macos")]
    CheckMacosEperm(io::Error),
}

fn try_kill_group(pgid: u32) -> io::Result<GroupKillOutcome> {
    // Send SIGKILL to the whole process group while the leader is still an
    // unreaped child (pinned in the process table, so `pgid` cannot have been
    // recycled by the kernel yet).
    //
    // XNU quirk (`bsd/kern/kern_sig.c`, `killpg1`): when `pgfind(pgid)` finds
    // the group solely because of exiting or unreaped `SZOMB` members
    // (`nfound == 0`), `kill(-pgid, sig)` returns `EPERM` rather than `0` or
    // `ESRCH`. If the leader is still mid-exit, `waitid(WNOWAIT)` may briefly
    // report `false` before `SZOMB` is visible; callers poll `peek_exited`
    // up to `MACOS_EPERM_EXIT_POLL` before treating `EPERM` as a real error.
    // Once the leader is reaped below, `kill(-pgid, 0)` becomes `ESRCH` if
    // the group truly held only that zombie.
    match signal_group(pgid, libc::SIGKILL) {
        Ok(()) => Ok(GroupKillOutcome::Done),
        Err(err) if err.raw_os_error() == Some(libc::ESRCH) => Ok(GroupKillOutcome::Done),
        #[cfg(target_os = "macos")]
        Err(err) if err.raw_os_error() == Some(libc::EPERM) => {
            Ok(GroupKillOutcome::CheckMacosEperm(err))
        }
        Err(err) => Err(err),
    }
}

async fn kill_group_while_unreaped(
    #[cfg_attr(not(target_os = "macos"), allow(unused_variables))] pid: u32,
    pgid: u32,
) -> io::Result<bool> {
    match try_kill_group(pgid)? {
        GroupKillOutcome::Done => Ok(false),
        #[cfg(target_os = "macos")]
        GroupKillOutcome::CheckMacosEperm(err) => {
            if wait_until_exited_no_reap(pid, MACOS_EPERM_EXIT_POLL).await? {
                Ok(true)
            } else {
                Err(err)
            }
        }
    }
}

fn kill_group_while_unreaped_blocking(
    #[cfg_attr(not(target_os = "macos"), allow(unused_variables))] pid: u32,
    pgid: u32,
) -> io::Result<bool> {
    match try_kill_group(pgid)? {
        GroupKillOutcome::Done => Ok(false),
        #[cfg(target_os = "macos")]
        GroupKillOutcome::CheckMacosEperm(err) => {
            if wait_until_exited_no_reap_sync(pid, MACOS_EPERM_EXIT_POLL)? {
                Ok(true)
            } else {
                Err(err)
            }
        }
    }
}

/// `SIGKILL`s the leader by pid, for a leader that has left its process
/// group (`setpgid` after [`spawn_group`]), which the group kill misses. The
/// leader is still an unreaped child of this process, so its pid can't have
/// been reused. Goes through std's `Child::kill` (via tokio's `start_kill`),
/// which sends nothing once the child is reaped. A leader that is already a
/// zombie may answer `ESRCH` (XNU); it is dead, so that is not an error.
fn kill_leader_while_unreaped(child: &mut tokio::process::Child) -> io::Result<()> {
    match child.start_kill() {
        Ok(()) => Ok(()),
        Err(err) if err.raw_os_error() == Some(libc::ESRCH) => Ok(()),
        Err(err) => Err(err),
    }
}

fn finish_termination(
    pgid: u32,
    macos_zombie_eperm: bool,
    status: std::process::ExitStatus,
    exited_in_grace: bool,
) -> io::Result<Termination> {
    if !group_is_empty(pgid) {
        if macos_zombie_eperm {
            return Err(io::Error::from_raw_os_error(libc::EPERM));
        }
        return Err(io::Error::new(
            io::ErrorKind::TimedOut,
            format!("process group {pgid} did not empty after SIGKILL"),
        ));
    }

    Ok(Termination {
        exit_code: status.code(),
        killed: !exited_in_grace,
    })
}

/// The identity of a running process, or `None` if there is none with `pid`.
pub fn identify(pid: u32) -> io::Result<Option<ProcessIdentity>> {
    let Ok(raw_pid) = i32::try_from(pid) else {
        return Ok(None);
    };
    if raw_pid <= 0 {
        return Ok(None);
    }
    platform_identify(pid, raw_pid)
}

/// Daemon recovery. If the leader still matches `recorded`, kills the group,
/// waits up to `GROUP_DRAIN_TIMEOUT` for it to drain, and returns `Verified`
/// only if the group is actually empty (`Unverified` if any member remains).
/// If the leader is gone: waits up to `GROUP_DRAIN_TIMEOUT` for the group to
/// drain without signalling it, then returns `Verified` if the group is empty
/// (`kill(-pgid, 0)` fails with `ESRCH`), otherwise `Unverified` and nothing is
/// killed (after a crash the group id may have been reused, and start times
/// can't prove descent). If the pid now belongs to another executable or can't
/// be inspected: `Unverified`, nothing killed.
///
/// This function blocks briefly while waiting for a process group to drain;
/// async callers should run it on `tokio::task::spawn_blocking`.
pub fn kill_recorded(recorded: &ProcessIdentity) -> Cleanup {
    if recorded.pid <= 1
        || recorded.pgid <= 1
        || i32::try_from(recorded.pid).is_err()
        || i32::try_from(recorded.pgid).is_err()
    {
        return Cleanup::Unverified;
    }

    match identify(recorded.pid) {
        Err(_) => Cleanup::Unverified,
        Ok(None) => {
            wait_for_group_drain_sync(recorded.pgid, GROUP_DRAIN_TIMEOUT);
            if group_is_empty(recorded.pgid) {
                Cleanup::Verified
            } else {
                Cleanup::Unverified
            }
        }
        Ok(Some(live)) => {
            if live != *recorded {
                return Cleanup::Unverified;
            }
            match signal_group(recorded.pgid, libc::SIGKILL) {
                Ok(()) => {}
                Err(err) if err.raw_os_error() == Some(libc::ESRCH) => {
                    return Cleanup::Verified;
                }
                Err(_) => return Cleanup::Unverified,
            }
            wait_for_group_drain_sync(recorded.pgid, GROUP_DRAIN_TIMEOUT);
            if group_is_empty(recorded.pgid) {
                Cleanup::Verified
            } else {
                Cleanup::Unverified
            }
        }
    }
}

fn current_pgid() -> libc::pid_t {
    // SAFETY: `getpgrp` takes no arguments, has no preconditions, and is
    // async-signal-safe and thread-safe on POSIX platforms.
    unsafe { libc::getpgrp() }
}

fn signal_group(pgid: u32, sig: libc::c_int) -> io::Result<()> {
    let raw_pgid = i32::try_from(pgid)
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "pgid out of i32 range"))?;
    if raw_pgid <= 1 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "refusing to signal pgid <= 1",
        ));
    }
    if raw_pgid == current_pgid() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "refusing to signal current process group",
        ));
    }
    // SAFETY: `raw_pgid >= 2` and `raw_pgid != getpgrp()` are checked above, so
    // `-raw_pgid <= -2` cannot overflow `i32`, never addresses `0` or `-1`, and
    // never targets the caller's own process group. `kill` has no memory-safety
    // preconditions.
    let rc = unsafe { libc::kill(-raw_pgid, sig) };
    if rc == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

fn group_is_empty(pgid: u32) -> bool {
    matches!(
        signal_group(pgid, 0),
        Err(err) if err.raw_os_error() == Some(libc::ESRCH)
    )
}

async fn wait_for_group_drain(pgid: u32, max_wait: Duration) {
    let deadline = tokio::time::Instant::now() + max_wait;
    while !group_is_empty(pgid) {
        let now = tokio::time::Instant::now();
        if now >= deadline {
            break;
        }
        tokio::time::sleep(Duration::from_millis(2).min(deadline - now)).await;
    }
}

fn wait_for_group_drain_sync(pgid: u32, max_wait: Duration) {
    let deadline = std::time::Instant::now() + max_wait;
    while !group_is_empty(pgid) {
        let now = std::time::Instant::now();
        if now >= deadline {
            break;
        }
        std::thread::sleep(Duration::from_millis(2).min(deadline - now));
    }
}

async fn wait_until_exited_no_reap(pid: u32, grace: Duration) -> io::Result<bool> {
    if peek_exited(pid)? {
        return Ok(true);
    }
    if grace.is_zero() {
        return Ok(false);
    }
    let deadline = tokio::time::Instant::now() + grace;
    let mut step = Duration::from_millis(1);
    loop {
        let now = tokio::time::Instant::now();
        if now >= deadline {
            return peek_exited(pid);
        }
        tokio::time::sleep(step.min(deadline - now)).await;
        if peek_exited(pid)? {
            return Ok(true);
        }
        step = (step * 2).min(Duration::from_millis(10));
    }
}

fn wait_until_exited_no_reap_sync(pid: u32, grace: Duration) -> io::Result<bool> {
    if peek_exited(pid)? {
        return Ok(true);
    }
    if grace.is_zero() {
        return Ok(false);
    }
    let deadline = std::time::Instant::now() + grace;
    let mut step = Duration::from_millis(1);
    loop {
        let now = std::time::Instant::now();
        if now >= deadline {
            return peek_exited(pid);
        }
        std::thread::sleep(step.min(deadline - now));
        if peek_exited(pid)? {
            return Ok(true);
        }
        step = (step * 2).min(Duration::from_millis(10));
    }
}

fn parse_raw_pid(pid: u32) -> io::Result<i32> {
    let raw_pid = i32::try_from(pid)
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "pid out of i32 range"))?;
    if raw_pid <= 0 {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "invalid pid"));
    }
    Ok(raw_pid)
}

/// Waits for child `pid` to exit without reaping it (`WNOWAIT`), then reaps
/// through [`tokio::process::Child::try_wait`] so tokio marks the child reaped
/// without touching the spawning runtime's reactor.
fn reap_leader_blocking(
    child: &mut tokio::process::Child,
    pid: u32,
) -> io::Result<std::process::ExitStatus> {
    if let Some(status) = child.try_wait()? {
        return Ok(status);
    }
    let raw_pid = parse_raw_pid(pid)?;
    loop {
        // SAFETY: `siginfo_t` is a C POD struct/union valid when all-bits-zero,
        // and `&mut info` is valid for the duration of `waitid`. `WNOWAIT`
        // leaves the zombie unreaped so `child.try_wait()` remains sole reaper.
        let rc = unsafe {
            let mut info: libc::siginfo_t = std::mem::zeroed();
            libc::waitid(
                libc::P_PID,
                raw_pid as libc::id_t,
                &mut info,
                libc::WEXITED | libc::WNOWAIT,
            )
        };
        if rc != 0 {
            let err = io::Error::last_os_error();
            if err.raw_os_error() == Some(libc::EINTR) {
                continue;
            }
            // `ECHILD` (someone else reaped the leader, e.g. `waitpid(-1)`)
            // is returned as is: std holds no cached status (the
            // `try_wait` above returned `None`), so retrying can't recover it.
            return Err(err);
        }
        if let Some(status) = child.try_wait()? {
            return Ok(status);
        }
    }
}

/// Checks whether child `pid` has exited without reaping it (`WNOWAIT`).
fn peek_exited(pid: u32) -> io::Result<bool> {
    Ok(peek_exit(pid)?.is_some())
}

/// How child `pid` exited, or `None` while it runs, without reaping it
/// (`WNOWAIT`). A child someone else reaped has exited, in an unknown way.
fn peek_exit(pid: u32) -> io::Result<Option<LeaderExit>> {
    let raw_pid = parse_raw_pid(pid)?;
    loop {
        // SAFETY: `siginfo_t` is a C POD struct/union valid when all-bits-zero.
        // `&mut info` is valid for the duration of `waitid`, and `WNOWAIT`
        // leaves any zombie unreaped so `tokio::process::Child` remains sole
        // reaper. On Linux, `libc::siginfo_t::si_pid()` is an `unsafe` union
        // field read (`_sifields._sigchld.si_pid`); calling it only when
        // `rc == 0` is sound because `waitid(WEXITED | WNOHANG | WNOWAIT)`
        // either populates the `SIGCHLD` union variant with the child's
        // non-zero PID or (when `WNOHANG` finds the child still running) leaves
        // `info` zero-initialized so `si_pid` reads `0`. `si_status()` reads the
        // same variant under the same condition.
        let (rc, si_pid, si_code, si_status) = unsafe {
            let mut info: libc::siginfo_t = std::mem::zeroed();
            let rc = libc::waitid(
                libc::P_PID,
                raw_pid as libc::id_t,
                &mut info,
                libc::WEXITED | libc::WNOHANG | libc::WNOWAIT,
            );
            let (si_pid, si_status) = if rc == 0 {
                #[cfg(target_os = "macos")]
                {
                    (info.si_pid, info.si_status)
                }
                #[cfg(target_os = "linux")]
                {
                    (info.si_pid(), info.si_status())
                }
            } else {
                (0, 0)
            };
            (rc, si_pid, info.si_code, si_status)
        };
        if rc == 0 {
            if si_pid == 0 {
                return Ok(None);
            }
            return Ok(Some(match si_code {
                libc::CLD_EXITED => LeaderExit {
                    // XNU also puts the top byte of `exit`'s argument in
                    // `si_status`, and only the first time it is asked.
                    exit_code: Some(si_status & 0xff),
                    signal: None,
                },
                libc::CLD_KILLED | libc::CLD_DUMPED => LeaderExit {
                    exit_code: None,
                    signal: Some(si_status),
                },
                _ => LeaderExit::default(),
            }));
        }
        let err = io::Error::last_os_error();
        match err.raw_os_error() {
            Some(libc::EINTR) => continue,
            Some(libc::ECHILD) => return Ok(Some(LeaderExit::default())),
            _ => return Err(err),
        }
    }
}

#[cfg(target_os = "linux")]
const VFORK_EXEC_POLL: Duration = Duration::from_millis(50);

/// Whether an observed child executable is still the parent's `mm` across a
/// Linux `CLONE_VFORK` wake before `exec_mmap` swaps `tsk->mm`.
#[cfg(any(target_os = "linux", test))]
fn is_pre_exec_vfork_exe(
    observed: &std::path::Path,
    self_exe: &std::path::Path,
    expected_exe: &std::path::Path,
) -> bool {
    observed == self_exe && expected_exe != self_exe
}

#[cfg(target_os = "linux")]
fn identify_after_vfork_exec(
    pid: u32,
    expected_exe: &std::path::Path,
) -> io::Result<Option<ProcessIdentity>> {
    parse_raw_pid(pid)?;
    let self_exe = std::fs::read_link("/proc/self/exe").ok();
    let deadline = std::time::Instant::now() + VFORK_EXEC_POLL;
    let mut first_try = true;
    loop {
        let Some(id) = linux_identify(pid, Some(expected_exe))? else {
            return Ok(None);
        };
        let Some(self_exe) = self_exe.as_deref() else {
            return Ok(Some(id));
        };
        if !is_pre_exec_vfork_exe(&id.executable, self_exe, expected_exe) {
            return Ok(Some(id));
        }
        let now = std::time::Instant::now();
        if now >= deadline {
            return Ok(Some(id));
        }
        if first_try {
            first_try = false;
            std::thread::yield_now();
        } else {
            std::thread::sleep(Duration::from_millis(1).min(deadline - now));
        }
    }
}

fn identify_spawned(
    pid: u32,
    raw_program: &std::path::Path,
    raw_cwd: Option<&std::path::Path>,
    path: &ChildPath,
) -> io::Result<ProcessIdentity> {
    let executable = resolve_spawn_executable(raw_program, raw_cwd, path);
    #[cfg(target_os = "linux")]
    let id = identify_after_vfork_exec(pid, &executable)?;
    #[cfg(not(target_os = "linux"))]
    let id = identify(pid)?;

    if let Some(id) = id {
        return Ok(id);
    }
    // The child we just spawned has not been waited on yet, so if `identify`
    // returned `None` it has already exited or is exiting (a zombie, or a
    // task that has dropped its memory and so has no executable to read yet).
    // Read its kernel `pgid` and `start_time` from its entry and resolve
    // `raw_program`: this identity's `executable` is a resolved guess, not
    // read from the kernel (a shebang script's real one is its interpreter).
    let raw_pid = i32::try_from(pid)
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "pid out of i32 range"))?;
    let (pgid, start_time) = platform_zombie_timings(raw_pid)?;
    Ok(ProcessIdentity {
        pid,
        pgid,
        start_time,
        executable,
    })
}

/// `PATH` in the environment of a child this process spawns.
#[derive(Debug, Clone, PartialEq, Eq)]
enum ChildPath {
    /// The command doesn't mention it: this process's own.
    Inherited,
    Set(std::ffi::OsString),
    /// The child has none.
    Unset,
}

impl ChildPath {
    /// After an `env_clear` without a new `PATH` this says `Inherited`, because
    /// std has no stable way to ask for it (`Command::get_env_clear`).
    fn of(command: &std::process::Command) -> Self {
        match command.get_envs().find(|(name, _)| *name == "PATH") {
            None => Self::Inherited,
            Some((_, Some(path))) => Self::Set(path.to_owned()),
            Some((_, None)) => Self::Unset,
        }
    }
}

/// The file that the spawn of `program` has run, as well as it can be told
/// afterwards. A guess: only a child that is already gone is recorded with it. A
/// wrong one can't get anything killed: recovery compares it with what the
/// kernel says of the pid, and refuses if they differ.
fn resolve_spawn_executable(
    program: &std::path::Path,
    cwd: Option<&std::path::Path>,
    path: &ChildPath,
) -> PathBuf {
    if program.components().count() > 1 || program.is_absolute() {
        let candidate = if program.is_absolute() {
            program.to_path_buf()
        } else if let Some(base) = cwd {
            base.join(program)
        } else {
            program.to_path_buf()
        };
        return std::fs::canonicalize(&candidate).unwrap_or(candidate);
    }
    let own = std::env::var_os("PATH");
    #[cfg(target_os = "linux")]
    let found = first_in_path(program, &linux_search_path(path, own), cwd, can_execute);
    #[cfg(not(target_os = "linux"))]
    let found = match path {
        ChildPath::Set(path) => Some(path.clone()),
        ChildPath::Inherited | ChildPath::Unset => own,
    }
    .and_then(|paths| first_in_path(program, &paths, None, |file| file.is_file()));
    found.unwrap_or_else(|| program.to_path_buf())
}

/// The first file named `program` in the folders of `paths` that `runs`. A
/// folder that isn't absolute is looked up from `cwd`.
fn first_in_path(
    program: &std::path::Path,
    paths: &std::ffi::OsStr,
    cwd: Option<&std::path::Path>,
    runs: impl Fn(&std::path::Path) -> bool,
) -> Option<PathBuf> {
    std::env::split_paths(paths)
        .map(|dir| match cwd {
            Some(cwd) => cwd.join(dir).join(program),
            None => dir.join(program),
        })
        .find(|candidate| runs(candidate))
        .map(|found| std::fs::canonicalize(&found).unwrap_or(found))
}

/// Where the C library's `execvp` looks when there is no `PATH`: glibc (since
/// 2.24) and musl.
#[cfg(any(target_os = "linux", test))]
const LIBC_DEFAULT_PATH: &str = if cfg!(target_env = "musl") {
    "/usr/local/bin:/bin:/usr/bin"
} else {
    "/bin:/usr/bin"
};

/// The folders in which the spawn of a child with `path` looks for its program,
/// given this process's `own` `PATH`.
///
/// It is always the child's `PATH` that counts. If the command changes it, std
/// doesn't use `posix_spawnp`, which would look in this process's: it forks,
/// puts the child's environment in place and calls `execvp`. So after an
/// `env_remove("PATH")` the C library finds none and takes its own default, and
/// never looks in this process's `PATH`.
#[cfg(any(target_os = "linux", test))]
fn linux_search_path(path: &ChildPath, own: Option<std::ffi::OsString>) -> std::ffi::OsString {
    match path {
        ChildPath::Set(path) => Some(path.clone()),
        ChildPath::Inherited => own,
        ChildPath::Unset => None,
    }
    .unwrap_or_else(|| LIBC_DEFAULT_PATH.into())
}

/// Whether `execve` lets this user run `file`: `execvp` goes on to the next
/// folder after `EACCES`. Asked with the effective ids, as `execve` does. A
/// script whose interpreter is missing passes here, but not there.
#[cfg(any(target_os = "linux", test))]
fn can_execute(file: &std::path::Path) -> bool {
    use std::os::unix::ffi::OsStrExt;

    if !file.is_file() {
        return false;
    }
    let Ok(file) = std::ffi::CString::new(file.as_os_str().as_bytes()) else {
        return false;
    };
    // SAFETY: `file` is a NUL-terminated string that lives through the call,
    // and `faccessat` only reads it.
    unsafe { libc::faccessat(libc::AT_FDCWD, file.as_ptr(), libc::X_OK, libc::AT_EACCESS) == 0 }
}

#[cfg(any(target_os = "macos", test))]
const MACOS_SZOMB: u32 = 5;

/// `PROC_FLAG_INEXIT` (`sys/proc_info.h`), which libc doesn't define.
#[cfg(any(target_os = "macos", test))]
const MACOS_PROC_FLAG_INEXIT: u32 = 4;

/// Non-zero `arg` tells XNU's `proc_pidinfo` (`bsd/kern/proc_info.c`) to fall
/// back to `proc_find_zombref` for exited zombies when `proc_find` misses them.
#[cfg(target_os = "macos")]
const MACOS_INCLUDE_ZOMBIES: u64 = 1;

/// Bounded retry window for [`platform_zombie_timings`] when XNU transiently
/// returns `ESRCH` for a still-owned, unreaped child mid-exit (`proc_refdrain`
/// before it is inserted into `zombproc`).
#[cfg(any(target_os = "macos", test))]
const MACOS_ZOMBIE_TIMINGS_POLL: Duration = Duration::from_millis(50);

/// Relevant fields extracted from XNU's `proc_bsdinfo`, kept platform-neutral
/// so the macOS exit-race and zombie-fallback logic is unit-tested on every OS.
#[cfg(any(target_os = "macos", test))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct MacosBsdSummary {
    pid: u32,
    ppid: u32,
    pgid: u32,
    status: u32,
    flags: u32,
    start_time: u64,
}

#[cfg(target_os = "macos")]
fn proc_bsd_info(raw_pid: i32) -> io::Result<Option<libc::proc_bsdinfo>> {
    proc_bsd_info_with_arg(raw_pid, 0)
}

#[cfg(target_os = "macos")]
fn proc_bsd_info_allowing_zombies(raw_pid: i32) -> io::Result<Option<libc::proc_bsdinfo>> {
    proc_bsd_info_with_arg(raw_pid, MACOS_INCLUDE_ZOMBIES)
}

#[cfg(target_os = "macos")]
fn proc_bsd_info_with_arg(raw_pid: i32, arg: u64) -> io::Result<Option<libc::proc_bsdinfo>> {
    let size = std::mem::size_of::<libc::proc_bsdinfo>();
    // SAFETY: `__error` returns this thread's valid `errno`. `proc_bsdinfo`
    // contains only integer and fixed-size array fields, so zero-initialization
    // is valid. `proc_pidinfo` with `PROC_PIDTBSDINFO` writes at most `size`
    // bytes to `&mut info`.
    let (ret, info) = unsafe {
        *libc::__error() = 0;
        let mut info: libc::proc_bsdinfo = std::mem::zeroed();
        let ret = libc::proc_pidinfo(
            raw_pid,
            libc::PROC_PIDTBSDINFO,
            arg,
            (&raw mut info).cast::<libc::c_void>(),
            size as libc::c_int,
        );
        (ret, info)
    };
    if ret <= 0 {
        let err = io::Error::last_os_error();
        return match err.raw_os_error() {
            Some(libc::ESRCH) => Ok(None),
            None | Some(0) => Err(io::Error::other("empty proc_bsdinfo response")),
            Some(_) => Err(err),
        };
    }
    if (ret as usize) < size {
        return Err(io::Error::other("short proc_bsdinfo response"));
    }
    Ok(Some(info))
}

#[cfg(target_os = "macos")]
fn proc_exe_path(raw_pid: i32) -> io::Result<PathBuf> {
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt;

    let mut buf = [0u8; libc::PROC_PIDPATHINFO_MAXSIZE as usize];
    // SAFETY: `__error` returns this thread's valid `errno`. `buf` is a
    // mutable stack buffer of `PROC_PIDPATHINFO_MAXSIZE` (4096) bytes,
    // matching `proc_pidpath`'s required buffer capacity.
    let ret = unsafe {
        *libc::__error() = 0;
        libc::proc_pidpath(
            raw_pid,
            buf.as_mut_ptr().cast::<libc::c_void>(),
            buf.len() as u32,
        )
    };
    if ret <= 0 {
        let err = io::Error::last_os_error();
        if matches!(err.raw_os_error(), None | Some(0)) {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                "empty proc_pidpath",
            ));
        }
        return Err(err);
    }
    let len = (ret as usize).min(buf.len());
    let slice = match buf[..len].iter().position(|&b| b == 0) {
        Some(nul) => &buf[..nul],
        None => &buf[..len],
    };
    if slice.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            "empty proc_pidpath",
        ));
    }
    Ok(PathBuf::from(OsStr::from_bytes(slice)))
}

#[cfg(target_os = "macos")]
fn bsd_start_time(info: &libc::proc_bsdinfo) -> u64 {
    info.pbi_start_tvsec
        .saturating_mul(1_000_000)
        .saturating_add(info.pbi_start_tvusec)
}

#[cfg(target_os = "macos")]
fn bsd_summary(info: &libc::proc_bsdinfo) -> MacosBsdSummary {
    MacosBsdSummary {
        pid: info.pbi_pid,
        ppid: info.pbi_ppid,
        pgid: info.pbi_pgid,
        status: info.pbi_status,
        flags: info.pbi_flags,
        start_time: bsd_start_time(info),
    }
}

/// Whether a `proc_pidpath` failure during macOS `identify` means the process
/// is gone or exiting (`Ok(None)`) rather than an unverifiable error (`Err`).
///
/// Mirrors Linux's [`judge_exe_read`]: if the follow-up live `proc_bsdinfo`
/// sees a different `start_time` or `pgid`, the PID changed in flight and we
/// fail closed (`false`). For the same process, `SZOMB` is gone for any error
/// and `PROC_FLAG_INEXIT` is gone for `NotFound` (`ENOENT` or empty path while
/// `p_textvp` is torn down); other errors (such as `EPERM`) stay errors.
#[cfg(any(target_os = "macos", test))]
fn macos_exe_error_is_exiting(
    err_kind: io::ErrorKind,
    first: &MacosBsdSummary,
    after: Option<&MacosBsdSummary>,
) -> bool {
    let Some(after) = after else {
        return true;
    };
    if after.start_time != first.start_time || after.pgid != first.pgid {
        return false;
    }
    after.status == MACOS_SZOMB
        || (err_kind == io::ErrorKind::NotFound && after.flags & MACOS_PROC_FLAG_INEXIT != 0)
}

#[cfg(target_os = "macos")]
fn platform_identify(pid: u32, raw_pid: i32) -> io::Result<Option<ProcessIdentity>> {
    let Some(info) = proc_bsd_info(raw_pid)? else {
        return Ok(None);
    };
    let first = bsd_summary(&info);
    if first.status == MACOS_SZOMB {
        return Ok(None);
    }
    match proc_exe_path(raw_pid) {
        Ok(executable) => Ok(Some(ProcessIdentity {
            pid,
            pgid: first.pgid,
            start_time: first.start_time,
            executable,
        })),
        Err(err) => {
            if err.raw_os_error() == Some(libc::ESRCH) {
                return Ok(None);
            }
            let after = proc_bsd_info(raw_pid)?.map(|info| bsd_summary(&info));
            if macos_exe_error_is_exiting(err.kind(), &first, after.as_ref()) {
                Ok(None)
            } else {
                Err(err)
            }
        }
    }
}

/// Looks for living members of group `pgid`, whose leader has exited. The
/// unreaped leader pins the group id, so it can't be another group's.
///
/// XNU builds the list in one hold of the process list lock, zombies included,
/// and a forked child is in it before its parent can exit. So a list with only
/// the leader is proof. Looking at the listed processes one by one wouldn't be:
/// one could fork and exit in between. Another member's zombie counts as alive
/// until its parent reaps it. The list is empty if the leader moved to another
/// group before it exited.
///
/// One system call, so there is nothing to stop in between; if the waiter
/// already went away before the call started, it is skipped.
#[cfg(target_os = "macos")]
fn platform_look_at_group(pgid: u32, stop: &LookStop) -> io::Result<GroupLook> {
    if stop.check().is_err() {
        return Ok(GroupLook::Alive);
    }
    /// `PROC_PGRP_ONLY` (`sys/proc_info.h`), which libc doesn't define.
    const PROC_PGRP_ONLY: u32 = 2;
    // The leader and one more are enough to tell.
    let mut pids = [0 as libc::pid_t; 64];
    let size = std::mem::size_of_val(&pids);
    // SAFETY: `__error` returns this thread's valid `errno`. `pids` is a
    // writable buffer of exactly `size` bytes for the whole call, `pid_t` has no
    // invalid bit patterns, and the kernel writes at most `size` bytes.
    let written = unsafe {
        // 0 is both an empty list and a failure; only a failure sets `errno`.
        *libc::__error() = 0;
        libc::proc_listpids(PROC_PGRP_ONLY, pgid, pids.as_mut_ptr().cast(), size as i32)
    };
    if written <= 0 {
        let err = io::Error::last_os_error();
        return match err.raw_os_error() {
            None | Some(0) => Ok(GroupLook::Dead),
            _ => Err(err),
        };
    }
    let listed = (written as usize / std::mem::size_of::<libc::pid_t>()).min(pids.len());
    let only_leader = pids[..listed]
        .iter()
        .all(|&pid| pid == 0 || pid == pgid as libc::pid_t);
    Ok(if only_leader {
        GroupLook::Dead
    } else {
        GroupLook::Alive
    })
}

/// Whether `raw_pid` is still a child of this process that has not been reaped
/// yet (running, mid-exit, or zombie), without reaping it (`WNOWAIT`).
#[cfg(target_os = "macos")]
fn owned_unreaped_child(raw_pid: i32) -> io::Result<bool> {
    loop {
        // SAFETY: `siginfo_t` is a C POD struct/union valid when all-bits-zero,
        // `&mut info` is valid for the duration of `waitid`, and `WNOWAIT`
        // leaves any exited child unreaped so `tokio::process::Child` remains
        // sole reaper.
        let rc = unsafe {
            let mut info: libc::siginfo_t = std::mem::zeroed();
            libc::waitid(
                libc::P_PID,
                raw_pid as libc::id_t,
                &mut info,
                libc::WEXITED | libc::WNOHANG | libc::WNOWAIT,
            )
        };
        if rc == 0 {
            return Ok(true);
        }
        let err = io::Error::last_os_error();
        match err.raw_os_error() {
            Some(libc::EINTR) => continue,
            Some(libc::ECHILD) => return Ok(false),
            _ => return Err(err),
        }
    }
}

/// Zombie-aware macOS fallback core for just-spawned, still-owned, unreaped
/// children, extracted so every ownership check, transient-exit retry, and
/// fail-closed path is unit-tested on every platform.
#[cfg(any(target_os = "macos", test))]
fn macos_zombie_timings_with(
    expected_pid: u32,
    current_pid: u32,
    max_wait: Duration,
    mut query_bsd: impl FnMut() -> io::Result<Option<MacosBsdSummary>>,
    mut is_owned_unreaped: impl FnMut() -> io::Result<bool>,
    mut pause: impl FnMut(Duration),
) -> io::Result<(u32, u64)> {
    let vanished = || io::Error::new(io::ErrorKind::NotFound, "spawned child vanished");
    let deadline = std::time::Instant::now() + max_wait;
    let mut first_retry = true;
    let mut step = Duration::from_millis(1);
    loop {
        if let Some(info) = query_bsd()? {
            // Confirm AFTER reading `proc_bsdinfo` that `expected_pid` is still
            // our unreaped child (and matches PID/PPID). Because our unreaped
            // child pins its PID until we reap it, holding it afterwards proves
            // the metadata read above belongs to this child rather than a
            // recycled PID.
            if info.pid == expected_pid && info.ppid == current_pid && is_owned_unreaped()? {
                return Ok((info.pgid, info.start_time));
            }
            return Err(vanished());
        }

        // `ESRCH` from zombie-aware `proc_pidinfo`: either the child was
        // already reaped (fail closed immediately) or it is transiently
        // mid-exit in XNU's `proc_refdrain` window before entering `zombproc`.
        if !is_owned_unreaped()? {
            return Err(vanished());
        }
        let now = std::time::Instant::now();
        if now >= deadline {
            return Err(vanished());
        }
        if first_retry {
            first_retry = false;
            pause(Duration::ZERO);
        } else {
            pause(step.min(deadline - now));
            step = (step * 2).min(Duration::from_millis(5));
        }
    }
}

#[cfg(target_os = "macos")]
fn platform_zombie_timings(raw_pid: i32) -> io::Result<(u32, u64)> {
    let expected_pid = u32::try_from(raw_pid)
        .ok()
        .filter(|&pid| pid > 0)
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "invalid pid"))?;
    let current_pid = std::process::id();
    macos_zombie_timings_with(
        expected_pid,
        current_pid,
        MACOS_ZOMBIE_TIMINGS_POLL,
        || Ok(proc_bsd_info_allowing_zombies(raw_pid)?.map(|info| bsd_summary(&info))),
        || owned_unreaped_child(raw_pid),
        |dur| {
            if dur.is_zero() {
                std::thread::yield_now();
            } else {
                std::thread::sleep(dur);
            }
        },
    )
}

/// `PF_EXITING`: the task is being torn down (`include/linux/sched.h`).
#[cfg(any(target_os = "linux", test))]
const PF_EXITING: u64 = 0x0000_0004;
/// `PF_KTHREAD`: a kernel thread, never a process Atrium started.
#[cfg(any(target_os = "linux", test))]
const PF_KTHREAD: u64 = 0x0020_0000;

/// What Linux `/proc/<pid>/stat` says about a task.
#[cfg(any(target_os = "linux", test))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct LinuxStat {
    /// Field 3.
    state: char,
    /// Field 9 (`task->flags`).
    flags: u64,
    /// Field 20: the threads of the process (the leader included, even once
    /// it has exited and is waiting for the others).
    num_threads: u64,
    /// Field 5.
    pgid: u32,
    /// Field 22.
    start_time: u64,
}

#[cfg(any(target_os = "linux", test))]
impl LinuxStat {
    /// The task is gone for good. A thread-group leader that has exited (`Z`)
    /// while other threads run is not: the process is alive, and only
    /// `/proc/<pid>/stat`, which reports the leader thread, says otherwise.
    fn is_dead(&self) -> bool {
        match self.state {
            'X' | 'x' => true,
            'Z' => self.num_threads <= 1,
            _ => false,
        }
    }

    /// Whether both were read from one process that stayed in its group.
    fn is_same_task(&self, other: &Self) -> bool {
        self.start_time == other.start_time && self.pgid == other.pgid
    }
}

/// Parses Linux `/proc/<pid>/stat`. `None` for a group of -1: the kernel has
/// already let go of the task that was read, so it has no process any more.
#[cfg(any(target_os = "linux", test))]
fn parse_linux_proc_stat(stat_text: &str) -> io::Result<Option<LinuxStat>> {
    fn bad(what: &'static str) -> io::Error {
        io::Error::new(io::ErrorKind::InvalidData, what)
    }
    let close_paren = stat_text
        .rfind(')')
        .ok_or_else(|| bad("malformed /proc/pid/stat"))?;
    let rest = stat_text[close_paren + 1..].trim_start();
    let mut fields = rest.split_whitespace();
    // Field 3: state
    let state = fields
        .next()
        .ok_or_else(|| bad("missing stat state"))?
        .chars()
        .next()
        .ok_or_else(|| bad("empty stat state"))?;
    // Field 4: ppid (skip), field 5: pgrp
    let _ppid = fields.next();
    let pgid: Option<u32> = match fields.next().ok_or_else(|| bad("missing stat pgrp"))? {
        "-1" => None,
        pgrp => Some(pgrp.parse().map_err(|_| bad("invalid stat pgrp"))?),
    };
    // Skip fields 6..=8 (session, tty_nr, tpgid) to reach field 9 (flags).
    let flags: u64 = fields
        .nth(3)
        .ok_or_else(|| bad("missing stat flags"))?
        .parse()
        .map_err(|_| bad("invalid stat flags"))?;
    // Skip fields 10..=19 (10 fields) to reach field 20 (num_threads), then
    // field 21 to reach field 22 (starttime).
    let num_threads: u64 = fields
        .nth(10)
        .ok_or_else(|| bad("missing stat num_threads"))?
        .parse()
        .map_err(|_| bad("invalid stat num_threads"))?;
    let start_time: u64 = fields
        .nth(1)
        .ok_or_else(|| bad("missing stat starttime"))?
        .parse()
        .map_err(|_| bad("invalid stat starttime"))?;
    Ok(pgid.map(|pgid| LinuxStat {
        state,
        flags,
        num_threads,
        pgid,
        start_time,
    }))
}

/// How often a stat is read before its answer is that it can't be told.
#[cfg(any(target_os = "linux", test))]
const STAT_READS: usize = 8;

/// The stat of whoever has a pid now, given how to `read` its text (`None`:
/// nobody has it).
///
/// A removed task (see [`parse_linux_proc_stat`]) isn't always the end of its
/// process: when a thread other than the first calls `exec`, it takes over the
/// pid and the old leader is removed. The pid has already passed on by then, so
/// reading again tells: there is nobody, or there is the process that lives. It
/// takes another such `exec` to be shown a removed task again.
#[cfg(any(target_os = "linux", test))]
fn linux_stat_with(
    mut read: impl FnMut() -> io::Result<Option<String>>,
) -> io::Result<Option<LinuxStat>> {
    for _ in 0..STAT_READS {
        let Some(text) = read()? else {
            return Ok(None);
        };
        if let Some(stat) = parse_linux_proc_stat(&text)? {
            return Ok(Some(stat));
        }
    }
    Err(io::Error::new(
        io::ErrorKind::WouldBlock,
        "the process keeps changing its first thread; try again",
    ))
}

/// What to make of an attempt to read `/proc/<pid>/exe`.
#[cfg(any(target_os = "linux", test))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ExeVerdict {
    /// The executable that was read belongs to the task `first` described.
    Identity,
    /// There is no running process to identify (`Ok(None)`).
    NoProcess,
    /// The answer can't be trusted (`Err`, so cleanup stays `Unverified`).
    Unverifiable,
}

/// The decision behind `platform_identify`, pure so that it is tested on every
/// platform. `exe` is the result of reading `/proc/<pid>/exe` (only the error
/// kind matters); `first` is the stat read before it and `after` the stat read
/// after it (`None` if `/proc/<pid>` is gone by then).
///
/// - Gone or replaced: `after` missing means no process now; a different
///   `start_time` or `pgid` means the pid was reused (or the group changed)
///   while we looked, and nothing read in between can be attributed to one
///   task (`Unverifiable`).
/// - Read succeeded and it is the same task: `Identity`.
/// - Read failed: `NoProcess` if the task is dead (`X`/`x`, or `Z` with no other
///   thread: see `LinuxStat::is_dead`), is exiting with no other thread
///   (`PF_EXITING` with `num_threads <= 1`: it has dropped its `mm`, and with
///   it `exe`, but is not `Z` yet) or is a kernel thread (`PF_KTHREAD`: never
///   has an `exe`) and the error is `ENOENT`. Any other failure of a live
///   task, `ENOENT` of an ordinary live process or a multithreaded process
///   whose leader is exiting included, stays `Unverifiable`.
///
/// Nothing here turns a failure into an `Identity`.
#[cfg(any(target_os = "linux", test))]
fn judge_exe_read(
    exe: Result<(), io::ErrorKind>,
    first: &LinuxStat,
    after: Option<&LinuxStat>,
) -> ExeVerdict {
    let Some(after) = after else {
        return ExeVerdict::NoProcess;
    };
    // The identity is built from `first` (pgid, start time) and the exe read
    // in between, so everything it takes from `first` must still hold.
    if after.start_time != first.start_time || after.pgid != first.pgid {
        return ExeVerdict::Unverifiable;
    }
    match exe {
        Ok(()) => ExeVerdict::Identity,
        Err(_) if after.is_dead() => ExeVerdict::NoProcess,
        Err(io::ErrorKind::NotFound)
            if (after.flags & PF_EXITING != 0 && after.num_threads <= 1)
                || after.flags & PF_KTHREAD != 0 =>
        {
            ExeVerdict::NoProcess
        }
        Err(_) => ExeVerdict::Unverifiable,
    }
}

#[cfg(target_os = "linux")]
fn read_linux_stat(pid: u32) -> io::Result<Option<LinuxStat>> {
    linux_stat_with(
        || match std::fs::read_to_string(format!("/proc/{pid}/stat")) {
            Ok(text) => Ok(Some(text)),
            Err(err)
                if err.kind() == io::ErrorKind::NotFound
                    || err.raw_os_error() == Some(libc::ESRCH) =>
            {
                Ok(None)
            }
            Err(err) => Err(err),
        },
    )
}

/// What identifying a process asks about it.
#[cfg(any(target_os = "linux", test))]
trait TaskView {
    /// `/proc/<pid>/stat`, or `None` if there is no process.
    fn stat(&mut self) -> io::Result<Option<LinuxStat>>;
    /// `/proc/<pid>/exe`, which is the first thread's.
    fn exe(&mut self) -> io::Result<PathBuf>;
    /// The same link of any other thread that has one.
    fn thread_exe(&mut self) -> Option<PathBuf>;
    /// Before look number `turn` after the first.
    fn pause(&mut self, turn: u32);
}

/// Process `pid`, as `/proc` shows it.
#[cfg(target_os = "linux")]
struct LinuxTask {
    pid: u32,
}

#[cfg(target_os = "linux")]
impl TaskView for LinuxTask {
    fn stat(&mut self) -> io::Result<Option<LinuxStat>> {
        read_linux_stat(self.pid)
    }

    fn exe(&mut self) -> io::Result<PathBuf> {
        std::fs::read_link(format!("/proc/{}/exe", self.pid))
    }

    fn thread_exe(&mut self) -> Option<PathBuf> {
        let leader = self.pid.to_string();
        std::fs::read_dir(format!("/proc/{}/task", self.pid))
            .ok()?
            .flatten()
            .filter(|task| task.file_name() != leader.as_str())
            .find_map(|task| std::fs::read_link(task.path().join("exe")).ok())
    }

    fn pause(&mut self, turn: u32) {
        if turn == 0 {
            std::thread::yield_now();
        } else {
            std::thread::sleep(Duration::from_millis(1));
        }
    }
}

/// What one look at a process (its stat, its `exe`, its stat again) says.
#[cfg(any(target_os = "linux", test))]
#[derive(Debug, PartialEq, Eq)]
enum ExeLook {
    /// Its stat from before the `exe` was read, and that `exe`.
    Process(LinuxStat, PathBuf),
    NoProcess,
    /// The process is there, before and after, but no thread showed an `exe`.
    NoExe {
        first: LinuxStat,
        after: LinuxStat,
    },
}

/// Looks once at process `pid`.
///
/// A first thread that is exiting, or has exited while others run, may have
/// dropped its `mm`, so its link is `ENOENT` while the process lives. Then
/// another thread's link is read, which is the same executable (threads share
/// the `mm`). They are looked for whatever the stat from before said: the first
/// of them may have started since. What one of them shows counts only if the
/// process still has several threads afterwards. If it hasn't, it may be dead,
/// and is judged by its own link.
#[cfg(any(target_os = "linux", test))]
fn look_at_exe(pid: u32, task: &mut impl TaskView) -> io::Result<ExeLook> {
    let Some(first) = task.stat()? else {
        return Ok(ExeLook::NoProcess);
    };
    if first.is_dead() {
        return Ok(ExeLook::NoProcess);
    }
    let own = task.exe();
    let from_thread = match &own {
        Err(err) if err.kind() == io::ErrorKind::NotFound => task.thread_exe(),
        _ => None,
    };
    // Stat and exe are two reads, so the pid could be reused in between.
    // Read stat again and let `judge_exe_read` compare what `first` gave.
    let after = task.stat()?;
    let exe = match from_thread {
        Some(executable) if after.is_some_and(|after| after.num_threads > 1) => Ok(executable),
        _ => own,
    };
    let verdict = judge_exe_read(
        exe.as_ref().map(|_| ()).map_err(io::Error::kind),
        &first,
        after.as_ref(),
    );
    match (verdict, exe, after) {
        (ExeVerdict::Identity, Ok(executable), _) => Ok(ExeLook::Process(first, executable)),
        (ExeVerdict::NoProcess, _, _) => Ok(ExeLook::NoProcess),
        (_, Err(err), _) if err.kind() != io::ErrorKind::NotFound => Err(err),
        (_, Err(_), Some(after)) if after.is_same_task(&first) => {
            Ok(ExeLook::NoExe { first, after })
        }
        _ => Err(io::Error::other(format!(
            "pid {pid} changed while its identity was being read"
        ))),
    }
}

/// How many more times a process that shows no `exe` is looked at: about 10 ms.
#[cfg(any(target_os = "linux", test))]
const EXE_LOOKS: u32 = 10;

/// Looks again at the process that was `first` and showed no `exe`: the thread
/// that was asked may have ended just then, after starting another.
///
/// Only an `exe` of that same process is an answer. If it ends or changes
/// meanwhile, or still shows none, that is an error, as it was after one look;
/// the caller's next look will say what is there.
#[cfg(any(target_os = "linux", test))]
fn look_again_for_exe(
    pid: u32,
    first: &LinuxStat,
    task: &mut impl TaskView,
) -> io::Result<PathBuf> {
    for turn in 0..EXE_LOOKS {
        task.pause(turn);
        match look_at_exe(pid, task)? {
            ExeLook::Process(now, executable) if now.is_same_task(first) => return Ok(executable),
            ExeLook::NoExe { first: now, .. } if now.is_same_task(first) => {}
            _ => break,
        }
    }
    Err(exe_unknown(pid))
}

/// Not `ENOENT`, which would read as if there were no process.
#[cfg(any(target_os = "linux", test))]
fn exe_unknown(pid: u32) -> io::Error {
    io::Error::new(
        io::ErrorKind::WouldBlock,
        format!("the executable of pid {pid} can't be read now; try again"),
    )
}

/// The leader can drop its mm while other threads keep running. Even a
/// zombie leader with threads left only gives us reason to wait.
#[cfg(any(target_os = "linux", test))]
fn can_wait_for_spawned_exit(
    pid: u32,
    error: io::ErrorKind,
    first: &LinuxStat,
    after: &LinuxStat,
) -> bool {
    error == io::ErrorKind::NotFound
        && first.pgid == pid
        && after.pgid == first.pgid
        && after.start_time == first.start_time
        && after.flags & PF_EXITING != 0
        && after.num_threads > 1
}

/// Check ownership *after* reading the final timings. `peek_exit` also
/// reports ECHILD as an exit, but without a status. That cannot prove we
/// still hold the unreaped child whose pid pinned these reads.
#[cfg(any(target_os = "linux", test))]
fn spawned_exit_confirmed(
    first: &LinuxStat,
    timings: (u32, u64),
    exit: Option<LeaderExit>,
) -> bool {
    timings == (first.pgid, first.start_time)
        && exit.is_some_and(|status| status.exit_code.is_some() || status.signal.is_some())
}

#[cfg(target_os = "linux")]
fn platform_identify(pid: u32, _raw_pid: i32) -> io::Result<Option<ProcessIdentity>> {
    linux_identify(pid, None)
}

/// Only `identify_spawned` can supply a fallback executable for a child
/// we just started and have not reaped.
#[cfg(target_os = "linux")]
fn linux_identify(pid: u32, spawned_exe: Option<&Path>) -> io::Result<Option<ProcessIdentity>> {
    let identity = |stat: LinuxStat, executable| ProcessIdentity {
        pid,
        pgid: stat.pgid,
        start_time: stat.start_time,
        executable,
    };
    let mut task = LinuxTask { pid };
    let (first, after) = match look_at_exe(pid, &mut task)? {
        ExeLook::Process(stat, executable) => return Ok(Some(identity(stat, executable))),
        ExeLook::NoProcess => return Ok(None),
        ExeLook::NoExe { first, after } => (first, after),
    };
    // Linux delays reporting the leader's exit to waitid until all its threads
    // are gone. Keep the wait short on the caller's thread. A child that hasn't
    // exited by then lives, without its first thread.
    if let Some(expected) = spawned_exe
        && can_wait_for_spawned_exit(pid, io::ErrorKind::NotFound, &first, &after)
        && wait_until_exited_no_reap_sync(pid, Duration::from_millis(50))?
    {
        let timings = platform_zombie_timings(parse_raw_pid(pid)?)?;
        if !spawned_exit_confirmed(&first, timings, peek_exit(pid)?) {
            return Err(exe_unknown(pid));
        }
        return Ok(Some(identity(first, expected.to_path_buf())));
    }
    let executable = look_again_for_exe(pid, &first, &mut task)?;
    Ok(Some(identity(first, executable)))
}

/// Looks for living members of group `pgid`. The unreaped leader pins the group
/// id, so it can't be another group's. Whatever can't be read is doubt, not an
/// error: the caller's deadline settles it. So is a look that was stopped.
#[cfg(target_os = "linux")]
fn platform_look_at_group(pgid: u32, stop: &LookStop) -> io::Result<GroupLook> {
    Ok(linux_look_at_group(pgid, stop).unwrap_or(GroupLook::Alive))
}

#[cfg(target_os = "linux")]
fn linux_look_at_group(pgid: u32, stop: &LookStop) -> io::Result<GroupLook> {
    stop.check()?;
    let mountinfo = std::fs::read("/proc/self/mountinfo")?;
    stop.check()?;
    if hides_processes(&mountinfo) || !proc_shows_our_pids(&std::fs::read("/proc/self/status")?) {
        return Ok(GroupLook::Alive);
    }
    stop.check()?;
    let Some(last_pid) = last_pid_source(Path::new(NS_LAST_PID).exists(), &mountinfo) else {
        return Ok(GroupLook::Alive);
    };
    stop.check()?;
    // `look_for_living` compares pids, which wrap around at `pid_max`.
    let pid_max: u64 = std::fs::read_to_string("/proc/sys/kernel/pid_max")?
        .trim()
        .parse()
        .map_err(io::Error::other)?;
    stop.check()?;
    let before = linux_processes_started()?;
    let look = look_for_living(&mut LinuxGroup { pgid, last_pid }, stop)?;
    stop.check()?;
    let started = linux_processes_started()?.wrapping_sub(before);
    if look == GroupLook::Dead && started >= pid_max / 2 {
        return Ok(GroupLook::Unsure);
    }
    Ok(look)
}

/// What [`look_for_living`] asks about a process group.
#[cfg(target_os = "linux")]
trait GroupView {
    /// The last pid the kernel gave out, to a process or a thread.
    fn last_pid(&mut self) -> io::Result<u32>;
    /// Whether any process listed now is, or could be, a living member. An
    /// error if it is stopped before it has looked at all of them.
    fn any_living(&mut self, stop: &LookStop) -> io::Result<bool>;
    /// Whether `pid` is now, or could be, a living member. An error if it is
    /// stopped before it finishes checking.
    fn is_living(&mut self, pid: u32, stop: &LookStop) -> io::Result<bool>;
}

/// How many times [`look_for_living`] follows up on new pids.
#[cfg(target_os = "linux")]
const FOLLOW_UPS: usize = 1000;

/// Looking isn't atomic: a member can fork and exit before it is looked at, and
/// its child can be missed too. So after two scans this follows the pids given
/// out meanwhile, in rising order, until a pass over them ends and no new one
/// was given out.
///
/// That is proof, because of a rule that holds after the scans and after each
/// pass: a member with a pid up to `done` that is still alive has been seen.
/// Say it hasn't, and take the oldest such member `A`. It was looked at before
/// it was visible, so its parent `B`, also a member, was alive and visible then,
/// inside `fork` since before `A` got its pid:
/// - **`A` is from a pass.** If `B` is from the same pass, it was looked at just
///   before `A`, when `A` already had its pid, so it was seen. If `B` is older,
///   the rule holds for it: it was seen.
/// - **`A` had its pid before the scans.** It wasn't visible when the second
///   began, so `B` was alive for the whole first scan. `B` was seen there, or
///   wasn't visible yet when it began, and then `B`'s parent was seen.
///
/// At the end no pid is above `done`, so nobody is alive.
///
/// A process allowed to choose its own pid (`CAP_CHECKPOINT_RESTORE`) is outside
/// this.
///
/// Where processes keep starting this can take long, so `stop` is asked before
/// each process of a scan or a pass. Then it ends with an error.
#[cfg(target_os = "linux")]
fn look_for_living(group: &mut impl GroupView, stop: &LookStop) -> io::Result<GroupLook> {
    stop.check()?;
    let mut done = group.last_pid()?;
    if group.any_living(stop)? || group.any_living(stop)? {
        return Ok(GroupLook::Alive);
    }
    for _ in 0..FOLLOW_UPS {
        stop.check()?;
        let last = group.last_pid()?;
        if last == done {
            stop.check()?;
            return Ok(GroupLook::Dead);
        }
        if last < done {
            // The pids wrapped around.
            return Ok(GroupLook::Unsure);
        }
        for pid in done + 1..=last {
            stop.check()?;
            if group.is_living(pid, stop)? {
                return Ok(GroupLook::Alive);
            }
        }
        done = last;
    }
    Ok(GroupLook::Unsure)
}

/// Process group `pgid`, as `/proc` shows it.
#[cfg(target_os = "linux")]
struct LinuxGroup {
    pgid: u32,
    last_pid: LastPid,
}

/// Where the last pid the kernel gave out is read.
#[cfg(target_os = "linux")]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LastPid {
    /// [`NS_LAST_PID`].
    Namespace,
    /// The last field of `/proc/loadavg`.
    Loadavg,
}

/// The last pid of the reader's own pid namespace. Only a kernel built with
/// `CONFIG_CHECKPOINT_RESTORE` has it.
#[cfg(target_os = "linux")]
const NS_LAST_PID: &str = "/proc/sys/kernel/ns_last_pid";

/// Containers may mount a file over `/proc/loadavg` (lxcfs does) with the pids
/// of another namespace, or made-up ones: then it is no source.
#[cfg(target_os = "linux")]
fn last_pid_source(has_ns_last_pid: bool, mountinfo: &[u8]) -> Option<LastPid> {
    if has_ns_last_pid {
        return Some(LastPid::Namespace);
    }
    let covered = String::from_utf8_lossy(mountinfo)
        .lines()
        .any(|line| line.split(' ').nth(4) == Some("/proc/loadavg"));
    (!covered).then_some(LastPid::Loadavg)
}

#[cfg(target_os = "linux")]
impl GroupView for LinuxGroup {
    fn last_pid(&mut self) -> io::Result<u32> {
        let (path, field) = match self.last_pid {
            LastPid::Namespace => (NS_LAST_PID, 0),
            LastPid::Loadavg => ("/proc/loadavg", 4),
        };
        let text = std::fs::read_to_string(path)?;
        text.split_whitespace()
            .nth(field)
            .and_then(|last| last.parse().ok())
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, format!("malformed {path}")))
    }

    fn any_living(&mut self, stop: &LookStop) -> io::Result<bool> {
        stop.check()?;
        for entry in std::fs::read_dir("/proc")? {
            stop.check()?;
            let name = entry?.file_name();
            if let Some(pid) = name.to_str().and_then(|n| n.parse().ok())
                && self.is_living(pid, stop)?
            {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// While a thread other than the first calls `exec`, its process can seem
    /// to be gone. The process has one thread after that, so it can't happen
    /// again before a new thread gets a pid: gone twice, with no new pid, is
    /// gone.
    fn is_living(&mut self, pid: u32, stop: &LookStop) -> io::Result<bool> {
        for _ in 0..8 {
            stop.check()?;
            let last = self.last_pid()?;
            for _ in 0..2 {
                stop.check()?;
                match std::fs::read(format!("/proc/{pid}/stat")) {
                    Ok(stat) => return may_be_living_member(&stat, self.pgid),
                    Err(err)
                        if err.kind() == io::ErrorKind::NotFound
                            || err.raw_os_error() == Some(libc::ESRCH) => {}
                    Err(err) => return Err(err),
                }
            }
            stop.check()?;
            if self.last_pid()? == last {
                return Ok(false);
            }
        }
        Ok(true)
    }
}

/// Whether `/proc` numbers processes as this process's own pid namespace does,
/// given `/proc/self/status`: then `NSpid` has one number.
#[cfg(target_os = "linux")]
fn proc_shows_our_pids(status: &[u8]) -> bool {
    String::from_utf8_lossy(status)
        .lines()
        .find_map(|line| line.strip_prefix("NSpid:"))
        .is_some_and(|pids| pids.split_whitespace().count() == 1)
}

/// Whether `/proc` is mounted with `hidepid`, given `/proc/self/mountinfo`: then
/// other users' processes (a `sudo` in the group) and ones that can't be dumped
/// may be missing from it. The kernel shows the option only when it is on.
#[cfg(target_os = "linux")]
fn hides_processes(mountinfo: &[u8]) -> bool {
    String::from_utf8_lossy(mountinfo).lines().any(|line| {
        let Some((mount, filesystem)) = line.split_once(" - ") else {
            return false;
        };
        mount.split(' ').nth(4) == Some("/proc")
            && filesystem
                .split([' ', ','])
                .any(|option| option.starts_with("hidepid="))
    })
}

/// Whether a `/proc/<pid>/stat`, of any process on the machine, is or could be
/// that of a living member of group `pgid`. Its name can be any bytes.
///
/// State `X` and group -1 are doubt: the kernel is letting go of the task that
/// was read. That is a process being reaped, or one alive in which another
/// thread has just called `exec` and taken over the pid.
#[cfg(target_os = "linux")]
fn may_be_living_member(stat: &[u8], pgid: u32) -> io::Result<bool> {
    let bad = || io::Error::new(io::ErrorKind::InvalidData, "malformed /proc/pid/stat");
    let name_end = stat.iter().rposition(|&b| b == b')').ok_or_else(bad)?;
    let rest = std::str::from_utf8(&stat[name_end + 1..]).map_err(|_| bad())?;
    let fields: Vec<&str> = rest.split_whitespace().collect();
    // Fields 3, 5 and 20.
    let (Some(&state), Some(group), Some(threads)) =
        (fields.first(), fields.get(2), fields.get(17))
    else {
        return Err(bad());
    };
    match group.parse::<i64>().map_err(|_| bad())? {
        -1 => return Ok(true),
        group if group != i64::from(pgid) => return Ok(false),
        _ => {}
    }
    // A zombie's other threads may still run.
    let threads: u64 = threads.parse().map_err(|_| bad())?;
    Ok(state != "Z" || threads > 1)
}

/// Processes and threads started since boot (`processes` in `/proc/stat`).
#[cfg(target_os = "linux")]
fn linux_processes_started() -> io::Result<u64> {
    std::fs::read_to_string("/proc/stat")?
        .lines()
        .find_map(|line| line.strip_prefix("processes ")?.trim().parse().ok())
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "no `processes` in /proc/stat"))
}

#[cfg(target_os = "linux")]
fn platform_zombie_timings(raw_pid: i32) -> io::Result<(u32, u64)> {
    let pid = u32::try_from(raw_pid)
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "negative pid"))?;
    let stat = read_linux_stat(pid)?
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "spawned child vanished"))?;
    Ok((stat.pgid, stat.start_time))
}

// ---------------------------------------------------------------------------
// M2 stage 1 (contract `m2-stage1.md` §3.5, S13). Declarations are the
// contract's; bodies (and private fields) are M2S1-04's.
// ---------------------------------------------------------------------------

/// How long a terminal's session may take to empty after `SIGKILL`: the same
/// as a process group.
pub(crate) const SESSION_DRAIN_TIMEOUT: Duration = GROUP_DRAIN_TIMEOUT;

/// For [`crate::pty`]: the identity of a shell this process has just spawned
/// and not reaped.
pub(crate) fn identify_shell(
    pid: u32,
    program: &std::path::Path,
    cwd: &std::path::Path,
    path_env: Option<&std::ffi::OsStr>,
) -> io::Result<ProcessIdentity> {
    // The terminal's environment is built from nothing.
    let path = path_env.map_or(ChildPath::Unset, |path| ChildPath::Set(path.to_owned()));
    identify_spawned(pid, program, Some(cwd), &path)
}

/// For [`crate::pty`]: how the shell, an unreaped child of this process,
/// exited, or `None` while it runs. Doesn't reap it. The default value if
/// something else did.
#[cfg(target_os = "macos")]
pub(crate) fn shell_exit(pid: u32) -> io::Result<Option<LeaderExit>> {
    peek_exit(pid)
}

/// For [`crate::pty`]: whether a pid means the same process in `/proc` (mounted
/// at `proc`) as in this process's system calls.
#[cfg(target_os = "linux")]
pub(crate) fn proc_has_our_pids(proc: &Path) -> io::Result<bool> {
    Ok(proc_shows_our_pids(&std::fs::read(
        proc.join("self/status"),
    )?))
}

/// For [`crate::pty`]: the start time of a running process, as in
/// [`ProcessIdentity`]. `None` if it has exited.
#[cfg(target_os = "macos")]
pub(crate) fn macos_start_time(raw_pid: i32) -> io::Result<Option<u64>> {
    Ok(proc_bsd_info(raw_pid)?
        .filter(|info| info.pbi_status != MACOS_SZOMB)
        .map(|info| bsd_start_time(&info)))
}

/// For [`crate::pty`]: whether the process is there but can't begin to start
/// another any more: a zombie, or one that is being torn down.
#[cfg(target_os = "macos")]
pub(crate) fn macos_is_past_exit(raw_pid: i32) -> io::Result<bool> {
    /// `PROC_FLAG_INEXIT` (`sys/proc_info.h`), which libc doesn't define.
    const PROC_FLAG_INEXIT: u32 = 4;
    // The short form also answers about other users' processes, and a
    // non-zero argument makes it look among zombies. `proc_bsd_info` does
    // neither.
    const INCLUDE_ZOMBIES: u64 = 1;
    let size = std::mem::size_of::<libc::proc_bsdshortinfo>();
    // SAFETY: `proc_bsdshortinfo` holds only integers and an array of them,
    // so zero is a valid value, and `proc_pidinfo` writes at most `size`
    // bytes to it.
    let (written, info) = unsafe {
        let mut info: libc::proc_bsdshortinfo = std::mem::zeroed();
        let written = libc::proc_pidinfo(
            raw_pid,
            libc::PROC_PIDT_SHORTBSDINFO,
            INCLUDE_ZOMBIES,
            (&raw mut info).cast::<libc::c_void>(),
            size as libc::c_int,
        );
        (written, info)
    };
    if written <= 0 {
        let err = io::Error::last_os_error();
        return if err.raw_os_error() == Some(libc::ESRCH) {
            Ok(false)
        } else {
            Err(err)
        };
    }
    if (written as usize) < size {
        return Err(io::Error::other("short proc_bsdshortinfo response"));
    }
    Ok(info.pbsi_status == MACOS_SZOMB || info.pbsi_flags & PROC_FLAG_INEXIT != 0)
}

/// A `processes` row (S13). Persisted.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct ProcessId(pub i64);

/// Cancellation shared by a git operation or a check run and the process
/// running it. Cloning shares the token.
#[derive(Debug, Clone)]
pub struct CancelToken(std::sync::Arc<tokio::sync::watch::Sender<bool>>);

impl Default for CancelToken {
    fn default() -> Self {
        Self(std::sync::Arc::new(tokio::sync::watch::channel(false).0))
    }
}

impl CancelToken {
    pub fn cancel(&self) {
        // Not `send`, which changes nothing while nobody waits.
        self.0.send_replace(true);
    }

    pub fn is_cancelled(&self) -> bool {
        *self.0.borrow()
    }

    /// Completes once `cancel` was called (at once if it already was).
    pub async fn cancelled(&self) {
        // Can't fail: `self` keeps the sender alive.
        let _ = self.0.subscribe().wait_for(|cancelled| *cancelled).await;
    }
}

#[cfg(test)]
mod cancel_token_tests {
    use std::time::Duration;

    use super::CancelToken;

    #[tokio::test]
    async fn a_cancel_nobody_waited_for_is_kept_and_shared_with_clones() {
        let token = CancelToken::default();
        let clone = token.clone();
        assert!(!clone.is_cancelled());
        token.cancel();
        token.cancel();
        assert!(clone.is_cancelled());
        tokio::time::timeout(Duration::from_secs(5), clone.cancelled())
            .await
            .expect("already cancelled");
    }

    #[tokio::test]
    async fn every_waiter_wakes_and_none_before_the_cancel() {
        let token = CancelToken::default();
        let waiters: Vec<_> = (0..3)
            .map(|_| {
                let token = token.clone();
                tokio::spawn(async move { token.cancelled().await })
            })
            .collect();
        assert!(
            tokio::time::timeout(Duration::from_millis(50), token.cancelled())
                .await
                .is_err()
        );
        token.cancel();
        for waiter in waiters {
            tokio::time::timeout(Duration::from_secs(5), waiter)
                .await
                .expect("woken")
                .unwrap();
        }
    }
}

/// What a recorded process belongs to, so an unverified cleanup blocks
/// exactly what it could touch (S13). Persisted.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ProcessOwner {
    Git {
        op: Option<atrium_protocol::git::GitOpId>,
        /// `None`: a probe of `path` before the root was registered.
        root: Option<atrium_protocol::workspace::RootId>,
        worktree: Option<atrium_protocol::workspace::WorktreeId>,
        path: PathBuf,
    },
    CheckRun {
        run: atrium_protocol::checks::CheckRunId,
        worktree: atrium_protocol::workspace::WorktreeId,
        slot: u32,
    },
    Terminal {
        terminal: atrium_protocol::terminal::TerminalId,
        worktree: atrium_protocol::workspace::WorktreeId,
    },
}

/// Records every git, check and terminal process (S13): `intent` → `start`,
/// with [`spawn_recorded`] (or `Pty::spawn`) inside it → `confirm` →
/// completion only through [`terminate`] (or `Pty::close`) → `clear`.
/// Implemented by the daemon over the store.
pub trait ProcessRecorder: Send + Sync {
    /// Durable before return. Called BEFORE spawn: a crash after it and
    /// before `confirm` leaves a row with no identity (S13).
    fn intent(&self, owner: &ProcessOwner) -> crate::BoxFuture<'_, Result<ProcessId, String>>;
    /// The last decision, right before the process starts (#68). `cleanup` is
    /// true only for a process that undoes or verifies a write which this call
    /// has already begun; everything else passes false. Either runs `spawn`
    /// exactly once, on this thread, and answers true, or never runs it and
    /// answers false: then nothing was started, and the caller clears the row.
    /// What the implementation closes is closed for good when its closing
    /// returns: no `spawn` is running then, and none runs later.
    ///
    /// Synchronous and short: it looks at no disk, and its own lock is a leaf,
    /// never held while calling into a runner. Several may run at once, and
    /// one waits only for a closing. `spawn` only starts the process.
    fn start(&self, id: ProcessId, cleanup: bool, spawn: &mut dyn FnMut()) -> bool;
    fn confirm(
        &self,
        id: ProcessId,
        identity: &ProcessIdentity,
    ) -> crate::BoxFuture<'_, Result<(), String>>;
    /// Only after `terminate` returned a verified-empty group (or session), or a
    /// failed `spawn_recorded` said `Verified`.
    fn clear(&self, id: ProcessId) -> crate::BoxFuture<'_, ()>;
    /// Cleanup couldn't be verified. One store transaction adds the S13
    /// blocks and retires the row (`process_retire_unverified`): the blocks
    /// now carry the uncertainty, and nothing recreates it on restart.
    fn unverified(&self, id: ProcessId, message: &str) -> crate::BoxFuture<'_, ()>;
}

#[cfg(test)]
mod unit_tests {
    use super::*;

    /// A kernel in which a group is one lineage without end: its member gets a
    /// pid for a child, the child becomes visible, the member exits, and so on.
    /// `schedule` says how many of these events happen before each step of the
    /// look.
    #[cfg(target_os = "linux")]
    struct Lineage<'a> {
        member: u32,
        unborn: Option<u32>,
        newborn: Option<u32>,
        last_pid: u32,
        schedule: &'a mut Vec<u8>,
        step: usize,
    }

    #[cfg(target_os = "linux")]
    impl Lineage<'_> {
        fn run(&mut self) {
            if self.step == self.schedule.len() {
                self.schedule.push(0);
            }
            for _ in 0..self.schedule[self.step] {
                if let Some(child) = self.newborn.take() {
                    self.member = child;
                } else if let Some(child) = self.unborn.take() {
                    self.newborn = Some(child);
                } else {
                    self.last_pid += 1;
                    self.unborn = Some(self.last_pid);
                }
            }
            self.step += 1;
        }
    }

    #[cfg(target_os = "linux")]
    impl GroupView for Lineage<'_> {
        fn last_pid(&mut self) -> io::Result<u32> {
            self.run();
            Ok(self.last_pid)
        }

        /// The entries are read in one batch and looked at one by one after it.
        fn any_living(&mut self, stop: &LookStop) -> io::Result<bool> {
            self.run();
            for pid in [Some(self.member), self.newborn].into_iter().flatten() {
                if self.is_living(pid, stop)? {
                    return Ok(true);
                }
            }
            Ok(false)
        }

        fn is_living(&mut self, pid: u32, _: &LookStop) -> io::Result<bool> {
            self.run();
            Ok(self.member == pid || self.newborn == Some(pid))
        }
    }

    /// CR-29: a living group is never taken for a dead one. This tries every
    /// way to place up to `EVENTS` forks, births and exits between the steps of
    /// a look, from every stage of a fork, also when a child's pid is lower than
    /// its parent's (pids wrap around).
    #[cfg(target_os = "linux")]
    #[test]
    fn a_lineage_that_hides_is_never_taken_for_dead() {
        const EVENTS: u32 = 15;
        const EVENTS_PER_STEP: u8 = 4;
        let starts = [
            (None, None),
            (Some(9), None),
            (Some(23), None),
            (None, Some(9)),
            (None, Some(23)),
        ];
        let mut looks = 0_u64;
        for (unborn, newborn) in starts {
            let mut schedule = Vec::new();
            loop {
                let mut lineage = Lineage {
                    member: 17,
                    unborn,
                    newborn,
                    last_pid: 23,
                    schedule: &mut schedule,
                    step: 0,
                };
                let look = look_for_living(&mut lineage, &LookStop::default()).unwrap();
                looks += 1;
                assert_ne!(look, GroupLook::Dead, "{unborn:?} {newborn:?} {schedule:?}");
                // The next schedule, as an odometer whose last wheel is the last
                // step the look took.
                while let Some(last) = schedule.last_mut() {
                    *last += 1;
                    let in_bounds = *last <= EVENTS_PER_STEP;
                    if in_bounds && schedule.iter().map(|&n| u32::from(n)).sum::<u32>() <= EVENTS {
                        break;
                    }
                    schedule.pop();
                }
                if schedule.is_empty() {
                    break;
                }
            }
        }
        assert!(looks > 10_000, "{looks}");
    }

    /// CR-29: once a group is dead, a look says so, also when other processes
    /// started meanwhile.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_dead_group_is_taken_for_dead() {
        struct Dead {
            last_pid: u32,
            others: u32,
        }
        impl GroupView for Dead {
            fn last_pid(&mut self) -> io::Result<u32> {
                if self.others > 0 {
                    self.others -= 1;
                    self.last_pid += 3;
                }
                Ok(self.last_pid)
            }
            fn any_living(&mut self, _: &LookStop) -> io::Result<bool> {
                Ok(false)
            }
            fn is_living(&mut self, _: u32, _: &LookStop) -> io::Result<bool> {
                Ok(false)
            }
        }
        for (others, look) in [
            (0, GroupLook::Dead),
            (20, GroupLook::Dead),
            (u32::MAX, GroupLook::Unsure),
        ] {
            let mut group = Dead {
                last_pid: 50,
                others,
            };
            let seen = look_for_living(&mut group, &LookStop::default()).unwrap();
            assert_eq!(seen, look, "{others}");
        }
    }

    /// A look that would go on for ever ends soon after nobody waits for it any
    /// more: after a drop, a timeout, and with its runtime. Whatever it was
    /// doing, it doesn't say that the group is dead.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_look_ends_when_nobody_waits_for_it_any_more() {
        #[derive(Debug, Clone, Copy)]
        enum Stage {
            Scan,
            FollowUp,
            IsLiving,
        }
        /// Nobody is alive, and there is always one more process to look at: in
        /// a scan, among the new pids of one pass, or inside `is_living`'s
        /// retry loop.
        struct Endless {
            stage: Stage,
            last_pid: u32,
            begun: CancelToken,
        }
        impl GroupView for Endless {
            fn last_pid(&mut self) -> io::Result<u32> {
                Ok(std::mem::replace(&mut self.last_pid, u32::MAX))
            }
            fn any_living(&mut self, stop: &LookStop) -> io::Result<bool> {
                if !matches!(self.stage, Stage::Scan) {
                    return Ok(false);
                }
                self.begun.cancel();
                loop {
                    stop.check()?;
                    std::thread::sleep(Duration::from_micros(10));
                }
            }
            fn is_living(&mut self, _: u32, stop: &LookStop) -> io::Result<bool> {
                self.begun.cancel();
                if matches!(self.stage, Stage::IsLiving) {
                    loop {
                        stop.check()?;
                        std::thread::sleep(Duration::from_micros(10));
                    }
                }
                // So that even 2^32 pids take for ever.
                std::thread::sleep(Duration::from_micros(10));
                Ok(false)
            }
        }
        #[derive(Debug, Clone, Copy)]
        enum End {
            Drop,
            Timeout,
            Runtime,
        }

        for stage in [Stage::Scan, Stage::FollowUp, Stage::IsLiving] {
            for end in [End::Drop, End::Timeout, End::Runtime] {
                let case = format!("{stage:?}, {end:?}");
                let begun = CancelToken::default();
                let (sender, looks) = std::sync::mpsc::channel();
                let begin = begun.clone();
                let mut wait = Box::pin(wait_until_dead(move |stop| {
                    let mut group = Endless {
                        stage,
                        last_pid: 1,
                        begun: begin.clone(),
                    };
                    let look = look_for_living(&mut group, stop);
                    let _ = sender.send(look.as_ref().ok().copied());
                    look
                }));
                let runtime = tokio::runtime::Builder::new_multi_thread()
                    .worker_threads(1)
                    .enable_time()
                    .build()
                    .expect("runtime");
                runtime.block_on(async {
                    tokio::select! {
                        _ = &mut wait => panic!("{case}: the look ended by itself"),
                        () = begun.cancelled() => {}
                    }
                    match end {
                        End::Drop => drop(wait),
                        End::Timeout => {
                            let wait = tokio::time::timeout(Duration::from_millis(1), wait);
                            assert!(wait.await.is_err(), "{case}");
                        }
                        End::Runtime => drop(tokio::spawn(wait)),
                    }
                });
                // Bounded shutdown: must not stall waiting on the cancelled look.
                runtime.shutdown_timeout(Duration::from_secs(5));
                let look = looks.recv_timeout(Duration::from_secs(5));
                assert_eq!(look, Ok(None), "{case}");
            }
        }
    }

    /// The same for a look at the real `/proc`: what was stopped is doubt.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_stopped_look_at_proc_is_doubt() {
        let pgid = 1 << 30;
        let waiting = StopOnDrop::default();
        let stop = waiting.0.clone();
        let mut group = LinuxGroup {
            pgid,
            last_pid: LastPid::Loadavg,
        };
        assert!(stop.check().is_ok());
        drop(waiting);
        assert!(group.any_living(&stop).is_err());
        assert!(group.is_living(1, &stop).is_err());
        let look = platform_look_at_group(pgid, &stop).expect("look");
        assert_eq!(look, GroupLook::Alive);
    }

    /// Stopping at any stage of `look_for_living` returns an error rather than
    /// `Dead`, and I/O errors from the view propagate rather than saying `Dead`.
    #[cfg(target_os = "linux")]
    #[test]
    fn look_for_living_stops_at_every_stage_and_propagates_errors() {
        #[derive(Debug, Clone, Copy)]
        enum Fault {
            AlreadyStopped,
            StopInFirstScan,
            StopInSecondScan,
            StopInFollowUpLastPid,
            ErrorInLastPid,
            ErrorInScan,
            ErrorInIsLiving,
        }
        struct Scripted {
            fault: Fault,
            stop_flag: Arc<AtomicBool>,
            last_pid_calls: u32,
            scan_calls: u32,
            is_living_calls: u32,
        }
        impl GroupView for Scripted {
            fn last_pid(&mut self) -> io::Result<u32> {
                self.last_pid_calls += 1;
                match self.fault {
                    Fault::ErrorInLastPid => {
                        Err(io::Error::new(io::ErrorKind::PermissionDenied, "last_pid"))
                    }
                    Fault::StopInFollowUpLastPid if self.last_pid_calls == 2 => {
                        self.stop_flag.store(true, Ordering::Release);
                        Ok(10)
                    }
                    Fault::ErrorInIsLiving => Ok(if self.last_pid_calls == 1 { 10 } else { 11 }),
                    _ => Ok(10),
                }
            }
            fn any_living(&mut self, stop: &LookStop) -> io::Result<bool> {
                stop.check()?;
                self.scan_calls += 1;
                match self.fault {
                    Fault::ErrorInScan => {
                        Err(io::Error::new(io::ErrorKind::PermissionDenied, "scan"))
                    }
                    Fault::StopInFirstScan if self.scan_calls == 1 => {
                        self.stop_flag.store(true, Ordering::Release);
                        Ok(false)
                    }
                    Fault::StopInSecondScan if self.scan_calls == 2 => {
                        self.stop_flag.store(true, Ordering::Release);
                        Ok(false)
                    }
                    _ => Ok(false),
                }
            }
            fn is_living(&mut self, _: u32, stop: &LookStop) -> io::Result<bool> {
                stop.check()?;
                self.is_living_calls += 1;
                if matches!(self.fault, Fault::ErrorInIsLiving) {
                    return Err(io::Error::new(io::ErrorKind::PermissionDenied, "is_living"));
                }
                Ok(false)
            }
        }

        for fault in [
            Fault::AlreadyStopped,
            Fault::StopInFirstScan,
            Fault::StopInSecondScan,
            Fault::StopInFollowUpLastPid,
            Fault::ErrorInLastPid,
            Fault::ErrorInScan,
            Fault::ErrorInIsLiving,
        ] {
            let stop = LookStop::default();
            if matches!(fault, Fault::AlreadyStopped) {
                stop.0.store(true, Ordering::Release);
            }
            let mut group = Scripted {
                fault,
                stop_flag: Arc::clone(&stop.0),
                last_pid_calls: 0,
                scan_calls: 0,
                is_living_calls: 0,
            };
            let err = look_for_living(&mut group, &stop)
                .expect_err(&format!("{fault:?}: must not succeed"));
            match fault {
                Fault::AlreadyStopped => {
                    assert_eq!(
                        (
                            group.last_pid_calls,
                            group.scan_calls,
                            group.is_living_calls
                        ),
                        (0, 0, 0)
                    );
                }
                Fault::ErrorInLastPid | Fault::ErrorInScan | Fault::ErrorInIsLiving => {
                    assert_eq!(err.kind(), io::ErrorKind::PermissionDenied, "{fault:?}");
                }
                _ => {}
            }
        }
    }

    /// Cross-platform: `wait_until_dead` retries `Alive`, succeeds on `Dead`,
    /// propagates errors and blocking panics, and a stopped platform look is
    /// always doubt (`Alive`).
    #[tokio::test]
    async fn wait_until_dead_propagates_errors_and_retries_until_dead() {
        let calls = Arc::new(std::sync::atomic::AtomicU32::new(0));
        let calls_clone = Arc::clone(&calls);
        wait_until_dead(move |stop| {
            stop.check()?;
            let n = calls_clone.fetch_add(1, Ordering::Relaxed);
            Ok(if n < 2 {
                GroupLook::Alive
            } else {
                GroupLook::Dead
            })
        })
        .await
        .expect("eventually dead");
        assert_eq!(calls.load(Ordering::Relaxed), 3);

        let err = wait_until_dead(|_| Err(io::Error::new(io::ErrorKind::PermissionDenied, "boom")))
            .await
            .expect_err("error propagates");
        assert_eq!(err.kind(), io::ErrorKind::PermissionDenied);

        let err = wait_until_dead(|_| -> io::Result<GroupLook> { panic!("simulated look panic") })
            .await
            .expect_err("panic becomes io::Error");
        assert_eq!(err.kind(), io::ErrorKind::Other);

        let waiting = StopOnDrop::default();
        let stop = waiting.0.clone();
        drop(waiting);
        assert!(stop.check().is_err());
        assert_eq!(
            platform_look_at_group(1 << 30, &stop).expect("stopped look"),
            GroupLook::Alive
        );
    }

    /// Cross-platform: dropping, timing out, or shutting down the runtime stops
    /// an in-flight blocking look in `wait_until_dead` promptly.
    #[test]
    fn wait_until_dead_stops_look_on_drop_timeout_and_runtime_shutdown() {
        #[derive(Debug, Clone, Copy)]
        enum End {
            Drop,
            Timeout,
            Runtime,
        }
        for end in [End::Drop, End::Timeout, End::Runtime] {
            let begun = CancelToken::default();
            let (sender, done) = std::sync::mpsc::channel();
            let begin = begun.clone();
            let mut wait = Box::pin(wait_until_dead(move |stop| {
                begin.cancel();
                let res = loop {
                    if let Err(err) = stop.check() {
                        break Err(err);
                    }
                    std::thread::sleep(Duration::from_micros(50));
                };
                let _ = sender.send(res.is_err());
                res
            }));
            let runtime = tokio::runtime::Builder::new_multi_thread()
                .worker_threads(1)
                .enable_time()
                .build()
                .expect("runtime");
            runtime.block_on(async {
                tokio::select! {
                    _ = &mut wait => panic!("{end:?}: ended by itself"),
                    () = begun.cancelled() => {}
                }
                match end {
                    End::Drop => drop(wait),
                    End::Timeout => {
                        let res = tokio::time::timeout(Duration::from_millis(1), wait).await;
                        assert!(res.is_err(), "{end:?}");
                    }
                    End::Runtime => drop(tokio::spawn(wait)),
                }
            });
            runtime.shutdown_timeout(Duration::from_secs(5));
            assert_eq!(
                done.recv_timeout(Duration::from_secs(5)),
                Ok(true),
                "{end:?}"
            );
        }
    }

    /// CR-29: pids wrap around at `pid_max`; then they can't be followed.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_look_across_a_pid_wrap_proves_nothing() {
        struct Wraps(u32);
        impl GroupView for Wraps {
            fn last_pid(&mut self) -> io::Result<u32> {
                self.0 -= 1;
                Ok(self.0)
            }
            fn any_living(&mut self, _: &LookStop) -> io::Result<bool> {
                Ok(false)
            }
            fn is_living(&mut self, _: u32, _: &LookStop) -> io::Result<bool> {
                Ok(false)
            }
        }
        let look = look_for_living(&mut Wraps(500), &LookStop::default()).unwrap();
        assert_eq!(look, GroupLook::Unsure);
    }

    /// CR-29: pids of another namespace can't be compared with the last one.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_proc_of_another_pid_namespace_is_recognised() {
        assert!(proc_shows_our_pids(b"Name:\t\xff\nPid:\t7\nNSpid:\t7\n"));
        assert!(!proc_shows_our_pids(b"Pid:\t7\nNSpid:\t7\t2\n"));
        assert!(!proc_shows_our_pids(b"Pid:\t7\n"));
    }

    /// CR-29: a file mounted over `/proc/loadavg` is never asked for pids.
    #[cfg(target_os = "linux")]
    #[test]
    fn the_last_pid_is_read_only_where_it_is_our_own() {
        let plain = b"24 23 0:22 / /proc rw,nosuid shared:5 - proc proc rw\n";
        let mut lxcfs = plain.to_vec();
        lxcfs.extend(
            b"91 24 0:52 /proc/loadavg /proc/loadavg rw,nosuid - fuse.lxcfs lxcfs rw,user_id=0\n",
        );
        assert_eq!(last_pid_source(true, plain), Some(LastPid::Namespace));
        assert_eq!(last_pid_source(true, &lxcfs), Some(LastPid::Namespace));
        assert_eq!(last_pid_source(false, plain), Some(LastPid::Loadavg));
        assert_eq!(last_pid_source(false, &lxcfs), None);

        let mut sources = vec![LastPid::Loadavg];
        if Path::new(NS_LAST_PID).exists() {
            sources.push(LastPid::Namespace);
        }
        for last_pid in sources {
            let mut group = LinuxGroup { pgid: 1, last_pid };
            assert!(group.last_pid().unwrap() > 0, "{last_pid:?}");
        }
    }

    /// CR-33: only an error that can come after the process has started leaves
    /// doubt about it.
    #[test]
    fn a_spawn_error_says_whether_a_process_may_be_left() {
        for (errno, cleanup) in [
            (libc::ENOENT, Cleanup::Verified),
            (libc::EACCES, Cleanup::Verified),
            (libc::EAGAIN, Cleanup::Verified),
            (libc::EMFILE, Cleanup::Verified),
            (libc::ENOSPC, Cleanup::Unverified),
            (libc::ENOMEM, Cleanup::Unverified),
        ] {
            let error = io::Error::from_raw_os_error(errno);
            assert_eq!(cleanup_after_spawn_error(&error), cleanup, "{error}");
        }
        // Tokio's own errors have no errno; neither has std's for a NUL byte,
        // which comes before the process.
        let shutdown = io::Error::other("the runtime is being shut down");
        assert_eq!(cleanup_after_spawn_error(&shutdown), Cleanup::Unverified);
        let nul = std::process::Command::new("a\0b").spawn().unwrap_err();
        assert_eq!(cleanup_after_spawn_error(&nul), Cleanup::Verified);
    }

    /// CR-29: the look reads every process on the machine, so no name and no
    /// half-gone process may stop it.
    #[cfg(target_os = "linux")]
    #[test]
    fn living_members_are_told_apart_in_any_stat() {
        let stat = |name: &[u8], state: &str, group: &str, threads: u32| {
            let mut stat = b"9 (".to_vec();
            stat.extend_from_slice(name);
            stat.extend_from_slice(
                format!(") {state} 1 {group} 9 0 -1 4 0 0 0 0 0 0 0 0 20 0 {threads} 0 77 0\n")
                    .as_bytes(),
            );
            stat
        };
        for (name, state, group, threads, living) in [
            (&b"sh"[..], "S", "42", 1, true),
            (b"\xff\xfe) Z 1 7", "R", "42", 1, true),
            (b"\xff", "S", "43", 1, false),
            (b"sh", "Z", "42", 1, false),
            (b"sh", "Z", "42", 2, true),
            (b"sh", "X", "42", 1, true),
            (b"sh", "X", "43", 1, false),
            (b"sh", "X", "-1", 0, true),
            (b"sh", "Z", "-1", 0, true),
        ] {
            let stat = stat(name, state, group, threads);
            let shown = String::from_utf8_lossy(&stat).into_owned();
            assert_eq!(may_be_living_member(&stat, 42).unwrap(), living, "{shown}");
        }
        assert!(may_be_living_member(b"9 (sh) S 1", 42).is_err());
    }

    /// CR-29: where `/proc` may hide a member, no look is proof.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_proc_that_hides_processes_is_recognised() {
        let root = "26 1 8:1 / / rw,relatime shared:1 - ext4 /dev/sda1 rw\n";
        for (proc, hides) in [
            (
                "25 26 0:23 / /proc rw,nosuid shared:13 - proc proc rw",
                false,
            ),
            (
                "25 26 0:23 / /proc rw shared:13 - proc proc rw,hidepid=invisible",
                true,
            ),
            ("25 26 0:23 / /proc rw - proc proc rw,gid=4,hidepid=1", true),
            ("25 26 0:23 / /mnt/proc rw - proc proc rw,hidepid=2", false),
        ] {
            let mountinfo = format!("{root}{proc}\n");
            assert_eq!(hides_processes(mountinfo.as_bytes()), hides, "{proc}");
        }
        assert!(!hides_processes(
            b"1 2 0:1 / /mnt/\xff rw - ext4 /dev/sda rw\n"
        ));
    }

    #[test]
    fn linux_stat_parser_handles_spaces_and_parens_in_comm() {
        // From field 3: state S, ppid 1, pgrp 4242, session 4242, tty 0,
        // tpgid -1, flags 4194304 (field 9), ..., starttime 987654321 (field 22).
        let sample = "4242 (weird (comm) name\nline2) S 1 4242 4242 0 -1 4194304 \
            100 0 1 0 10 5 0 0 20 0 3 0 987654321 12345678 100";
        let stat = parse_linux_proc_stat(sample).unwrap().unwrap();
        assert_eq!(stat.state, 'S');
        assert_eq!(stat.pgid, 4242);
        assert_eq!(stat.flags, 4_194_304);
        assert_eq!(stat.num_threads, 3);
        assert_eq!(stat.start_time, 987_654_321);
    }

    #[test]
    fn linux_stat_parser_rejects_truncated_text() {
        // Ends before field 22.
        let sample = "7 (x) S 1 7 7 0 -1 4194304 100 0 1 0 10 5 0 0 20 0 3 0";
        assert!(parse_linux_proc_stat(sample).is_err());
        assert!(parse_linux_proc_stat("no parenthesis").is_err());
    }

    /// The text of `/proc/7/stat` with process group `pgrp`.
    fn stat_text(pgrp: &str) -> String {
        format!("7 (x) S 1 {pgrp} 7 0 -1 4194304 100 0 1 0 10 5 0 0 20 0 1 0 500 123 100")
    }

    /// #63: a group of -1 is a task that was removed, and nothing else is.
    #[test]
    fn linux_stat_parser_takes_only_group_minus_one_for_a_removed_task() {
        assert_eq!(parse_linux_proc_stat(&stat_text("-1")).unwrap(), None);
        let stat = parse_linux_proc_stat(&stat_text("7")).unwrap().unwrap();
        assert_eq!((stat.pgid, stat.start_time), (7, 500));
        for pgrp in ["-2", "-01", "-", "--1", "-1x", "x", "4294967296"] {
            let err = parse_linux_proc_stat(&stat_text(pgrp)).unwrap_err();
            assert_eq!(err.kind(), io::ErrorKind::InvalidData, "{pgrp}");
        }
        // A text that is cut off is malformed, whatever its group.
        for cut in ["7 (x) X 0 -1", "7 (x) X 0 -1 -1 0 -1 4194304 100 0"] {
            let err = parse_linux_proc_stat(cut).unwrap_err();
            assert_eq!(err.kind(), io::ErrorKind::InvalidData, "{cut}");
        }
    }

    /// #63: what `linux_stat_with` says after these answers, the last of which
    /// repeats, and how many it asked for.
    fn stat_after(texts: &[Option<&str>]) -> (io::Result<Option<LinuxStat>>, usize) {
        let mut reads = 0;
        let stat = linux_stat_with(|| {
            let text = texts[reads.min(texts.len() - 1)];
            reads += 1;
            Ok(text.map(stat_text))
        });
        (stat, reads)
    }

    #[test]
    fn a_removed_task_is_no_process_unless_another_has_its_pid() {
        // Reaped: nobody has the pid any more.
        let (stat, reads) = stat_after(&[Some("-1"), None]);
        assert_eq!((stat.unwrap(), reads), (None, 2));
        // Another thread called `exec` and has the pid now: the process lives,
        // so "no process" would be wrong.
        let (stat, reads) = stat_after(&[Some("-1"), Some("7")]);
        assert_eq!((stat.unwrap().map(|stat| stat.pgid), reads), (Some(7), 2));
        // It can't be told: neither a process nor none, and not for ever.
        let (stat, reads) = stat_after(&[Some("-1")]);
        assert_eq!(stat.unwrap_err().kind(), io::ErrorKind::WouldBlock);
        assert_eq!(reads, STAT_READS);
        // Everything else is said at once.
        let (stat, reads) = stat_after(&[None]);
        assert_eq!((stat.unwrap(), reads), (None, 1));
        let (stat, reads) = stat_after(&[Some("-2")]);
        assert_eq!(stat.unwrap_err().kind(), io::ErrorKind::InvalidData);
        assert_eq!(reads, 1);
        let denied = linux_stat_with(|| Err(io::ErrorKind::PermissionDenied.into()));
        assert_eq!(denied.unwrap_err().kind(), io::ErrorKind::PermissionDenied);
    }

    /// A folder of its own for one test, deleted at the end.
    struct TestDir(PathBuf);

    impl TestDir {
        fn new(name: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("atrium-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            // As the kernel gives it (macOS: `/private/var`, not `/var`).
            Self(std::fs::canonicalize(dir).unwrap())
        }

        /// Adds an empty file with `mode`.
        fn file(&self, path: &str, mode: u32) {
            use std::os::unix::fs::PermissionsExt;

            let path = self.0.join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, "").unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(mode)).unwrap();
        }
    }

    impl Drop for TestDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// #63: the search passes over what the kernel can't run, and looks up a
    /// folder that isn't absolute from the child's.
    #[test]
    fn the_search_skips_what_this_user_cant_execute() {
        let dir = TestDir::new("path-search");
        dir.file("plain/tool", 0o644);
        std::fs::create_dir_all(dir.0.join("folder/tool")).unwrap();
        dir.file("first/tool", 0o755);
        dir.file("second/tool", 0o755);
        dir.file("tool", 0o755);

        let tool = std::path::Path::new("tool");
        let search = |paths: &str| {
            first_in_path(tool, paths.as_ref(), Some(&dir.0), can_execute)
                .map(|found| found.strip_prefix(&dir.0).unwrap().to_path_buf())
        };
        let found = |path: &str| Some(PathBuf::from(path));
        assert_eq!(
            search("missing:plain:folder:first:second"),
            found("first/tool")
        );
        assert_eq!(search("second:first"), found("second/tool"));
        // An empty entry is the child's folder itself.
        assert_eq!(search("plain::first"), found("tool"));
        assert_eq!(search("missing:plain:folder"), None);
        // The same with folders that are absolute.
        let absolute = ["plain", "first"].map(|name| dir.0.join(name));
        let absolute = std::env::join_paths(absolute).unwrap();
        assert_eq!(
            search(absolute.to_str().expect("a temp folder in UTF-8")),
            found("first/tool")
        );
    }

    /// #63: the search is in the child's own `PATH`. Without one it is in the C
    /// library's default, never in this process's.
    #[test]
    fn the_search_is_in_the_childs_own_path() {
        let own = || Some(std::ffi::OsString::from("/ours"));
        let mut command = std::process::Command::new("tool");
        command.env("OTHER", "/other");
        let path = ChildPath::of(&command);
        assert_eq!(path, ChildPath::Inherited);
        assert_eq!(linux_search_path(&path, own()), "/ours");
        // This process has none either.
        assert_eq!(linux_search_path(&path, None), LIBC_DEFAULT_PATH);

        command.env("PATH", "/theirs");
        let path = ChildPath::of(&command);
        assert_eq!(path, ChildPath::Set("/theirs".into()));
        assert_eq!(linux_search_path(&path, own()), "/theirs");

        // An empty one isn't a missing one.
        command.env("PATH", "");
        assert_eq!(linux_search_path(&ChildPath::of(&command), own()), "");

        command.env_remove("PATH");
        let path = ChildPath::of(&command);
        assert_eq!(path, ChildPath::Unset);
        assert_eq!(linux_search_path(&path, own()), LIBC_DEFAULT_PATH);
    }

    /// #63: the same through a real spawn. The child is gone before it is
    /// identified, so what is recorded is the search's answer.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_child_that_is_gone_is_recorded_with_the_file_that_ran() {
        use std::os::unix::process::CommandExt;

        let dir = TestDir::new("path-spawn");
        dir.file("plain/tool", 0o644);
        std::fs::create_dir_all(dir.0.join("first")).unwrap();
        std::os::unix::fs::symlink("/bin/sh", dir.0.join("first/tool")).unwrap();

        let mut command = std::process::Command::new("tool");
        command
            .args(["-c", "exit 0"])
            .env("PATH", "plain:first")
            .current_dir(&dir.0)
            .process_group(0);
        let mut child = command.spawn().expect("the kernel finds first/tool");
        let pid = child.id();
        let exited = wait_until_exited_no_reap_sync(pid, Duration::from_secs(60));
        let found = identify_spawned(
            pid,
            std::path::Path::new("tool"),
            Some(&dir.0),
            &ChildPath::of(&command),
        );
        assert!(child.wait().unwrap().success());
        assert!(exited.unwrap(), "it was gone when it was identified");
        assert_eq!(
            found.unwrap().executable,
            std::fs::canonicalize("/bin/sh").unwrap()
        );
    }

    /// #63: without a `PATH` the spawn finds the program where this file says
    /// the C library looks. The child waits for input, so the kernel names its
    /// executable.
    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn without_a_path_the_spawn_looks_in_the_default_folders() {
        let mut command = tokio::process::Command::new("sh");
        command
            .args(["-c", "read _"])
            .env_remove("PATH")
            .stdin(std::process::Stdio::piped());
        let mut child = spawn_recorded(command).expect("sh is in a default folder");
        let live = identify(child.identity.pid);
        terminate(&mut child, Duration::ZERO).await.unwrap();
        assert_eq!(
            live.unwrap().expect("it waits for input").executable,
            resolve_spawn_executable(std::path::Path::new("sh"), None, &ChildPath::Unset)
        );
    }

    /// One look at a process whose `/proc` entries say these things in turn.
    #[derive(Clone, Copy)]
    struct Shown {
        first: Option<LinuxStat>,
        exe: Result<&'static str, io::ErrorKind>,
        thread_exe: Option<&'static str>,
        after: Option<LinuxStat>,
    }

    /// Shows one of `looks` after the other, and the last one for ever.
    struct ShownTask<'a> {
        looks: &'a [Shown],
        turn: usize,
        /// Whether this look has read its first stat.
        begun: bool,
    }

    impl<'a> ShownTask<'a> {
        fn new(looks: &'a [Shown]) -> Self {
            Self {
                looks,
                turn: 0,
                begun: false,
            }
        }

        fn now(&self) -> Shown {
            self.looks[self.turn.min(self.looks.len() - 1)]
        }
    }

    impl TaskView for ShownTask<'_> {
        fn stat(&mut self) -> io::Result<Option<LinuxStat>> {
            let again = std::mem::replace(&mut self.begun, true);
            Ok(if again {
                self.now().after
            } else {
                self.now().first
            })
        }

        fn exe(&mut self) -> io::Result<PathBuf> {
            self.now().exe.map(PathBuf::from).map_err(io::Error::from)
        }

        fn thread_exe(&mut self) -> Option<PathBuf> {
            self.now().thread_exe.map(PathBuf::from)
        }

        fn pause(&mut self, turn: u32) {
            assert_eq!(turn as usize, self.turn);
            self.turn += 1;
            self.begun = false;
        }
    }

    const NO_EXE: Result<&str, io::ErrorKind> = Err(io::ErrorKind::NotFound);

    /// A leader that has exited while `threads - 1` others run.
    fn exited_leader(threads: u64) -> LinuxStat {
        with_threads(stat('Z', LIVE | PF_EXITING, 500), threads)
    }

    /// #63: the first thread was started, and the leader exited, after the stat
    /// was read. That stat shows one thread, but the process has another.
    #[test]
    fn a_leader_that_exits_after_a_late_first_thread_is_identified() {
        let first = stat('S', LIVE, 500);
        for after in [
            exited_leader(2),
            with_threads(stat('R', LIVE | PF_EXITING, 500), 2),
        ] {
            let shown = Shown {
                first: Some(first),
                exe: NO_EXE,
                thread_exe: Some("/bin/live"),
                after: Some(after),
            };
            assert_eq!(
                look_at_exe(100, &mut ShownTask::new(&[shown])).unwrap(),
                ExeLook::Process(first, "/bin/live".into()),
                "{after:?}"
            );
        }
    }

    /// #63: another thread's `exe` makes nobody a living process who isn't, and
    /// nobody the same process who may be another.
    #[test]
    fn a_threads_exe_counts_only_for_the_same_process_while_it_has_threads() {
        let first = stat('S', LIVE, 500);
        let look = |exe, after| {
            let shown = Shown {
                first: Some(first),
                exe,
                thread_exe: Some("/bin/live"),
                after,
            };
            look_at_exe(100, &mut ShownTask::new(&[shown]))
        };
        // It has ended since, or is about to.
        for after in [
            None,
            Some(exited_leader(1)),
            Some(stat('X', LIVE | PF_EXITING, 500)),
            Some(stat('R', LIVE | PF_EXITING, 500)),
        ] {
            assert_eq!(
                look(NO_EXE, after).unwrap(),
                ExeLook::NoProcess,
                "{after:?}"
            );
        }
        // One thread is left, and it isn't ending: it has just called `exec`,
        // and its own link will say what it runs.
        assert_eq!(
            look(NO_EXE, Some(first)).unwrap(),
            ExeLook::NoExe {
                first,
                after: first
            }
        );
        // The pid is another process's, or the process has changed its group.
        // Somebody lives there, so it isn't `ENOENT`.
        for after in [
            with_threads(stat('S', LIVE, 501), 2),
            with_threads(stat('S', LIVE, 499), 2),
            in_group(exited_leader(2), 200),
            stat('S', LIVE, 501),
        ] {
            let err = look(NO_EXE, Some(after)).unwrap_err();
            assert_eq!(err.kind(), io::ErrorKind::Other, "{after:?}");
        }
        // A link that may not be read isn't replaced by another one.
        let err = look(Err(io::ErrorKind::PermissionDenied), Some(exited_leader(2))).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::PermissionDenied);
    }

    /// #63: threads that end while they are looked for are looked for again, a
    /// limited number of times, and only in the same process.
    #[test]
    fn a_process_that_shows_no_exe_is_looked_at_again() {
        let leader = exited_leader(2);
        let hidden = Shown {
            first: Some(leader),
            exe: NO_EXE,
            thread_exe: None,
            after: Some(leader),
        };
        assert_eq!(
            look_at_exe(100, &mut ShownTask::new(&[hidden])).unwrap(),
            ExeLook::NoExe {
                first: leader,
                after: leader
            }
        );
        let again = |then: &[Shown]| {
            let looks: Vec<Shown> = [hidden, hidden].iter().chain(then).copied().collect();
            let mut task = ShownTask::new(&looks);
            let found = look_again_for_exe(100, &leader, &mut task);
            (found.map_err(|err| err.kind()), task.turn)
        };
        let found = Shown {
            thread_exe: Some("/bin/live"),
            ..hidden
        };
        assert_eq!(again(&[found]), (Ok("/bin/live".into()), 2));

        // It lives and never shows one: "try again", not `ENOENT`.
        let try_again = Err(io::ErrorKind::WouldBlock);
        assert_eq!(again(&[]), (try_again.clone(), EXE_LOOKS as usize));

        // It is gone, or another process has the pid, whose `exe` isn't the
        // answer: refused, as after the first look.
        let gone = Shown {
            first: None,
            ..hidden
        };
        assert_eq!(again(&[gone]), (try_again.clone(), 2));
        for other in [stat('S', LIVE, 501), in_group(stat('S', LIVE, 500), 200)] {
            let other = Shown {
                first: Some(other),
                exe: Ok("/bin/other"),
                thread_exe: None,
                after: Some(other),
            };
            assert_eq!(again(&[other]), (try_again.clone(), 2));
        }
        let denied = Shown {
            exe: Err(io::ErrorKind::PermissionDenied),
            ..hidden
        };
        assert_eq!(again(&[denied]), (Err(io::ErrorKind::PermissionDenied), 2));
    }

    /// A task as `/proc/<pid>/stat` shows it: one thread, process group 100.
    fn stat(state: char, flags: u64, start_time: u64) -> LinuxStat {
        LinuxStat {
            state,
            flags,
            num_threads: 1,
            pgid: 100,
            start_time,
        }
    }

    /// The same task seen in another process group.
    fn in_group(mut stat: LinuxStat, pgid: u32) -> LinuxStat {
        stat.pgid = pgid;
        stat
    }

    /// The same task with `threads` threads in its process.
    fn with_threads(mut stat: LinuxStat, threads: u64) -> LinuxStat {
        stat.num_threads = threads;
        stat
    }

    const LIVE: u64 = 0x0040_0000; // PF_RANDOMIZE, an ordinary task
    const ENOENT: Result<(), io::ErrorKind> = Err(io::ErrorKind::NotFound);
    const EACCES: Result<(), io::ErrorKind> = Err(io::ErrorKind::PermissionDenied);

    #[test]
    fn only_a_missing_exe_on_the_same_exiting_leader_allows_waiting() {
        use io::ErrorKind::{NotFound, PermissionDenied};

        let first = with_threads(stat('R', LIVE, 500), 3);
        let exiting = with_threads(stat('R', LIVE | PF_EXITING, 500), 2);
        let zombie = LinuxStat {
            state: 'Z',
            ..exiting
        };
        let reused = LinuxStat {
            start_time: 501,
            ..zombie
        };
        for (error, after, wait) in [
            (NotFound, exiting, true),
            (NotFound, zombie, true),
            (NotFound, first, false),
            (NotFound, reused, false),
            (NotFound, in_group(zombie, 200), false),
            (PermissionDenied, zombie, false),
        ] {
            assert_eq!(
                can_wait_for_spawned_exit(100, error, &first, &after),
                wait,
                "{error:?}, {after:?}"
            );
            // The ordinary lookup, including recovery, has no such fallback.
            assert_eq!(
                judge_exe_read(Err(error), &first, Some(&after)),
                ExeVerdict::Unverifiable
            );
        }
        assert!(!can_wait_for_spawned_exit(200, NotFound, &first, &zombie));
    }

    #[test]
    fn spawned_exit_requires_the_whole_child_to_be_waitable_and_still_match() {
        let first = with_threads(stat('Z', LIVE | PF_EXITING, 500), 2);
        let exited = Some(LeaderExit {
            exit_code: Some(0),
            signal: None,
        });
        let killed = Some(LeaderExit {
            exit_code: None,
            signal: Some(libc::SIGKILL),
        });
        let same = (first.pgid, first.start_time);
        assert!(spawned_exit_confirmed(&first, same, exited));
        assert!(spawned_exit_confirmed(&first, same, killed));
        // Only the leader exited. waitid has no status while workers live.
        assert!(!spawned_exit_confirmed(&first, same, None));
        // Someone reaped it (ECHILD), the pid was reused, or the group changed.
        assert!(!spawned_exit_confirmed(
            &first,
            same,
            Some(LeaderExit::default())
        ));
        assert!(!spawned_exit_confirmed(&first, (100, 501), exited));
        assert!(!spawned_exit_confirmed(&first, (200, 500), exited));
    }

    #[test]
    fn dead_states_table() {
        for (state, threads, dead) in [
            ('R', 1, false),
            ('S', 1, false),
            ('D', 1, false),
            ('T', 1, false),
            ('X', 1, true),
            ('x', 1, true),
            ('Z', 1, true),
            ('Z', 0, true),
            // A leader that exited while other threads run: not dead.
            ('Z', 2, false),
            // A dead task is dead whatever its thread count says.
            ('X', 3, true),
            ('x', 3, true),
        ] {
            assert_eq!(
                with_threads(stat(state, LIVE, 500), threads).is_dead(),
                dead,
                "state {state}, {threads} threads"
            );
        }
    }

    #[test]
    fn exe_read_decision_table() {
        use ExeVerdict::{Identity, NoProcess, Unverifiable};
        let first = stat('S', LIVE, 500);
        // The same task, a moment later.
        let same = |state, flags| stat(state, flags, 500);
        // A thread-group leader that has exited while its worker runs.
        let leader_z = with_threads(stat('Z', LIVE | PF_EXITING, 500), 2);
        // A thread-group leader that is mid-exit (not yet Z) while its worker runs.
        let leader_exiting = with_threads(stat('S', LIVE | PF_EXITING, 500), 2);
        let table = [
            // The read worked.
            (
                "exe ok, same task",
                first,
                Ok(()),
                Some(same('S', LIVE)),
                Identity,
            ),
            (
                "exe ok, task now zombie",
                first,
                Ok(()),
                Some(same('Z', LIVE)),
                Identity,
            ),
            (
                "exe ok, pid reused (other start time)",
                first,
                Ok(()),
                Some(stat('S', LIVE, 501)),
                Unverifiable,
            ),
            ("exe ok, /proc entry gone", first, Ok(()), None, NoProcess),
            // The identity is built from `first`, so a changed process group
            // is a different identity, whatever else the second read says.
            (
                "exe ok, process group changed",
                first,
                Ok(()),
                Some(in_group(same('S', LIVE), 9000)),
                Unverifiable,
            ),
            (
                "ENOENT, exiting, process group changed",
                first,
                ENOENT,
                Some(in_group(same('S', LIVE | PF_EXITING), 9000)),
                Unverifiable,
            ),
            (
                "EACCES, zombie, process group changed",
                first,
                EACCES,
                Some(in_group(same('Z', LIVE), 9000)),
                Unverifiable,
            ),
            (
                "exe ok, process group went down",
                first,
                Ok(()),
                Some(in_group(same('S', LIVE), 50)),
                Unverifiable,
            ),
            (
                "ENOENT, kernel thread, process group went down",
                first,
                ENOENT,
                Some(in_group(same('S', PF_KTHREAD), 0)),
                Unverifiable,
            ),
            // ENOENT: only dead, exiting or kernel threads are "no process".
            (
                "ENOENT, exiting",
                first,
                ENOENT,
                Some(same('S', LIVE | PF_EXITING)),
                NoProcess,
            ),
            (
                "ENOENT, zombie",
                first,
                ENOENT,
                Some(same('Z', LIVE)),
                NoProcess,
            ),
            (
                "ENOENT, dead X",
                first,
                ENOENT,
                Some(same('X', LIVE)),
                NoProcess,
            ),
            (
                "ENOENT, kernel thread",
                first,
                ENOENT,
                Some(same('S', PF_KTHREAD)),
                NoProcess,
            ),
            (
                "ENOENT, ordinary live process",
                first,
                ENOENT,
                Some(same('S', LIVE)),
                Unverifiable,
            ),
            ("ENOENT, /proc entry gone", first, ENOENT, None, NoProcess),
            (
                "ENOENT, exiting but pid reused",
                first,
                ENOENT,
                Some(stat('S', LIVE | PF_EXITING, 501)),
                Unverifiable,
            ),
            (
                "ENOENT, zombie but pid reused",
                first,
                ENOENT,
                Some(stat('Z', LIVE, 501)),
                Unverifiable,
            ),
            // A replaced pid is `Unverifiable` before anything else about the
            // new task is looked at (mutation checks: the order of the tests).
            (
                "ENOENT, kernel thread, but pid reused",
                first,
                ENOENT,
                Some(stat('S', PF_KTHREAD, 501)),
                Unverifiable,
            ),
            (
                "EACCES, zombie, but pid reused",
                first,
                EACCES,
                Some(stat('Z', LIVE, 501)),
                Unverifiable,
            ),
            (
                "exe ok, start time went backwards",
                first,
                Ok(()),
                Some(stat('S', LIVE, 499)),
                Unverifiable,
            ),
            (
                "ENOENT, exiting, start time went backwards",
                first,
                ENOENT,
                Some(stat('S', LIVE | PF_EXITING, 499)),
                Unverifiable,
            ),
            (
                "ENOENT, dead x",
                first,
                ENOENT,
                Some(same('x', LIVE)),
                NoProcess,
            ),
            (
                "EACCES, dead x",
                first,
                EACCES,
                Some(same('x', LIVE)),
                NoProcess,
            ),
            (
                "EACCES, dead X",
                first,
                EACCES,
                Some(same('X', LIVE)),
                NoProcess,
            ),
            ("EACCES, /proc entry gone", first, EACCES, None, NoProcess),
            // Other errors stay errors for a live task.
            (
                "EACCES, live",
                first,
                EACCES,
                Some(same('S', LIVE)),
                Unverifiable,
            ),
            (
                "EACCES, exiting",
                first,
                EACCES,
                Some(same('S', LIVE | PF_EXITING)),
                Unverifiable,
            ),
            (
                "EACCES, kernel thread",
                first,
                EACCES,
                Some(same('S', PF_KTHREAD)),
                Unverifiable,
            ),
            // A dead task is gone whatever the error was.
            (
                "EACCES, zombie",
                first,
                EACCES,
                Some(same('Z', LIVE)),
                NoProcess,
            ),
            // A leader that exited while other threads run is judged as a
            // live task, not as a dead one.
            (
                "Z leader with a worker, exe read from the worker",
                leader_z,
                Ok(()),
                Some(leader_z),
                Identity,
            ),
            (
                "Z leader with a worker, no exe, exiting flag",
                leader_z,
                ENOENT,
                Some(leader_z),
                Unverifiable,
            ),
            (
                "exiting leader (not yet Z) with a worker, exe read from the worker",
                leader_exiting,
                Ok(()),
                Some(leader_exiting),
                Identity,
            ),
            (
                "exiting leader (not yet Z) with a worker, no exe",
                with_threads(first, 2),
                ENOENT,
                Some(with_threads(same('S', LIVE | PF_EXITING), 2)),
                Unverifiable,
            ),
            (
                "Z leader with a worker, no exe, no exiting flag",
                leader_z,
                ENOENT,
                Some(with_threads(stat('Z', LIVE, 500), 2)),
                Unverifiable,
            ),
            (
                "Z leader with a worker, EACCES",
                leader_z,
                EACCES,
                Some(leader_z),
                Unverifiable,
            ),
            (
                "Z leader with a worker, pid reused",
                leader_z,
                Ok(()),
                Some(with_threads(stat('Z', LIVE | PF_EXITING, 501), 2)),
                Unverifiable,
            ),
            (
                "Z leader, the worker is gone by the second read",
                leader_z,
                ENOENT,
                Some(stat('Z', LIVE | PF_EXITING, 500)),
                NoProcess,
            ),
            (
                "exiting leader, the worker is gone by the second read",
                with_threads(first, 2),
                ENOENT,
                Some(same('S', LIVE | PF_EXITING)),
                NoProcess,
            ),
            (
                "Z leader, the worker is gone by the second read, EACCES",
                leader_z,
                EACCES,
                Some(stat('Z', LIVE | PF_EXITING, 500)),
                NoProcess,
            ),
        ];
        for (name, first, exe, after, expected) in table {
            assert_eq!(
                judge_exe_read(exe, &first, after.as_ref()),
                expected,
                "{name}"
            );
        }
    }

    #[test]
    fn vfork_pre_exec_predicate_detects_parent_exe_only() {
        let self_exe = std::path::Path::new("/usr/bin/atriumd");
        let sleep_exe = std::path::Path::new("/usr/bin/sleep");

        assert!(is_pre_exec_vfork_exe(self_exe, self_exe, sleep_exe));
        assert!(!is_pre_exec_vfork_exe(sleep_exe, self_exe, sleep_exe));
        assert!(!is_pre_exec_vfork_exe(self_exe, self_exe, self_exe));
    }

    #[test]
    fn macos_exe_error_decision_table() {
        let first = MacosBsdSummary {
            pid: 4242,
            ppid: 1000,
            pgid: 4242,
            status: 2, // SRUN
            flags: 0,
            start_time: 1_700_000_000_123_456,
        };
        let same = |status, flags| MacosBsdSummary {
            status,
            flags,
            ..first
        };
        let reused = |status, flags| MacosBsdSummary {
            status,
            flags,
            start_time: first.start_time + 1,
            ..first
        };
        let moved_pgid = |status, flags| MacosBsdSummary {
            status,
            flags,
            pgid: 9999,
            ..first
        };

        for (name, kind, after, expected) in [
            ("gone + NotFound", io::ErrorKind::NotFound, None, true),
            (
                "gone + PermissionDenied",
                io::ErrorKind::PermissionDenied,
                None,
                true,
            ),
            (
                "same zombie + NotFound",
                io::ErrorKind::NotFound,
                Some(same(MACOS_SZOMB, 0)),
                true,
            ),
            (
                "same zombie + PermissionDenied",
                io::ErrorKind::PermissionDenied,
                Some(same(MACOS_SZOMB, 0)),
                true,
            ),
            (
                "same exiting + NotFound",
                io::ErrorKind::NotFound,
                Some(same(2, MACOS_PROC_FLAG_INEXIT)),
                true,
            ),
            (
                "same exiting + PermissionDenied stays error",
                io::ErrorKind::PermissionDenied,
                Some(same(2, MACOS_PROC_FLAG_INEXIT)),
                false,
            ),
            (
                "same live + NotFound stays error",
                io::ErrorKind::NotFound,
                Some(same(2, 0)),
                false,
            ),
            (
                "reused zombie fails closed",
                io::ErrorKind::NotFound,
                Some(reused(MACOS_SZOMB, 0)),
                false,
            ),
            (
                "reused exiting fails closed",
                io::ErrorKind::NotFound,
                Some(reused(2, MACOS_PROC_FLAG_INEXIT)),
                false,
            ),
            (
                "changed pgid zombie fails closed",
                io::ErrorKind::NotFound,
                Some(moved_pgid(MACOS_SZOMB, 0)),
                false,
            ),
        ] {
            assert_eq!(
                macos_exe_error_is_exiting(kind, &first, after.as_ref()),
                expected,
                "{name}"
            );
        }
    }

    #[test]
    fn macos_zombie_timings_fallback_handles_zombies_races_and_errors() {
        let zombie = MacosBsdSummary {
            pid: 4242,
            ppid: 1000,
            pgid: 4242,
            status: MACOS_SZOMB,
            flags: MACOS_PROC_FLAG_INEXIT,
            start_time: 1_700_000_000_654_321,
        };

        // 1. Immediate zombie hit for an owned, unreaped child: no retries.
        let mut pauses = Vec::new();
        let mut owned_checks = 0;
        let got = macos_zombie_timings_with(
            4242,
            1000,
            MACOS_ZOMBIE_TIMINGS_POLL,
            || Ok(Some(zombie)),
            || {
                owned_checks += 1;
                Ok(true)
            },
            |dur| pauses.push(dur),
        )
        .expect("immediate zombie hit");
        assert_eq!(got, (4242, zombie.start_time));
        assert_eq!(owned_checks, 1);
        assert!(pauses.is_empty());

        // 2. Live/exiting owned child (e.g. `identify` saw `PROC_FLAG_INEXIT`).
        let exiting = MacosBsdSummary {
            status: 2,
            ..zombie
        };
        let got = macos_zombie_timings_with(
            4242,
            1000,
            MACOS_ZOMBIE_TIMINGS_POLL,
            || Ok(Some(exiting)),
            || Ok(true),
            |_| panic!("must not pause"),
        )
        .expect("exiting owned child");
        assert_eq!(got, (4242, zombie.start_time));

        // 3. Transient `ESRCH` during mid-exit (`proc_refdrain`), then zombie.
        let mut attempts = 0;
        let mut pauses = Vec::new();
        let got = macos_zombie_timings_with(
            4242,
            1000,
            MACOS_ZOMBIE_TIMINGS_POLL,
            || {
                attempts += 1;
                Ok(if attempts < 3 { None } else { Some(zombie) })
            },
            || Ok(true),
            |dur| pauses.push(dur),
        )
        .expect("transient ESRCH then zombie");
        assert_eq!(got, (4242, zombie.start_time));
        assert_eq!(attempts, 3);
        assert_eq!(pauses.len(), 2);
        assert_eq!(pauses[0], Duration::ZERO);
        assert!(pauses[1] > Duration::ZERO);

        // 4. Already reaped (`ESRCH` + `ECHILD`): fails closed immediately.
        let err = macos_zombie_timings_with(
            4242,
            1000,
            MACOS_ZOMBIE_TIMINGS_POLL,
            || Ok(None),
            || Ok(false),
            |_| panic!("already-reaped child must fail closed without retrying"),
        )
        .expect_err("reaped child must fail");
        assert_eq!(err.kind(), io::ErrorKind::NotFound);

        // 5. Reaped before ownership confirmation (even if `proc_bsdinfo` hit).
        let err = macos_zombie_timings_with(
            4242,
            1000,
            MACOS_ZOMBIE_TIMINGS_POLL,
            || Ok(Some(zombie)),
            || Ok(false),
            |_| panic!("must fail closed immediately"),
        )
        .expect_err("lost ownership must fail");
        assert_eq!(err.kind(), io::ErrorKind::NotFound);

        // 6. PID reused by another parent or PID mismatch: fails closed.
        for bad in [
            MacosBsdSummary {
                ppid: 999,
                ..zombie
            },
            MacosBsdSummary {
                pid: 4243,
                ..zombie
            },
        ] {
            let err = macos_zombie_timings_with(
                4242,
                1000,
                MACOS_ZOMBIE_TIMINGS_POLL,
                || Ok(Some(bad)),
                || panic!("mismatched pid/ppid must fail before waitid"),
                |_| panic!("must not pause"),
            )
            .expect_err("mismatched identity must fail");
            assert_eq!(err.kind(), io::ErrorKind::NotFound);
        }

        // 7. Real OS errors from `proc_pidinfo` and `waitid` propagate directly.
        let err = macos_zombie_timings_with(
            4242,
            1000,
            MACOS_ZOMBIE_TIMINGS_POLL,
            || Err(io::Error::new(io::ErrorKind::PermissionDenied, "eperm")),
            || panic!("must not call waitid after proc_pidinfo error"),
            |_| panic!("must not pause"),
        )
        .expect_err("proc_pidinfo error propagates");
        assert_eq!(err.kind(), io::ErrorKind::PermissionDenied);

        for bsd_result in [Some(zombie), None] {
            let err = macos_zombie_timings_with(
                4242,
                1000,
                MACOS_ZOMBIE_TIMINGS_POLL,
                || Ok(bsd_result),
                || Err(io::Error::new(io::ErrorKind::InvalidInput, "einval")),
                |_| panic!("must not pause"),
            )
            .expect_err("waitid error propagates");
            assert_eq!(err.kind(), io::ErrorKind::InvalidInput);
        }

        // 8. Persistent transient `None` past deadline fails closed with NotFound.
        let mut timed_out_pauses = 0;
        let err = macos_zombie_timings_with(
            4242,
            1000,
            Duration::from_millis(3),
            || Ok(None),
            || Ok(true),
            |dur| {
                timed_out_pauses += 1;
                if dur.is_zero() {
                    std::thread::yield_now();
                } else {
                    std::thread::sleep(dur);
                }
            },
        )
        .expect_err("persistent ESRCH must time out fail-closed");
        assert_eq!(err.kind(), io::ErrorKind::NotFound);
        assert!(timed_out_pauses >= 1);
    }

    /// Regression for PR #30 macOS run 49625606570: when an owned child has
    /// certainly exited and is not yet reaped (`waitid(WNOWAIT)`), ordinary
    /// `identify` stays live-only (`None`) while `platform_zombie_timings` and
    /// `identify_spawned` recover the zombie's kernel `pgid` and `start_time`
    /// without reaping it.
    #[cfg(target_os = "macos")]
    #[test]
    fn macos_zombie_fallback_identifies_unreaped_exited_child() {
        use std::os::unix::process::CommandExt;
        use std::path::Path;
        use std::process::Stdio;

        struct ReapGuard(Option<std::process::Child>);
        impl Drop for ReapGuard {
            fn drop(&mut self) {
                if let Some(mut child) = self.0.take() {
                    let _ = child.kill();
                    let _ = child.wait();
                }
            }
        }

        let child = std::process::Command::new("/bin/sh")
            .arg("-c")
            .arg("read _; exit 7")
            .env_clear()
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .process_group(0)
            .spawn()
            .expect("spawn owned child");
        let mut guard = ReapGuard(Some(child));
        let pid = guard.0.as_ref().expect("child").id();
        let raw_pid = i32::try_from(pid).expect("pid fits i32");

        // Capture live identity while blocked on stdin to verify exact PID,
        // PGID, and start-time provenance once the child becomes a zombie.
        let live = identify(pid)
            .expect("identify live child")
            .expect("child must be alive while stdin is open");
        assert_eq!(live.pid, pid);
        assert_eq!(live.pgid, pid);
        assert!(live.start_time > 0, "live start_time must be non-zero");

        // Close stdin so the child exits with status 7, then wait with
        // `WEXITED | WNOWAIT` so it is guaranteed exited and still unreaped.
        drop(guard.0.as_mut().expect("child").stdin.take());
        let (si_pid, si_code, si_status) = loop {
            // SAFETY: `siginfo_t` is a C POD struct/union valid when
            // all-bits-zero, `&mut info` is valid for the duration of `waitid`,
            // and `WNOWAIT` leaves the exited child unreaped.
            let (rc, si_pid, si_code, si_status) = unsafe {
                let mut info: libc::siginfo_t = std::mem::zeroed();
                let rc = libc::waitid(
                    libc::P_PID,
                    raw_pid as libc::id_t,
                    &mut info,
                    libc::WEXITED | libc::WNOWAIT,
                );
                (rc, info.si_pid, info.si_code, info.si_status)
            };
            if rc == 0 {
                break (si_pid, si_code, si_status);
            }
            let err = io::Error::last_os_error();
            assert_eq!(
                err.raw_os_error(),
                Some(libc::EINTR),
                "waitid(WNOWAIT) failed: {err}"
            );
        };
        assert_eq!(si_pid, raw_pid, "waitid must report the exited child");
        assert_eq!(si_code, libc::CLD_EXITED);
        assert_eq!(si_status & 0xff, 7);

        // Ordinary `identify` and live-only helpers must stay live-only.
        assert_eq!(identify(pid).expect("identify zombie"), None);
        assert!(
            proc_bsd_info(raw_pid)
                .expect("live proc_bsd_info")
                .is_none()
        );
        assert_eq!(
            macos_start_time(raw_pid).expect("macos_start_time zombie"),
            None
        );

        // Zombie-aware fallback must recover the exact kernel pgid and
        // start_time for our still-owned, unreaped child.
        let (pgid, start_time) =
            platform_zombie_timings(raw_pid).expect("platform_zombie_timings for unreaped zombie");
        assert_eq!(pgid, live.pgid);
        assert_eq!(start_time, live.start_time);

        let sh = Path::new("/bin/sh");
        let expected_exe = resolve_spawn_executable(sh, None, &ChildPath::Inherited);
        let fallback_id = identify_spawned(pid, sh, None, &ChildPath::Inherited)
            .expect("identify_spawned must succeed for unreaped zombie");
        assert_eq!(fallback_id.pid, live.pid);
        assert_eq!(fallback_id.pgid, live.pgid);
        assert_eq!(fallback_id.start_time, live.start_time);
        assert_eq!(fallback_id.executable, expected_exe);

        // Sole reaping preserved: the child is still awaiting reaping and
        // `Child::try_wait` reaps it with its real exit status.
        assert_eq!(
            peek_exit(pid).expect("peek_exit still unreaped"),
            Some(LeaderExit {
                exit_code: Some(7),
                signal: None,
            })
        );
        let status = guard
            .0
            .as_mut()
            .expect("child")
            .try_wait()
            .expect("try_wait after fallback")
            .expect("child must still be awaiting reap");
        guard.0 = None;
        assert_eq!(status.code(), Some(7));

        // After reaping, both ordinary `identify` and zombie fallback fail
        // closed.
        assert_eq!(identify(pid).expect("identify after reap"), None);
        let err = platform_zombie_timings(raw_pid).expect_err("reaped child must fail closed");
        assert_eq!(err.kind(), io::ErrorKind::NotFound);
        let err = identify_spawned(pid, sh, None, &ChildPath::Inherited)
            .expect_err("identify_spawned after reap must fail closed");
        assert_eq!(err.kind(), io::ErrorKind::NotFound);

        // Non-child processes must also fail closed even though `proc_pidinfo`
        // can inspect our own PID.
        let self_pid = i32::try_from(std::process::id()).expect("self pid fits i32");
        let err = platform_zombie_timings(self_pid)
            .expect_err("non-child pid must fail closed in zombie fallback");
        assert_eq!(err.kind(), io::ErrorKind::NotFound);
    }

    /// Regression for PR #30 macOS run 49625606570: fast-exiting commands
    /// spawned via `spawn_recorded` must not fail with
    /// `NotFound("spawned child vanished")` and must still clean up through
    /// `terminate`.
    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn macos_spawn_recorded_handles_fast_exiting_children() {
        for _ in 0..8 {
            let mut cmd = tokio::process::Command::new("/bin/sh");
            cmd.arg("-c")
                .arg("exit 0")
                .env_clear()
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null());
            let mut child = spawn_recorded(cmd).expect("spawn_recorded fast child");
            assert_eq!(child.identity.pgid, child.identity.pid);
            assert!(child.identity.start_time > 0);
            let term = terminate(&mut child, Duration::from_secs(5))
                .await
                .expect("terminate fast child");
            assert_eq!(term.exit_code, Some(0));
            assert!(!term.killed);
        }
    }
}
