use std::io::BufRead;
use std::path::PathBuf;
use std::process::Stdio;
use std::time::Duration;

use atrium_host::supervise::{
    LeaderExit, ProcessIdentity, SupervisedChild, Termination, identify, kill_recorded,
    request_stop, spawn_group, spawn_recorded, terminate, terminate_blocking, wait_exited,
    wait_group_exited,
};
use atrium_protocol::thread::Cleanup;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::Command;

fn pid_exists(pid: u32) -> bool {
    let Ok(raw) = i32::try_from(pid) else {
        return false;
    };
    if raw <= 0 {
        return false;
    }
    // SAFETY: Signal 0 performs an existence/permission check without sending
    // any signal.
    let rc = unsafe { libc::kill(raw, 0) };
    if rc == 0 {
        return true;
    }
    std::io::Error::last_os_error().raw_os_error() != Some(libc::ESRCH)
}

/// For what is not itself tested: long enough for a busy machine, and far below
/// what a process that must be killed would live.
const SOON: Duration = Duration::from_secs(60);

struct KillGroupGuard(u32);

impl KillGroupGuard {
    /// Disarm the guard once the group is empty, so `Drop` never signals a
    /// recycled group.
    fn disarm(&mut self) {
        self.0 = 0;
    }

    /// Call right after `terminate`, before anything can fail: disarms the
    /// guard if the leader is reaped, also when `terminate` failed later.
    fn settle(&mut self, ended: &std::io::Result<Termination>, sup: &SupervisedChild) {
        if ended.is_ok() || sup.child.id().is_none() {
            self.disarm();
        }
    }
}

impl Drop for KillGroupGuard {
    fn drop(&mut self) {
        if let Ok(raw) = i32::try_from(self.0)
            && raw > 1
        {
            // SAFETY: Best-effort test cleanup of a process group this test
            // created (`raw > 1`, so `-raw <= -2`).
            unsafe {
                libc::kill(-raw, libc::SIGKILL);
            }
        }
    }
}

struct KillPidGuard(u32);

impl KillPidGuard {
    /// Disarm the guard once the test has reaped the child, so `Drop` never
    /// signals a recycled pid.
    fn disarm(&mut self) {
        self.0 = 0;
    }
}

impl Drop for KillPidGuard {
    fn drop(&mut self) {
        if let Ok(raw) = i32::try_from(self.0)
            && raw > 1
        {
            // SAFETY: Best-effort test cleanup of a process this test spawned.
            unsafe {
                libc::kill(raw, libc::SIGKILL);
            }
        }
    }
}

/// Kills the process that `recorded` describes, if it is still that one. Only
/// the start time is compared: a later process with the same pid has a later
/// one, while the group and the executable of the same process can change.
fn kill_same(recorded: &ProcessIdentity) {
    if let Ok(Some(live)) = identify(recorded.pid)
        && live.start_time == recorded.start_time
    {
        drop(KillPidGuard(recorded.pid));
    }
}

/// Kills a descendant if the test fails, with [`kill_same`]: it isn't this
/// test's to reap, so it may be gone, and its pid another's.
struct KillOnFailure(ProcessIdentity);

impl KillOnFailure {
    /// For a process known to run.
    fn of(pid: u32) -> Self {
        Self(identify(pid).unwrap().expect("the process runs"))
    }
}

impl Drop for KillOnFailure {
    fn drop(&mut self) {
        if std::thread::panicking() {
            kill_same(&self.0);
        }
    }
}

#[tokio::test]
async fn child_spawning_grandchildren_is_fully_gone_after_terminate() {
    let mut cmd = Command::new("/bin/sh");
    cmd.arg("-c")
        .arg(
            "sh -c 'sleep 300 & echo $!; wait' & \
             mid=$!; \
             echo $mid; \
             wait",
        )
        .stdout(Stdio::piped())
        .stderr(Stdio::null());

    let mut sup = spawn_group(cmd).expect("spawn_group");
    let leader_pid = sup.identity.pid;
    assert_eq!(sup.identity.pgid, leader_pid);
    let mut guard = KillGroupGuard(sup.identity.pgid);

    let stdout = sup.child.stdout.take().expect("stdout");
    let mut lines = BufReader::new(stdout).lines();
    let line1 = lines.next_line().await.unwrap().expect("pid line 1");
    let line2 = lines.next_line().await.unwrap().expect("pid line 2");
    let pid_a: u32 = line1.trim().parse().expect("parse pid_a");
    let pid_b: u32 = line2.trim().parse().expect("parse pid_b");

    // Confirm leader, child shell, and grandchild sleep are all alive in the group.
    for pid in [leader_pid, pid_a, pid_b] {
        assert!(
            pid_exists(pid),
            "expected pid {pid} to be alive before terminate"
        );
        let id = identify(pid).unwrap().expect("running process identity");
        assert_eq!(id.pgid, sup.identity.pgid);
    }

    let _left = [pid_a, pid_b].map(KillOnFailure::of);

    let ended = terminate(&mut sup, Duration::from_millis(80)).await;
    guard.settle(&ended, &sup);
    let term = ended.expect("terminate");
    assert!(term.killed, "group should have been killed after grace");
    assert_eq!(term.exit_code, None);

    for pid in [leader_pid, pid_a, pid_b] {
        assert!(
            !pid_exists(pid),
            "pid {pid} must be completely gone (ESRCH) after terminate"
        );
        assert_eq!(identify(pid).unwrap(), None);
    }
}

#[tokio::test]
async fn leader_exiting_early_still_has_descendants_killed() {
    let mut cmd = Command::new("/bin/sh");
    cmd.arg("-c")
        .arg(
            "sleep 300 >/dev/null 2>&1 </dev/null & \
             d1=$!; \
             (sleep 300 >/dev/null 2>&1 </dev/null & echo $!) ; \
             echo $d1; \
             exit 7",
        )
        .stdout(Stdio::piped())
        .stderr(Stdio::null());

    let mut sup = spawn_group(cmd).expect("spawn_group");
    let mut guard = KillGroupGuard(sup.identity.pgid);

    let stdout = sup.child.stdout.take().expect("stdout");
    let mut lines = BufReader::new(stdout).lines();
    let grandchild_pid: u32 = lines
        .next_line()
        .await
        .unwrap()
        .expect("grandchild line")
        .trim()
        .parse()
        .expect("grandchild pid");
    let child_pid: u32 = lines
        .next_line()
        .await
        .unwrap()
        .expect("child line")
        .trim()
        .parse()
        .expect("child pid");
    // Wait for EOF on stdout so we know the leader has executed `exit 7`.
    assert!(lines.next_line().await.unwrap().is_none());
    tokio::time::timeout(SOON, wait_exited(&sup))
        .await
        .expect("the leader exits")
        .unwrap();

    assert!(pid_exists(child_pid));
    assert!(pid_exists(grandchild_pid));
    let _left = [child_pid, grandchild_pid].map(KillOnFailure::of);

    let ended = terminate(&mut sup, SOON).await;
    guard.settle(&ended, &sup);
    let term = ended.expect("terminate");
    assert!(!term.killed, "leader exited before grace expired");
    assert_eq!(term.exit_code, Some(7));

    for pid in [sup.identity.pid, child_pid, grandchild_pid] {
        assert!(
            !pid_exists(pid),
            "pid {pid} must be gone after terminate cleans up early-exit leader's group"
        );
        assert_eq!(identify(pid).unwrap(), None);
    }
}

#[tokio::test]
async fn kill_recorded_returns_unverified_for_reused_pid_and_never_kills_it() {
    use std::os::unix::process::CommandExt;

    let mut bystander = std::process::Command::new("sleep")
        .arg("300")
        .process_group(0)
        .spawn()
        .expect("spawn bystander");
    let pid = bystander.id();
    let mut guard = KillPidGuard(pid);

    let real_id = identify(pid).unwrap().expect("bystander alive");

    // Simulate PID reuse by a different executable.
    let wrong_exe = ProcessIdentity {
        executable: PathBuf::from("/usr/bin/true"),
        ..real_id.clone()
    };
    assert_eq!(kill_recorded(&wrong_exe), Cleanup::Unverified);
    assert!(
        pid_exists(pid),
        "bystander with different exe must never be killed"
    );
    assert_eq!(identify(pid).unwrap().as_ref(), Some(&real_id));

    // Simulate PID reuse by the same executable with a different start_time.
    let wrong_start = ProcessIdentity {
        start_time: real_id.start_time.wrapping_sub(1),
        ..real_id.clone()
    };
    assert_eq!(kill_recorded(&wrong_start), Cleanup::Unverified);
    assert!(
        pid_exists(pid),
        "bystander with different start_time must never be killed"
    );

    // Guard against degenerate PIDs 0 and 1.
    assert_eq!(
        kill_recorded(&ProcessIdentity {
            pid: 1,
            pgid: 1,
            start_time: 0,
            executable: PathBuf::from("/sbin/launchd"),
        }),
        Cleanup::Unverified
    );

    let _ = bystander.kill();
    let _ = bystander.wait();
    guard.disarm();
}

#[tokio::test]
async fn gone_leader_with_live_descendant_in_group_is_not_verified() {
    use std::os::unix::process::CommandExt;

    let mut leader_cmd = Command::new("/bin/sh");
    leader_cmd
        .arg("-c")
        .arg("read _")
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null());

    let mut sup = spawn_group(leader_cmd).expect("spawn_group");
    let recorded = sup.identity.clone();
    let mut guard = KillGroupGuard(recorded.pgid);

    // Spawn the group member directly as this test's child in `recorded.pgid`
    // while the leader is still alive, so this test can reap it explicitly
    // without relying on PID 1 reap latency.
    let raw_pgid = i32::try_from(recorded.pgid).expect("pgid fits i32");
    let mut descendant = std::process::Command::new("sleep")
        .arg("300")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .process_group(raw_pgid)
        .spawn()
        .expect("spawn descendant");
    let descendant_pid = descendant.id();
    let mut desc_guard = KillPidGuard(descendant_pid);

    // Release and reap ONLY the leader (simulating an exited leader reaped by
    // init after a daemon crash while a tool descendant remains in `recorded.pgid`).
    let mut leader_stdin = sup.child.stdin.take().expect("leader stdin");
    leader_stdin
        .write_all(b"bye\n")
        .await
        .expect("write leader release");
    leader_stdin.flush().await.expect("flush leader release");
    drop(leader_stdin);
    let status = sup.child.wait().await.expect("reap leader");
    assert!(status.success());

    assert_eq!(identify(recorded.pid).unwrap(), None, "leader must be gone");
    let desc_id = identify(descendant_pid)
        .unwrap()
        .expect("descendant must still be alive");
    assert_eq!(desc_id.pgid, recorded.pgid);

    // Must return Unverified and MUST NOT kill the remaining process in `pgid`.
    assert_eq!(kill_recorded(&recorded), Cleanup::Unverified);
    assert!(
        pid_exists(descendant_pid),
        "kill_recorded must not kill unverified group members when leader is gone"
    );

    // Once the descendant is killed and reaped, the group is empty, so recovery
    // is Verified.
    let _ = descendant.kill();
    let _ = descendant.wait();
    desc_guard.disarm();
    guard.disarm();
    assert!(!pid_exists(descendant_pid));
    assert_eq!(kill_recorded(&recorded), Cleanup::Verified);
}

/// Matches `GROUP_DRAIN_TIMEOUT` in `src/supervise.rs`.
const GROUP_DRAIN_TIMEOUT: Duration = Duration::from_secs(2);

/// Spawns a `/bin/sh` group leader that blocks on `read _`, joins a lightweight
/// `/bin/sh` member directly into `recorded.pgid` as this test's own child,
/// then releases and reaps the leader so only the member remains in
/// `recorded.pgid`.
///
/// Making this test the member's parent and reaper removes any dependence on
/// PID 1 (`launchd`/`init`) reaping the member within `GROUP_DRAIN_TIMEOUT`
/// (and works in Linux containers without `--init`).
///
/// The member executes `read a && echo "$a" && read b`:
/// - A `"ready\n"` round-trip (bounded by `SOON`) proves the member has
///   finished `exec`/startup and completed one read and write on the pipe
///   before callers start timing drain.
/// - Callers release the member with an explicit `"bye\n"` message rather than
///   EOF, so an inherited write end from a parallel test's `fork` during the
///   macOS non-atomic `Stdio::piped()` CLOEXEC window cannot keep it alive.
async fn spawn_gone_leader_with_holding_member() -> (
    ProcessIdentity,
    std::process::Child,
    std::process::ChildStdin,
    KillGroupGuard,
    KillPidGuard,
) {
    use std::io::Write;
    use std::os::unix::process::CommandExt;

    let mut leader_cmd = Command::new("/bin/sh");
    leader_cmd
        .arg("-c")
        .arg("read _")
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null());

    let mut sup = spawn_group(leader_cmd).expect("spawn_group");
    let recorded = sup.identity.clone();
    let group_guard = KillGroupGuard(recorded.pgid);

    // Spawn the member into `recorded.pgid` while the leader is still alive.
    let raw_pgid = i32::try_from(recorded.pgid).expect("pgid fits i32");
    let mut member = std::process::Command::new("/bin/sh")
        .arg("-c")
        .arg("read a && echo \"$a\" && read b")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .process_group(raw_pgid)
        .spawn()
        .expect("spawn group member");
    let member_pid = member.id();
    let member_guard = KillPidGuard(member_pid);

    // Release and reap ONLY the leader so `identify(recorded.pid)` is `Ok(None)`
    // while the group member remains alive in `recorded.pgid`.
    let mut leader_stdin = sup.child.stdin.take().expect("leader stdin");
    leader_stdin
        .write_all(b"bye\n")
        .await
        .expect("write release to leader stdin");
    leader_stdin.flush().await.expect("flush leader release");
    drop(leader_stdin);
    let status = sup.child.wait().await.expect("reap leader");
    assert!(status.success(), "leader exited with {status:?}");

    assert_eq!(identify(recorded.pid).unwrap(), None, "leader must be gone");

    // Confirm the member has finished exec/startup and completed one read and
    // write on its pipe before returning; it then enters `read b` until the
    // caller writes an explicit release line.
    let mut member_stdin = member.stdin.take().expect("member stdin");
    member_stdin
        .write_all(b"ready\n")
        .expect("write ready probe to member stdin");
    member_stdin.flush().expect("flush ready probe");
    let member_stdout = member.stdout.take().expect("member stdout");
    let (n, ready) = tokio::time::timeout(
        SOON,
        tokio::task::spawn_blocking(move || {
            let mut line = String::new();
            let n = std::io::BufReader::new(member_stdout)
                .read_line(&mut line)
                .expect("read ready from member stdout");
            (n, line)
        }),
    )
    .await
    .expect("timed out waiting for member readiness handshake")
    .expect("member readiness reader task panicked");
    assert!(n > 0, "member exited before echoing ready");
    assert_eq!(ready.trim(), "ready");

    let member_id = identify(member_pid)
        .unwrap()
        .expect("member must still be alive");
    assert_eq!(member_id.pgid, recorded.pgid);

    (recorded, member, member_stdin, group_guard, member_guard)
}

#[tokio::test]
async fn kill_recorded_returns_verified_when_gone_leader_group_drains_within_timeout() {
    use std::io::Write;

    let trying = std::time::Instant::now();
    loop {
        let (recorded, mut member, mut member_stdin, mut group_guard, mut member_guard) =
            spawn_gone_leader_with_holding_member().await;
        let member_pid = member.id();

        // 50 ms is well above the 2 ms drain poll interval, so `kill_recorded`
        // must enter its polling loop while leaving ~1.95 s of margin inside
        // `GROUP_DRAIN_TIMEOUT`. The releaser thread releases the member with an
        // explicit message and reaps it directly (no PID 1 reap hop). The guards
        // go with it: the group is empty once the member is reaped.
        let releaser = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(50));
            member_stdin
                .write_all(b"bye\n")
                .expect("write release to member stdin");
            member_stdin.flush().expect("flush member release");
            drop(member_stdin);
            let status = member.wait().expect("reap member");
            member_guard.disarm();
            group_guard.disarm();
            assert!(status.success(), "member exited with {status:?}");
        });
        let started = std::time::Instant::now();
        let cleanup = kill_recorded(&recorded);
        let elapsed = started.elapsed();
        releaser.join().expect("releaser");
        assert!(!pid_exists(member_pid));
        assert!(!group_exists(recorded.pgid));

        // `Unverified` after the whole drain timeout: the machine was too slow
        // for the member to be gone by then. Sooner, or every time: a defect.
        if cleanup == Cleanup::Unverified
            && elapsed >= GROUP_DRAIN_TIMEOUT
            && trying.elapsed() < SOON
        {
            continue;
        }
        assert_eq!(cleanup, Cleanup::Verified, "after {elapsed:?}");
        return;
    }
}

#[tokio::test]
async fn kill_recorded_returns_unverified_and_leaves_member_alive_when_drain_times_out() {
    use std::io::Write;

    let (recorded, mut member, mut member_stdin, mut group_guard, mut member_guard) =
        spawn_gone_leader_with_holding_member().await;
    let member_pid = member.id();

    // On its own thread: the member lives until this test releases it, so a
    // drain without a limit would never return.
    let started = std::time::Instant::now();
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(kill_recorded(&recorded));
    });
    let cleanup = rx
        .recv_timeout(GROUP_DRAIN_TIMEOUT + SOON)
        .expect("kill_recorded gives up after its drain timeout");
    let elapsed = started.elapsed();

    assert_eq!(cleanup, Cleanup::Unverified);
    assert!(
        elapsed >= GROUP_DRAIN_TIMEOUT,
        "expected drain timeout >= 2s, took {elapsed:?}"
    );
    assert!(
        pid_exists(member_pid),
        "group member outliving timeout must still be alive (nothing killed)"
    );
    assert!(
        identify(member_pid).unwrap().is_some(),
        "group member identity must still be inspectable (alive, not killed)"
    );

    let _ = member_stdin.write_all(b"bye\n");
    let _ = member_stdin.flush();
    drop(member_stdin);
    let status = member.wait().expect("reap member");
    member_guard.disarm();
    group_guard.disarm();
    assert!(status.success(), "member exited with {status:?}");
    assert!(!pid_exists(member_pid));
}

#[tokio::test]
async fn kill_recorded_treats_unreaped_zombie_member_as_unverified_until_reaped() {
    use std::io::Write;

    let (recorded, mut member, mut member_stdin, mut group_guard, mut member_guard) =
        spawn_gone_leader_with_holding_member().await;
    let member_pid = member.id();

    // Let the member exit, but do not reap it yet so it remains an unreaped
    // zombie in `recorded.pgid` (returning `EPERM` on macOS and `0` on Linux
    // for `kill(-pgid, 0)`).
    member_stdin
        .write_all(b"bye\n")
        .expect("write release to member stdin");
    member_stdin.flush().expect("flush member release");
    drop(member_stdin);

    let deadline = std::time::Instant::now() + SOON;
    while !exited_unreaped(member_pid) {
        assert!(
            std::time::Instant::now() < deadline,
            "member {member_pid} never became a waitable zombie"
        );
        tokio::time::sleep(Duration::from_millis(1)).await;
    }
    assert!(
        group_exists(recorded.pgid),
        "unreaped zombie member must keep process group non-empty"
    );

    // An unreaped zombie member keeps `group_is_empty` false, so recovery must
    // fail safe with `Unverified`.
    assert_eq!(kill_recorded(&recorded), Cleanup::Unverified);

    // Once this test reaps the zombie, the group is empty (`ESRCH`) and a
    // second `kill_recorded` call returns `Verified`.
    let status = member.wait().expect("reap zombie member");
    member_guard.disarm();
    group_guard.disarm();
    assert!(status.success(), "member exited with {status:?}");
    assert!(!pid_exists(member_pid));
    assert!(!group_exists(recorded.pgid));

    assert_eq!(kill_recorded(&recorded), Cleanup::Verified);
}

#[test]
fn kill_recorded_kills_matching_live_orphan_group() {
    use std::os::unix::process::CommandExt;

    if std::env::var_os("ATRIUM_SUPERVISE_ORPHAN_HELPER").is_some() {
        let mut child = std::process::Command::new("sleep")
            .arg("300")
            .spawn()
            .expect("orphan helper spawn sleep");
        println!("READY:{} {}", std::process::id(), child.id());
        let _ = std::io::Write::flush(&mut std::io::stdout());
        let _ = child.wait();
        return;
    }

    let mut launcher = std::process::Command::new(std::env::current_exe().unwrap())
        .arg("--exact")
        .arg("kill_recorded_kills_matching_live_orphan_group")
        .arg("--nocapture")
        .arg("--quiet")
        .env("ATRIUM_SUPERVISE_ORPHAN_HELPER", "1")
        .stdout(Stdio::piped())
        .process_group(0)
        .spawn()
        .expect("spawn orphan group leader");
    let mut launcher_guard = KillPidGuard(launcher.id());

    let mut reader = std::io::BufReader::new(launcher.stdout.take().expect("stdout"));
    let (leader_pid, child_pid): (u32, u32) = loop {
        let mut line = String::new();
        let n = reader.read_line(&mut line).expect("read helper stdout");
        assert!(n > 0, "orphan helper exited before READY");
        if let Some(rest) = line.trim().strip_prefix("READY:") {
            let mut parts = rest.split_whitespace();
            break (
                parts.next().unwrap().parse().unwrap(),
                parts.next().unwrap().parse().unwrap(),
            );
        }
    };
    let mut group_guard = KillGroupGuard(leader_pid);

    let recorded = identify(leader_pid).unwrap().expect("orphan leader alive");
    assert_eq!(recorded.pgid, leader_pid);
    let child = identify(child_pid).unwrap().expect("its child alive");

    // The launcher plays the role of init: it reaps the killed leader while
    // `kill_recorded` waits for the group to drain (an unreaped zombie keeps
    // the group alive, so `kill_recorded` would rightly say `Unverified`).
    let reaper = std::thread::spawn(move || {
        let _ = launcher.wait();
        launcher_guard.disarm();
        group_guard.disarm();
    });
    let cleanup = kill_recorded(&recorded);
    let left = [leader_pid, child_pid].map(pid_exists);
    // If they are left, end them, or the reaper waits for the leader's 300 s.
    kill_same(&recorded);
    kill_same(&child);
    let _ = reaper.join();
    assert_eq!(cleanup, Cleanup::Verified);
    // `Verified` means that the group is empty, so the child is gone too.
    assert_eq!(left, [false, false], "the leader and its child are gone");
}

#[tokio::test]
async fn fast_exiting_process_records_identity_and_terminates_cleanly() {
    // The window in which a child is exiting (no executable to read yet) is
    // narrow, so the spawn is repeated to hit it often. Whichever way each
    // spawn lands (a real executable read, or the resolved path of a child
    // that is already gone), it must record a usable identity.
    for round in 0..200 {
        let mut cmd = Command::new("/bin/sh");
        cmd.arg("-c").arg("exit 0");
        let mut sup =
            spawn_group(cmd).unwrap_or_else(|e| panic!("spawn_group, round {round}: {e}"));
        assert_eq!(sup.identity.pgid, sup.identity.pid, "round {round}");
        assert!(
            sup.identity.executable.is_absolute(),
            "round {round}: {:?}",
            sup.identity.executable
        );
        // It returns as soon as the leader has exited.
        let term = terminate(&mut sup, SOON)
            .await
            .unwrap_or_else(|e| panic!("terminate, round {round}: {e}"));
        assert_eq!(term.exit_code, Some(0), "round {round}");
        assert!(!term.killed, "round {round}");
    }
}

#[test]
fn kill_recorded_never_signals_the_callers_own_process_group() {
    // The identity of this very test process: its pgid is the runner's own
    // group, which must never be signalled.
    let me = identify(std::process::id()).unwrap().expect("own identity");
    assert_eq!(kill_recorded(&me), Cleanup::Unverified);
    // Still alive to assert this.
}

#[test]
fn terminate_blocking_kills_group_with_grandchild_while_spawning_runtime_is_blocked() {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("current_thread runtime");

    let (sup, guard, pid_a, pid_b) = rt.block_on(async {
        let mut cmd = Command::new("/bin/sh");
        cmd.arg("-c")
            .arg(
                "sh -c 'sleep 300 & echo $!; wait' & \
                 mid=$!; \
                 echo $mid; \
                 wait",
            )
            .stdout(Stdio::piped())
            .stderr(Stdio::null());

        let mut sup = spawn_group(cmd).expect("spawn_group");
        let guard = KillGroupGuard(sup.identity.pgid);
        let stdout = sup.child.stdout.take().expect("stdout");
        let mut lines = BufReader::new(stdout).lines();
        let pid_a: u32 = lines
            .next_line()
            .await
            .unwrap()
            .expect("pid line 1")
            .trim()
            .parse()
            .expect("parse pid_a");
        let pid_b: u32 = lines
            .next_line()
            .await
            .unwrap()
            .expect("pid line 2")
            .trim()
            .parse()
            .expect("parse pid_b");
        (sup, guard, pid_a, pid_b)
    });

    let leader_pid = sup.identity.pid;
    for pid in [leader_pid, pid_a, pid_b] {
        assert!(pid_exists(pid), "expected pid {pid} alive before terminate");
    }
    let _left = [pid_a, pid_b].map(KillOnFailure::of);

    // Keep the spawning `current_thread` runtime alive and blocked in `join()`
    // while another thread terminates and reaps the child without a runtime.
    let term = std::thread::spawn(move || {
        // In this order, so that the guard is dropped before the child.
        let mut sup = sup;
        let mut guard = guard;
        let ended = terminate_blocking(&mut sup, Duration::ZERO);
        guard.settle(&ended, &sup);
        let term = ended.expect("terminate_blocking");
        assert!(
            sup.child.id().is_none(),
            "tokio Child must record the leader as reaped"
        );
        drop(sup);
        term
    })
    .join()
    .expect("terminate thread");

    assert!(term.killed);
    assert_eq!(term.exit_code, None);
    for pid in [leader_pid, pid_a, pid_b] {
        assert!(
            !pid_exists(pid),
            "pid {pid} must be gone after terminate_blocking"
        );
        assert_eq!(identify(pid).unwrap(), None);
    }
}

#[test]
fn terminate_blocking_after_spawning_runtime_dropped_handles_early_exit_leader() {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("current_thread runtime");

    let (mut sup, mut guard, grandchild_pid) = rt.block_on(async {
        let mut cmd = Command::new("/bin/sh");
        cmd.arg("-c")
            .arg("sleep 300 >/dev/null 2>&1 </dev/null & echo $!; exit 7")
            .stdout(Stdio::piped())
            .stderr(Stdio::null());

        let mut sup = spawn_group(cmd).expect("spawn_group");
        let guard = KillGroupGuard(sup.identity.pgid);
        let stdout = sup.child.stdout.take().expect("stdout");
        let mut lines = BufReader::new(stdout).lines();
        let grandchild_pid: u32 = lines
            .next_line()
            .await
            .unwrap()
            .expect("grandchild pid line")
            .trim()
            .parse()
            .expect("parse grandchild_pid");
        assert!(lines.next_line().await.unwrap().is_none());
        (sup, guard, grandchild_pid)
    });
    drop(rt);

    let leader_pid = sup.identity.pid;
    assert!(pid_exists(grandchild_pid));
    let _left = KillOnFailure::of(grandchild_pid);

    let ended = terminate_blocking(&mut sup, SOON);
    guard.settle(&ended, &sup);
    let term = ended.expect("terminate_blocking");
    assert!(!term.killed, "leader exited before grace expired");
    assert_eq!(term.exit_code, Some(7));
    assert!(sup.child.id().is_none());
    drop(sup);

    for pid in [leader_pid, grandchild_pid] {
        assert!(
            !pid_exists(pid),
            "pid {pid} must be gone after terminate_blocking"
        );
        assert_eq!(identify(pid).unwrap(), None);
    }
}

/// A process whose main thread has exited while a worker thread still runs:
/// `/proc/<pid>/stat` shows the thread-group leader as `Z`, the process lives.
#[cfg(target_os = "linux")]
mod leader_exited {
    use std::io::BufRead;
    use std::os::unix::process::CommandExt;
    use std::path::{Path, PathBuf};
    use std::process::{Command, Stdio};
    use std::time::Duration;

    use atrium_host::supervise::{ProcessIdentity, identify, kill_recorded};
    use atrium_protocol::thread::Cleanup;

    use super::{KillGroupGuard, SOON, kill_same, pid_exists};

    struct Dir(PathBuf);

    impl Dir {
        fn new() -> Self {
            let nanos = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos();
            let dir = std::env::temp_dir().join(format!(
                "atrium-leader-exited-{}-{nanos}",
                std::process::id()
            ));
            std::fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }
    }

    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    // `exit(2)` (not `exit_group`) ends only the calling thread; `pthread_exit`
    // would unwind through Rust's `main` and abort the process.
    const HELPER: &str = r#"
use std::io::Write;

unsafe extern "C" {
    fn syscall(number: i64, ...) -> i64;
}

#[cfg(target_arch = "x86_64")]
const SYS_EXIT: i64 = 60;
#[cfg(target_arch = "aarch64")]
const SYS_EXIT: i64 = 93;

fn main() {
    std::thread::spawn(|| std::thread::sleep(std::time::Duration::from_secs(600)));
    println!("READY {}", std::process::id());
    std::io::stdout().flush().unwrap();
    std::thread::sleep(std::time::Duration::from_millis(100));
    // SAFETY: `exit(2)` ends the calling (main) thread only; the worker
    // thread keeps the process alive.
    unsafe { syscall(SYS_EXIT, 0i64) };
}
"#;

    fn compile_helper(dir: &Path) -> PathBuf {
        let src = dir.join("leader_exits.rs");
        let bin = dir.join("leader_exits");
        std::fs::write(&src, HELPER).expect("write helper source");
        let rustc = std::env::var_os("RUSTC").unwrap_or_else(|| "rustc".into());
        let status = Command::new(rustc)
            .arg("--edition=2024")
            .arg(&src)
            .arg("-o")
            .arg(&bin)
            .status()
            .expect("invoke rustc");
        assert!(status.success(), "rustc failed compiling the helper");
        bin
    }

    /// The state letter of `/proc/<pid>/stat`.
    fn state_of(pid: u32) -> Option<char> {
        let text = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
        text[text.rfind(')')? + 1..].trim_start().chars().next()
    }

    #[test]
    fn a_process_whose_main_thread_exited_is_still_identified_and_killed() {
        let dir = Dir::new();
        let helper = compile_helper(&dir.0);
        let mut child = Command::new(&helper)
            .stdout(Stdio::piped())
            .process_group(0)
            .spawn()
            .expect("spawn helper");
        let pid = child.id();
        let mut group = KillGroupGuard(pid);
        let mut line = String::new();
        std::io::BufReader::new(child.stdout.take().expect("stdout"))
            .read_line(&mut line)
            .expect("READY line");
        assert!(line.starts_with("READY"), "got {line:?}");

        // Wait for the main thread to be gone: the leader shows `Z` while the
        // process (its worker thread) is alive.
        let deadline = std::time::Instant::now() + SOON;
        while state_of(pid) != Some('Z') {
            assert!(
                std::time::Instant::now() < deadline,
                "the leader never showed Z"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
        // The process itself is alive: its worker thread is still there.
        let threads = std::fs::read_dir(format!("/proc/{pid}/task"))
            .expect("the process has a task folder")
            .count();
        assert!(
            threads >= 2,
            "expected the leader and a worker, got {threads}"
        );
        let expected = std::fs::canonicalize(&helper).unwrap();
        let identity: Option<ProcessIdentity> = identify(pid).unwrap();
        let identity = identity.expect("the process is alive: it has an identity");
        assert_eq!(identity.pid, pid);
        assert_eq!(identity.pgid, pid);
        assert_eq!(identity.executable, expected);

        // The identity matches, so recovery kills the group; the parent
        // (this test) plays init and reaps once the process is gone.
        let reaper = std::thread::spawn(move || {
            let _ = child.wait();
            group.disarm();
        });
        let cleanup = kill_recorded(&identity);
        let left = pid_exists(pid);
        // If it is left, end it, or the reaper waits for its 600 s.
        kill_same(&identity);
        let _ = reaper.join();
        assert_eq!(cleanup, Cleanup::Verified);
        assert!(!left, "the process is gone");
    }
}

// ---- M1-07c (N8): a leader that leaves its group, SIGTERM-ignoring leaders,
// and a group that holds only the zombie leader.

/// `kill(-pgid, 0)`: `true` while the group has any member (a zombie counts).
fn group_exists(pgid: u32) -> bool {
    let Ok(raw) = i32::try_from(pgid) else {
        return false;
    };
    if raw <= 1 {
        return false;
    }
    // SAFETY: Signal 0 only checks existence and permission; `raw > 1`, so
    // `-raw <= -2` never addresses every process or the caller's group 0.
    let rc = unsafe { libc::kill(-raw, 0) };
    rc == 0 || std::io::Error::last_os_error().raw_os_error() != Some(libc::ESRCH)
}

const LEAVE_GROUP_HELPER_ENV: &str = "ATRIUM_SUPERVISE_LEAVE_GROUP_HELPER";

/// In helper mode (the env var set), this test binary is the provider leader:
/// it waits for one byte on stdin, moves itself out of the group `spawn_group`
/// gave it, prints `LEFT <pgid>` and sleeps. A process-group leader can't
/// `setsid` (`EPERM`) and `setpgid(0, 0)` would keep it in its own group, so it
/// joins a new group made by a short-lived child of its own, which it then
/// kills and reaps. Without the env var this test does nothing.
///
/// The byte is the start signal. The test sends it only after `spawn_group`
/// has returned, that is, after `spawn_group` has checked that the child leads
/// its own group. Without it, a helper that left its group before that check
/// ran (likely under load) made `spawn_group` rightly refuse it (N19).
#[test]
fn helper_leader_leaves_its_group() {
    use std::os::unix::process::CommandExt;

    if std::env::var_os(LEAVE_GROUP_HELPER_ENV).is_none() {
        return;
    }
    // Block until the test says `spawn_group` is done with this process. EOF
    // (the test died without sending the byte) is a failure, not a go.
    let mut start = [0u8; 1];
    std::io::Read::read_exact(&mut std::io::stdin().lock(), &mut start)
        .expect("helper: read the start byte from stdin");
    let mut kid = std::process::Command::new("sleep")
        .arg("300")
        .process_group(0)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("helper: spawn group maker");
    let new_pgid = i32::try_from(kid.id()).expect("helper: pid fits i32");
    // SAFETY: `setpgid` has no memory-safety preconditions. It moves only
    // this process into `new_pgid`, the group of its own live child in the
    // same session.
    let rc = unsafe { libc::setpgid(0, new_pgid) };
    assert_eq!(
        rc,
        0,
        "helper: setpgid: {}",
        std::io::Error::last_os_error()
    );
    let _ = kid.kill();
    let _ = kid.wait();
    println!("LEFT {new_pgid}");
    let _ = std::io::Write::flush(&mut std::io::stdout());
    // Backstop only: the parent test kills this process long before. It must
    // outlast `SOON`, or a `terminate` that waits for it would pass.
    std::thread::sleep(5 * SOON);
}

fn leave_group_command() -> Command {
    let mut cmd = Command::new(std::env::current_exe().expect("current_exe"));
    cmd.arg("--exact")
        .arg("helper_leader_leaves_its_group")
        .arg("--nocapture")
        .arg("--quiet")
        .env(LEAVE_GROUP_HELPER_ENV, "1")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    cmd
}

/// How long the old group may take to disappear after the leader left it.
/// XNU frees the old process group after the leader's `setpgid` returns, so
/// `kill(-old_pgid, 0)` can still find it for a moment (N19).
const OLD_GROUP_GONE_TIMEOUT: Duration = SOON;
const OLD_GROUP_GONE_POLL: Duration = Duration::from_millis(10);

/// Call only after `spawn_group` returned. Sends the helper its start byte,
/// reads stdout up to `LEFT <pgid>`, checks the leader really moved, and waits
/// (bounded) for the old group to be gone.
async fn wait_until_left(sup: &mut atrium_host::supervise::SupervisedChild) -> u32 {
    let mut stdin = sup.child.stdin.take().expect("helper stdin");
    stdin
        .write_all(b"g")
        .await
        .expect("write the start byte to the helper");
    stdin.flush().await.expect("flush the start byte");
    drop(stdin);
    let stdout = sup.child.stdout.take().expect("stdout");
    let mut lines = BufReader::new(stdout).lines();
    let new_pgid: u32 = loop {
        let line = lines
            .next_line()
            .await
            .unwrap()
            .expect("helper exited before LEFT");
        if let Some(rest) = line.trim().strip_prefix("LEFT ") {
            break rest.parse().expect("parse new pgid");
        }
    };
    let old_pgid = sup.identity.pgid;
    assert_ne!(new_pgid, old_pgid);
    let live = identify(sup.identity.pid)
        .unwrap()
        .expect("leader alive after leaving");
    assert_eq!(live.pgid, new_pgid, "the leader must be in its new group");
    let deadline = std::time::Instant::now() + OLD_GROUP_GONE_TIMEOUT;
    while group_exists(old_pgid) {
        assert!(
            std::time::Instant::now() < deadline,
            "the old group {old_pgid} still had a member {OLD_GROUP_GONE_TIMEOUT:?} after \
             the leader {} moved to group {new_pgid}",
            sup.identity.pid
        );
        tokio::time::sleep(OLD_GROUP_GONE_POLL).await;
    }
    new_pgid
}

#[tokio::test]
async fn terminate_kills_a_leader_that_left_its_group() {
    let mut sup = spawn_group(leave_group_command()).expect("spawn_group");
    let (leader_pid, old_pgid) = (sup.identity.pid, sup.identity.pgid);
    let new_pgid = wait_until_left(&mut sup).await;

    // Bounded: on code that never signals the leader by pid, this times out
    // (and dropping `sup` then kills the leader through `kill_on_drop`).
    let term = tokio::time::timeout(SOON, terminate(&mut sup, Duration::ZERO))
        .await
        .expect("terminate must not wait for a leader outside its group")
        .expect("terminate");
    assert!(term.killed);
    assert_eq!(term.exit_code, None);
    assert!(!pid_exists(leader_pid), "the leader must be gone");
    assert!(!group_exists(old_pgid), "the old group must be gone");
    assert!(
        !group_exists(new_pgid),
        "the leader's new group must be gone"
    );
}

/// `terminate_blocking` on a thread of its own, bounded by [`SOON`], and
/// whether tokio's `Child` then counts the leader as reaped.
fn terminate_blocking_soon(
    mut sup: SupervisedChild,
    grace: Duration,
) -> (std::io::Result<Termination>, bool) {
    let leader = sup.identity.clone();
    let (tx, rx) = std::sync::mpsc::channel();
    let worker = std::thread::spawn(move || {
        let term = terminate_blocking(&mut sup, grace);
        let reaped = sup.child.id().is_none();
        let _ = tx.send((term, reaped));
    });
    let Ok(ended) = rx.recv_timeout(SOON) else {
        // The worker waits for the leader: end it, unless the worker reaped it
        // just now. Then fail.
        kill_same(&leader);
        let _ = worker.join();
        panic!("terminate_blocking waited for a leader that it should have killed");
    };
    worker.join().expect("terminate thread");
    ended
}

#[test]
fn terminate_blocking_kills_a_leader_that_left_its_group() {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("current_thread runtime");
    let (sup, new_pgid) = rt.block_on(async {
        let mut sup = spawn_group(leave_group_command()).expect("spawn_group");
        let new_pgid = wait_until_left(&mut sup).await;
        (sup, new_pgid)
    });
    let (leader_pid, old_pgid) = (sup.identity.pid, sup.identity.pgid);

    let (term, reaped) = terminate_blocking_soon(sup, Duration::ZERO);
    let term = term.expect("terminate_blocking");
    assert!(reaped, "tokio Child must record the leader as reaped");
    assert!(term.killed);
    assert_eq!(term.exit_code, None);
    assert!(!pid_exists(leader_pid), "the leader must be gone");
    assert!(!group_exists(old_pgid), "the old group must be gone");
    assert!(
        !group_exists(new_pgid),
        "the leader's new group must be gone"
    );
    drop(rt);
}

/// A leader that ignores `SIGTERM`, with a `sleep` child in its group.
fn ignores_sigterm_command() -> Command {
    let mut cmd = Command::new("/bin/sh");
    cmd.arg("-c")
        .arg("trap '' TERM; echo ready; while :; do sleep 1; done")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    cmd
}

/// Waits for `ready`, then sends the soft stop (`SIGTERM`) to the leader,
/// which this test spawned and nobody has reaped.
async fn ready_then_sigterm(sup: &mut atrium_host::supervise::SupervisedChild) {
    let stdout = sup.child.stdout.take().expect("stdout");
    let mut lines = BufReader::new(stdout).lines();
    let line = lines.next_line().await.unwrap().expect("ready line");
    assert_eq!(line.trim(), "ready");
    let raw = i32::try_from(sup.identity.pid).unwrap();
    assert!(raw > 1);
    // SAFETY: `raw > 1` is this test's own unreaped child, so the pid can't
    // have been reused; `kill` has no memory-safety preconditions.
    let rc = unsafe { libc::kill(raw, libc::SIGTERM) };
    assert_eq!(rc, 0);
}

const SOFT_GRACE: Duration = Duration::from_millis(300);

#[tokio::test]
async fn terminate_kills_a_leader_ignoring_sigterm_after_the_grace() {
    let mut sup = spawn_group(ignores_sigterm_command()).expect("spawn_group");
    let (leader_pid, pgid) = (sup.identity.pid, sup.identity.pgid);
    ready_then_sigterm(&mut sup).await;

    let started = std::time::Instant::now();
    // The leader never ends by itself, so without the kill this times out.
    let term = tokio::time::timeout(SOON, terminate(&mut sup, SOFT_GRACE))
        .await
        .expect("terminate bounded")
        .expect("terminate");
    let elapsed = started.elapsed();
    assert!(elapsed >= SOFT_GRACE, "returned after {elapsed:?}");
    assert!(
        term.killed,
        "the leader ignored SIGTERM: it had to be killed"
    );
    assert_eq!(term.exit_code, None);
    assert!(!pid_exists(leader_pid));
    assert!(!group_exists(pgid));
}

#[test]
fn terminate_blocking_kills_a_leader_ignoring_sigterm_after_the_grace() {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("current_thread runtime");
    let sup = rt.block_on(async {
        let mut sup = spawn_group(ignores_sigterm_command()).expect("spawn_group");
        ready_then_sigterm(&mut sup).await;
        sup
    });
    let (leader_pid, pgid) = (sup.identity.pid, sup.identity.pgid);

    let started = std::time::Instant::now();
    let (term, reaped) = terminate_blocking_soon(sup, SOFT_GRACE);
    let elapsed = started.elapsed();
    let term = term.expect("terminate_blocking");
    assert!(elapsed >= SOFT_GRACE, "returned after {elapsed:?}");
    assert!(
        term.killed,
        "the leader ignored SIGTERM: it had to be killed"
    );
    assert_eq!(term.exit_code, None);
    assert!(reaped);
    assert!(!pid_exists(leader_pid));
    assert!(!group_exists(pgid));
    drop(rt);
}

/// `waitid(P_PID, WEXITED | WNOHANG | WNOWAIT)`: `true` once child `pid` is a
/// waitable zombie; it is left unreaped.
fn exited_unreaped(pid: u32) -> bool {
    let raw = i32::try_from(pid).unwrap();
    assert!(raw > 1);
    // SAFETY: `siginfo_t` is a C POD valid when all-bits-zero and `&mut info`
    // outlives the call. `WNOWAIT` leaves the zombie for tokio to reap.
    // `si_pid` is read only after `rc == 0`, when `waitid` has either filled
    // the `SIGCHLD` variant or (with `WNOHANG`, nothing to report) left the
    // zeroed `info` as is, so the union read sees initialised bytes.
    unsafe {
        let mut info: libc::siginfo_t = std::mem::zeroed();
        let rc = libc::waitid(
            libc::P_PID,
            raw as libc::id_t,
            &mut info,
            libc::WEXITED | libc::WNOHANG | libc::WNOWAIT,
        );
        assert_eq!(rc, 0, "waitid: {}", std::io::Error::last_os_error());
        #[cfg(target_os = "macos")]
        let si_pid = info.si_pid;
        #[cfg(target_os = "linux")]
        let si_pid = info.si_pid();
        si_pid != 0
    }
}

/// Waits until the group's only member, the leader, is a waitable, unreaped
/// zombie. On macOS that is the state where `kill(-pgid, _)` answers `EPERM`
/// (XNU `killpg1`), so `terminate_blocking` takes its `EPERM` branch; on
/// Linux the group kill succeeds on the zombie.
fn wait_for_zombie_only_group(pid: u32, pgid: u32) {
    let deadline = std::time::Instant::now() + SOON;
    while !exited_unreaped(pid) {
        assert!(
            std::time::Instant::now() < deadline,
            "the leader never exited"
        );
        std::thread::sleep(Duration::from_millis(1));
    }
    let raw = i32::try_from(pgid).unwrap();
    assert!(raw > 1);
    // SAFETY: Signal 0 only checks existence and permission; `raw > 1`.
    let rc = unsafe { libc::kill(-raw, 0) };
    let errno = std::io::Error::last_os_error().raw_os_error();
    #[cfg(target_os = "macos")]
    assert!(
        rc != 0 && errno == Some(libc::EPERM),
        "XNU answers EPERM for a group of zombies (rc {rc}, errno {errno:?})"
    );
    #[cfg(target_os = "linux")]
    assert_eq!(rc, 0, "a zombie still counts as a group member ({errno:?})");
}

#[test]
fn terminate_blocking_with_only_the_zombie_leader_in_the_group() {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("current_thread runtime");
    for round in 0..20 {
        let mut sup = rt.block_on(async {
            let mut cmd = Command::new("/bin/sh");
            cmd.arg("-c")
                .arg("exit 3")
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null());
            spawn_group(cmd).expect("spawn_group")
        });
        let (pid, pgid) = (sup.identity.pid, sup.identity.pgid);
        wait_for_zombie_only_group(pid, pgid);

        let term = terminate_blocking(&mut sup, Duration::ZERO)
            .unwrap_or_else(|e| panic!("terminate_blocking, round {round}: {e}"));
        assert!(!term.killed, "round {round}: the leader had exited");
        assert_eq!(term.exit_code, Some(3), "round {round}");
        assert!(sup.child.id().is_none(), "round {round}");
        assert!(!pid_exists(pid), "round {round}");
        assert!(!group_exists(pgid), "round {round}");
    }
}

/// Waits only until `kill(-pgid, 0)` returns `EPERM` on macOS (without waiting
/// for `waitid` to report the child as a waitable zombie). That hits XNU's
/// mid-exit window where `killpg1` already returns `EPERM` while `peek_exited`
/// is still `false` (M1-07c / N10). On Linux, falls back to waiting for a
/// waitable zombie.
fn wait_for_mid_exit_eperm_group(
    #[cfg_attr(target_os = "macos", allow(unused_variables))] pid: u32,
    pgid: u32,
) {
    #[cfg(target_os = "macos")]
    {
        let raw = i32::try_from(pgid).unwrap();
        assert!(raw > 1);
        let deadline = std::time::Instant::now() + SOON;
        loop {
            // SAFETY: Signal 0 only checks existence and permission; `raw > 1`.
            let rc = unsafe { libc::kill(-raw, 0) };
            let errno = std::io::Error::last_os_error().raw_os_error();
            if rc != 0 && errno == Some(libc::EPERM) {
                return;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "leader never entered EPERM exit state (rc {rc}, errno {errno:?})"
            );
            std::thread::yield_now();
        }
    }
    #[cfg(not(target_os = "macos"))]
    wait_for_zombie_only_group(pid, pgid);
}

/// Matches `MACOS_EPERM_EXIT_POLL` in `src/supervise.rs`.
const MACOS_EPERM_EXIT_POLL: Duration = Duration::from_millis(50);

/// Ends a leader in XNU's mid-exit window with `end`. The product answers
/// `EPERM` if the exit takes longer than `MACOS_EPERM_EXIT_POLL`, which a busy
/// machine can bring about: then another leader is tried. Sooner, or every
/// time, `EPERM` is the defect.
fn ends_a_leader_in_mid_exit(
    end: impl Fn(&tokio::runtime::Runtime, &mut SupervisedChild) -> std::io::Result<Termination>,
) {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("current_thread runtime");
    let trying = std::time::Instant::now();
    loop {
        let mut sup = rt.block_on(async {
            let mut cmd = Command::new("/bin/sh");
            cmd.arg("-c")
                .arg("exit 3")
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null());
            spawn_group(cmd).expect("spawn_group")
        });
        let (pid, pgid) = (sup.identity.pid, sup.identity.pgid);
        wait_for_mid_exit_eperm_group(pid, pgid);

        let started = std::time::Instant::now();
        let ended = end(&rt, &mut sup);
        let elapsed = started.elapsed();
        let too_slow = cfg!(target_os = "macos")
            && elapsed >= MACOS_EPERM_EXIT_POLL
            && matches!(&ended, Err(e) if e.raw_os_error() == Some(libc::EPERM));
        if too_slow && trying.elapsed() < SOON {
            continue;
        }
        let term = ended.unwrap_or_else(|e| panic!("after {elapsed:?}: {e}"));
        assert_eq!(term.exit_code, Some(3));
        assert!(sup.child.id().is_none());
        assert!(!pid_exists(pid));
        assert!(!group_exists(pgid));
        return;
    }
}

#[test]
fn terminate_blocking_handles_macos_mid_exit_eperm() {
    ends_a_leader_in_mid_exit(|_, sup| terminate_blocking(sup, Duration::ZERO));
}

#[test]
fn terminate_handles_macos_mid_exit_eperm() {
    ends_a_leader_in_mid_exit(|rt, sup| rt.block_on(terminate(sup, Duration::ZERO)));
}

fn shell(script: &str) -> Command {
    let mut command = Command::new("/bin/sh");
    command
        .args(["-c", script])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    command
}

type Lines = tokio::io::Lines<BufReader<tokio::process::ChildStdout>>;

/// A supervised script, killed on drop only while its leader is unreaped, so
/// the guard never signals a recycled group.
struct Script {
    child: atrium_host::supervise::SupervisedChild,
    lines: Lines,
}

impl Script {
    fn spawn(script: &str) -> Self {
        Self::start(shell(script))
    }

    fn start(command: Command) -> Self {
        let mut child = spawn_group(command).unwrap();
        let stdout = child.child.stdout.take().expect("piped stdout");
        Self {
            child,
            lines: BufReader::new(stdout).lines(),
        }
    }

    async fn line(&mut self) -> String {
        tokio::time::timeout(SOON, self.lines.next_line())
            .await
            .expect("the script writes a line")
            .unwrap()
            .expect("the output is open")
    }

    async fn exited(&self) -> LeaderExit {
        tokio::time::timeout(SOON, wait_exited(&self.child))
            .await
            .expect("the leader exits")
            .unwrap()
    }
}

impl Drop for Script {
    fn drop(&mut self) {
        if self.child.child.id().is_some() {
            drop(KillGroupGuard(self.child.identity.pgid));
        }
    }
}

/// CR-29: the exit is seen, the leader isn't reaped, and `terminate` still works.
#[tokio::test]
async fn wait_exited_reports_the_exit_and_leaves_the_leader_to_terminate() {
    for (script, exit_code, signal) in [
        ("exit 0", Some(0), None),
        ("exit 7", Some(7), None),
        ("kill -KILL $$", None, Some(libc::SIGKILL)),
    ] {
        let mut run = Script::spawn(script);
        for _ in 0..2 {
            assert_eq!(run.exited().await, LeaderExit { exit_code, signal });
        }
        assert!(pid_exists(run.child.identity.pid), "{script}: not reaped");
        let ended = terminate(&mut run.child, Duration::ZERO).await.unwrap();
        assert_eq!(ended.exit_code, exit_code, "{script}");
        assert!(!ended.killed, "{script}");
        // Reaped now.
        assert!(wait_exited(&run.child).await.is_err(), "{script}");
        assert!(wait_group_exited(&run.child).await.is_err(), "{script}");
        assert!(request_stop(&run.child).is_err(), "{script}");
    }
}

/// CR-29: dropping the wait loses nothing.
#[tokio::test]
async fn wait_exited_can_be_dropped_while_the_leader_runs() {
    let mut run = Script::spawn("echo ready; exec sleep 300");
    assert_eq!(run.line().await, "ready");
    let waited = tokio::time::timeout(Duration::from_millis(100), wait_exited(&run.child)).await;
    assert!(waited.is_err(), "still running");
    let ended = terminate(&mut run.child, Duration::ZERO).await.unwrap();
    assert!(ended.killed);
}

/// CR-29: a descendant gets `SIGTERM` too, and one that cleans up after the
/// leader has exited gets the grace period: `terminate`'s own would kill it.
#[tokio::test]
async fn a_descendant_that_outlives_the_leader_gets_the_grace_period() {
    let mut run = Script::spawn(
        "trap 'exit 3' TERM
         sh -c 'trap \"echo stopping; sleep 0.5; echo cleaned; exit 0\" TERM
                echo ready; while :; do sleep 0.05; done' &
         wait",
    );
    assert_eq!(run.line().await, "ready");
    request_stop(&run.child).unwrap();
    assert_eq!(run.line().await, "stopping");
    assert_eq!(run.exited().await.exit_code, Some(3), "the leader is gone");
    tokio::time::timeout(SOON, wait_group_exited(&run.child))
        .await
        .expect("the group stops by itself")
        .unwrap();
    assert_eq!(run.line().await, "cleaned");
    assert!(pid_exists(run.child.identity.pid), "not reaped");
    request_stop(&run.child).expect("an exited, unreaped group isn't an error");
    let ended = terminate(&mut run.child, Duration::ZERO).await.unwrap();
    assert!(!ended.killed);
}

/// CR-29: a descendant that ignores `SIGTERM` keeps the wait going after the
/// leader has exited, until `terminate` kills it.
#[tokio::test]
async fn a_group_that_ignores_request_stop_lives_until_terminate() {
    let mut run = Script::spawn(
        "trap 'exit 3' TERM
         sh -c 'trap \"\" TERM; echo $$; while :; do sleep 0.05; done' &
         wait",
    );
    let descendant: u32 = run.line().await.parse().unwrap();
    request_stop(&run.child).unwrap();
    assert_eq!(run.exited().await.exit_code, Some(3));
    let grace = Duration::from_millis(400);
    let waited = tokio::time::timeout(grace, wait_group_exited(&run.child)).await;
    assert!(waited.is_err(), "the descendant is alive");
    assert!(
        pid_exists(descendant),
        "nothing killed it in the grace period"
    );
    terminate(&mut run.child, Duration::ZERO).await.unwrap();
    let gone = async {
        while pid_exists(descendant) {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    };
    tokio::time::timeout(SOON, gone)
        .await
        .expect("terminate killed it");
}

/// A folder of this test's own, removed on drop.
struct ScriptDir(std::path::PathBuf);

impl ScriptDir {
    fn new() -> Self {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let name = format!("atrium-group-chain-{}-{nanos}", std::process::id());
        let dir = std::env::temp_dir().join(name);
        std::fs::create_dir(&dir).unwrap();
        Self(dir)
    }
}

impl Drop for ScriptDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// CR-29: members that each fork the next one and exit never look like an empty
/// group. The wait is watched for the whole chain, and while the last link is
/// held alive; when it ends, that link has finished.
#[tokio::test]
async fn a_chain_of_short_lived_descendants_is_waited_for_to_its_end() {
    let dir = ScriptDir::new();
    let (gate, done) = (dir.0.join("gate"), dir.0.join("done"));
    let mut run = Script::spawn(&format!(
        r#"link='if [ "$1" -gt 0 ]; then sh -c "$0" "$0" $(($1 - 1)) & else
               echo held; while [ ! -e "{}" ]; do sleep 0.02; done; : > "{}"; fi'
           sh -c "$link" "$link" 400 &"#,
        gate.display(),
        done.display(),
    ));
    let mut wait = Box::pin(wait_group_exited(&run.child));
    tokio::select! {
        ended = &mut wait => panic!("ended in the middle of the chain: {ended:?}"),
        // Four hundred shells, one after the other.
        line = tokio::time::timeout(5 * SOON, run.lines.next_line()) => {
            let line = line.expect("the chain reaches its last link").unwrap();
            assert_eq!(line.as_deref(), Some("held"));
        }
    }
    let held = tokio::time::timeout(Duration::from_millis(500), &mut wait).await;
    assert!(held.is_err(), "the last link is alive: {held:?}");
    assert!(!done.exists());
    std::fs::write(&gate, "").unwrap();
    tokio::time::timeout(SOON, &mut wait)
        .await
        .expect("the chain ends")
        .unwrap();
    assert!(done.exists(), "the last link had finished");
    drop(wait);
    terminate(&mut run.child, Duration::ZERO).await.unwrap();
}

#[cfg(target_os = "linux")]
#[test]
fn helper_returns_with_sleeping_threads() {
    if std::env::var_os("ATRIUM_TEST_SLEEPING_THREADS").is_some() {
        for _ in 0..2 {
            std::thread::spawn(|| std::thread::sleep(Duration::from_secs(60)));
        }
        // Return through the test harness's main with both threads still alive.
    }
}

/// #54: the leader can lose its exe before Linux finishes removing its threads.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn spawn_recorded_identifies_fast_multithreaded_exit() {
    const RUNS: usize = 1024;
    let exe = std::env::current_exe().unwrap();
    let mut failures = 0;
    for i in 0..RUNS {
        // Resolve "exe" to this test binary via /proc/self/exe. Varying
        // the number of misses in the parent's PATH lookup after spawn
        // moves identification through the short interval where threads exit.
        let path = "/dev/null:".repeat(256 + 2 * i) + "/proc/self";
        let mut command = Command::new("exe");
        command
            .env("PATH", path)
            .args(["--exact", "helper_returns_with_sleeping_threads", "--quiet"])
            .env("ATRIUM_TEST_SLEEPING_THREADS", "1")
            .stdout(Stdio::null());
        let mut child = match spawn_recorded(command) {
            Ok(child) => child,
            Err(failure) => {
                eprintln!("spawn {i}: {failure:?}");
                failures += 1;
                continue;
            }
        };
        let pid = child.child.id().unwrap();
        // Check field 22 while the child still pins its pid.
        let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).unwrap();
        let start_time = stat
            .rsplit_once(')')
            .unwrap()
            .1
            .split_whitespace()
            .nth(19)
            .unwrap();
        let status = child.child.wait().await.unwrap();
        assert!(status.success());
        assert_eq!(child.identity.pid, pid);
        assert_eq!(child.identity.pgid, pid);
        assert_eq!(
            child.identity.start_time,
            start_time.parse::<u64>().unwrap()
        );
        assert_eq!(child.identity.executable, exe);
    }
    assert_eq!(failures, 0, "{failures} failures in {RUNS} spawns");
}

const EXIT_HELPER_ENV: &str = "ATRIUM_TEST_EXIT_HELPER";

/// Not a test of its own: the leader of the next one. It calls `exit` itself,
/// because a shell cuts the value.
#[test]
fn helper_exits_with_a_wide_status() {
    if let Ok(code) = std::env::var(EXIT_HELPER_ENV) {
        std::process::exit(code.parse().expect("helper: an exit code"));
    }
}

/// CR-29: the code is the 8 bits every other API gives, each time it is asked.
#[tokio::test]
async fn wait_exited_gives_the_same_exit_code_as_terminate() {
    for (wide, code) in [(-1, 255), (0x0100_0000, 0), (0x0203, 3)] {
        let mut command = Command::new(std::env::current_exe().expect("current_exe"));
        command
            .args(["--exact", "helper_exits_with_a_wide_status", "--quiet"])
            .env(EXIT_HELPER_ENV, wide.to_string())
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        let mut run = Script::start(command);
        for _ in 0..2 {
            assert_eq!(run.exited().await.exit_code, Some(code), "{wide}");
        }
        let ended = terminate(&mut run.child, Duration::ZERO).await.unwrap();
        assert_eq!(ended.exit_code, Some(code), "{wide}");
    }
}

/// CR-29: a leader that left its group before it exited leaves it empty, which
/// isn't an error.
#[tokio::test]
async fn wait_group_exited_accepts_a_leader_that_left_its_group() {
    let mut sup = spawn_group(leave_group_command()).expect("spawn_group");
    wait_until_left(&mut sup).await;
    let pid = i32::try_from(sup.identity.pid).expect("pid fits i32");
    // SAFETY: `kill` has no memory-safety preconditions, and `pid` is this
    // test's own unreaped child.
    assert_eq!(unsafe { libc::kill(pid, libc::SIGKILL) }, 0);
    tokio::time::timeout(SOON, wait_group_exited(&sup))
        .await
        .expect("the group is empty")
        .expect("an empty group isn't an error");
    assert!(pid_exists(sup.identity.pid), "not reaped");
    terminate(&mut sup, Duration::ZERO).await.unwrap();
}

/// CR-33: a program that can't be started leaves nothing behind, and says so.
#[tokio::test]
async fn spawn_recorded_says_when_nothing_was_started() {
    let failure = spawn_recorded(Command::new("/nonexistent/atrium-no-such-program"))
        .expect_err("it can't start");
    assert_eq!(failure.error.kind(), std::io::ErrorKind::NotFound);
    assert_eq!(failure.cleanup, atrium_protocol::thread::Cleanup::Verified);

    let mut child = spawn_recorded(shell("exit 0")).expect("it starts");
    terminate(&mut child, Duration::from_secs(10))
        .await
        .unwrap();
}

/// CR-33: Tokio refuses a process it has already started when its runtime is
/// gone. Nothing is left to stop it with, so the failure must say so.
#[test]
fn spawn_recorded_says_when_a_process_may_be_left() {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();
    let handle = runtime.handle().clone();
    drop(runtime);
    let _guard = handle.enter();
    let failure = spawn_recorded(shell("exit 0")).expect_err("the runtime is gone");
    assert_eq!(
        failure.cleanup,
        atrium_protocol::thread::Cleanup::Unverified,
        "{}",
        failure.error
    );
}
