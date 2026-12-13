//! M2 stage 1 tests (contract `docs/contracts/m2-stage1.md`): atrium-host supervise (M2 items): S13.

use std::process::Stdio;
use std::time::Duration;

use atrium_host::supervise::{CancelToken, identify, spawn_group, terminate};
use tokio::io::{AsyncBufReadExt, BufReader};

fn pid_exists(pid: u32) -> bool {
    let raw = i32::try_from(pid).expect("pid fits i32");
    assert!(raw > 1);
    // SAFETY: signal 0 only checks that the process exists.
    let rc = unsafe { libc::kill(raw, 0) };
    rc == 0 || std::io::Error::last_os_error().raw_os_error() != Some(libc::ESRCH)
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
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    while identify(leader).expect("identify leader").is_some() {
        assert!(std::time::Instant::now() < deadline, "leader didn't exit");
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    assert!(pid_exists(leader), "the leader must still be unreaped");
    for pid in &children {
        let identity = identify(*pid).expect("identify").expect("child is alive");
        assert_eq!(identity.pgid, leader);
    }

    let ended = terminate(&mut child, Duration::from_secs(5))
        .await
        .expect("the group is verified empty");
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
    tokio::time::timeout(Duration::from_secs(5), waiter)
        .await
        .expect("a waiter wakes")
        .expect("waiter");
    tokio::time::timeout(Duration::from_secs(5), second.cancelled())
        .await
        .expect("already cancelled");
    assert!(!unrelated.is_cancelled());
}
