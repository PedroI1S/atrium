//! M2 stage 1 tests (contract `docs/contracts/m2-stage1.md`): atrium-host supervise (M2 items): S13.

use std::process::Stdio;
use std::time::Duration;

use atrium_host::supervise::{
    CancelToken, ProcessIdentity, SupervisedChild, Termination, identify, spawn_group, terminate,
    terminate_blocking, wait_exited, wait_group_exited,
};
use tokio::io::{AsyncBufReadExt, BufReader};

fn pid_exists(pid: u32) -> bool {
    let raw = i32::try_from(pid).expect("pid fits i32");
    assert!(raw > 1);
    // SAFETY: signal 0 only checks that the process exists.
    let rc = unsafe { libc::kill(raw, 0) };
    rc == 0 || std::io::Error::last_os_error().raw_os_error() != Some(libc::ESRCH)
}

/// For what is not itself tested: long enough for a busy machine, and far below
/// the 600 s that the descendants sleep.
const SOON: Duration = Duration::from_secs(60);

/// Kills a group spawned here if the test ends before `terminate` has.
struct KillGroupGuard(u32);

impl KillGroupGuard {
    /// Call right after `terminate`, before anything can fail: disarms the
    /// guard if the leader is reaped, since the number is free for others then.
    fn settle(&mut self, ended: &std::io::Result<Termination>, child: &SupervisedChild) {
        if ended.is_ok() || child.child.id().is_none() {
            self.0 = 0;
        }
    }
}

impl Drop for KillGroupGuard {
    fn drop(&mut self) {
        if let Ok(raw) = i32::try_from(self.0)
            && raw > 1
        {
            // SAFETY: best-effort test cleanup of a group spawned here while
            // its leader is still unreaped (`raw > 1` so `-raw <= -2`).
            unsafe { libc::kill(-raw, libc::SIGKILL) };
        }
    }
}

/// Kills a descendant if the test fails and it still runs. It isn't this
/// test's to reap, so its pid may be another's by then: that one would have a
/// later start time.
struct KillOnFailure(ProcessIdentity);

impl KillOnFailure {
    /// For a process known to run.
    fn of(pid: u32) -> Self {
        Self(identify(pid).expect("identify").expect("child is alive"))
    }
}

impl Drop for KillOnFailure {
    fn drop(&mut self) {
        if std::thread::panicking()
            && let Ok(Some(live)) = identify(self.0.pid)
            && live.start_time == self.0.start_time
            && let Ok(raw) = i32::try_from(live.pid)
            && raw > 1
        {
            // SAFETY: `raw > 1`, and it is the process that the test started.
            unsafe { libc::kill(raw, libc::SIGKILL) };
        }
    }
}

/// S13: a leader that exits while children remain: `terminate` kills the group before reaping.
#[tokio::test]
async fn s13_leader_exiting_with_children_is_terminated() {
    // The children ignore the polite signals and hold no pipe, so only the
    // group kill can end them.
    let mut command = tokio::process::Command::new("/bin/sh");
    command
        .arg("-c")
        .arg(
            "trap '' HUP TERM INT; \
             sleep 600 >/dev/null 2>&1 & echo $!; \
             sleep 600 >/dev/null 2>&1 & echo $!; \
             exit 5",
        )
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    let mut child = spawn_group(command).expect("spawn_group");
    let leader = child.identity.pid;
    let mut guard = KillGroupGuard(child.identity.pgid);

    let stdout = child.child.stdout.take().expect("stdout");
    let mut lines = BufReader::new(stdout).lines();
    let mut children: Vec<u32> = Vec::new();
    // Ends at the end of file, which the leader's exit brings.
    while let Some(line) = lines.next_line().await.expect("read pids") {
        children.push(line.trim().parse().expect("child pid"));
    }
    assert_eq!(children.len(), 2);

    // The leader has exited on its own and nobody has reaped it: its pid, and
    // with it the group id, are still taken when `terminate` signals.
    let deadline = std::time::Instant::now() + SOON;
    while identify(leader).expect("identify leader").is_some() {
        assert!(std::time::Instant::now() < deadline, "leader didn't exit");
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    assert!(pid_exists(leader), "the leader must still be unreaped");
    let left: Vec<_> = children.iter().map(|pid| KillOnFailure::of(*pid)).collect();
    for child in &left {
        assert_eq!(child.0.pgid, leader);
    }

    let ended = terminate(&mut child, SOON).await;
    guard.settle(&ended, &child);
    let ended = ended.expect("the group is verified empty");
    assert_eq!(ended.exit_code, Some(5));
    assert!(!ended.killed, "the leader exited by itself");
    for pid in children.into_iter().chain([leader]) {
        assert!(!pid_exists(pid), "pid {pid} survived terminate");
    }
}

/// `CancelToken`: `cancel` is seen by every clone; `cancelled` completes.
#[tokio::test]
async fn cancel_token_is_shared_by_clones() {
    let token = CancelToken::default();
    let clone = token.clone();
    let second = clone.clone();
    let unrelated = CancelToken::default();
    assert!(!token.is_cancelled() && !clone.is_cancelled() && !second.is_cancelled());

    let waiter = tokio::spawn({
        let token = token.clone();
        async move { token.cancelled().await }
    });
    tokio::time::sleep(Duration::from_millis(20)).await;
    assert!(!waiter.is_finished(), "nothing was cancelled yet");

    // Cancelled through a clone, seen by all of them.
    clone.cancel();
    assert!(token.is_cancelled() && clone.is_cancelled() && second.is_cancelled());
    tokio::time::timeout(SOON, waiter)
        .await
        .expect("a waiter wakes")
        .expect("waiter");
    tokio::time::timeout(SOON, second.cancelled())
        .await
        .expect("already cancelled");
    assert!(!unrelated.is_cancelled());
}

/// A timed-out or dropped `wait_group_exited` stops its scan promptly so
/// runtime shutdown does not stall, and leaves the leader unreaped for
/// `terminate` / `terminate_blocking`.
#[test]
fn wait_group_exited_timeout_cancels_cleanly_without_stalling_runtime() {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(1)
        .enable_all()
        .build()
        .expect("runtime");

    let (mut child, descendant, mut guard) = runtime.block_on(async {
        let mut command = tokio::process::Command::new("/bin/sh");
        command
            .arg("-c")
            .arg("trap '' TERM; sleep 600 >/dev/null 2>&1 & echo $!; exit 4")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        let mut child = spawn_group(command).expect("spawn_group");
        let guard = KillGroupGuard(child.identity.pgid);
        let stdout = child.child.stdout.take().expect("stdout");
        let mut lines = BufReader::new(stdout).lines();
        let descendant: u32 = lines
            .next_line()
            .await
            .expect("read pid")
            .expect("pid line")
            .trim()
            .parse()
            .expect("parse pid");

        let exit = tokio::time::timeout(SOON, wait_exited(&child))
            .await
            .expect("leader exits")
            .expect("wait_exited");
        assert_eq!(exit.exit_code, Some(4));

        // First: timed-out wait leaves the leader unreaped and descendant alive.
        let timed_out =
            tokio::time::timeout(Duration::from_millis(50), wait_group_exited(&child)).await;
        assert!(timed_out.is_err(), "descendant is still alive");
        assert!(pid_exists(child.identity.pid), "leader must stay unreaped");
        assert!(pid_exists(descendant), "descendant must still be alive");

        // Second: start another wait and drop it right before runtime shutdown.
        let wait = wait_group_exited(&child);
        let timed_out = tokio::time::timeout(Duration::from_millis(20), wait).await;
        assert!(timed_out.is_err(), "descendant is still alive");

        (child, descendant, guard)
    });

    // Shutting the runtime down waits for blocking threads; a cancelled scan
    // must finish instead of going on for as long as the descendant lives.
    let shutdown_started = std::time::Instant::now();
    runtime.shutdown_timeout(SOON);
    assert!(
        shutdown_started.elapsed() < SOON,
        "runtime teardown stalled: {:?}",
        shutdown_started.elapsed()
    );

    let leader = child.identity.pid;
    let _left = KillOnFailure::of(descendant);
    let ended = terminate_blocking(&mut child, Duration::ZERO);
    guard.settle(&ended, &child);
    let ended = ended.expect("terminate_blocking");
    assert_eq!(ended.exit_code, Some(4));
    assert!(!ended.killed);
    assert!(!pid_exists(leader), "leader survived");
    assert!(!pid_exists(descendant), "descendant survived");
}
