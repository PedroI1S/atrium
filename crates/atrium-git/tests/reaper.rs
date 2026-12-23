//! One test, alone in its process: it adopts the orphans of everything this
//! process starts, so another test's git would leave it zombies nobody reaps.
#![cfg(target_os = "linux")]
mod support;
use atrium_git::{Git, GitError, Repo};
use rustix::process::{Pid, WaitOptions, set_child_subreaper, waitpid};
use std::time::Duration;
use support::{Fixture, executable};

/// S13: a leader that exits while children remain. What is left of the group
/// is killed at once, and the record is cleared only once the group is empty.
/// A killed child that nobody reaps keeps it from emptying.
#[tokio::test]
async fn leader_exit_still_terminates_descendants_before_clear() {
    let f = Fixture::new();
    set_child_subreaper(Some(Pid::INIT)).unwrap();
    for reaped in [true, false] {
        let dir = tempfile::tempdir().unwrap();
        let script = dir.path().join("leader");
        // It waits without a child: only its own pid is reaped below, and
        // another zombie would keep the group from emptying.
        executable(
            &dir.path().join("descendant-script"),
            "#!/bin/sh\ntrap 'rm -f group.lock; exit 0' TERM\nmkfifo pipe\nexec 3<>pipe\nprintf ready > group.lock\nwhile :; do read -r _ <&3; done\n",
        );
        executable(
            &script,
            "#!/bin/sh\n./descendant-script &\nprintf '%s\\n' $! > descendant\nwhile [ ! -e group.lock ]; do sleep 0.01; done\nexit 0\n",
        );
        f.recorder.0.lock().unwrap().clear();
        let git = Git::new(Some(script), vec![], dir.path().into(), f.recorder.clone());
        let repo = Repo {
            main: dir.path().into(),
            common_dir: dir.path().into(),
        };
        let descendant = || {
            let text = std::fs::read_to_string(dir.path().join("descendant")).ok()?;
            text.strip_suffix('\n')?.parse::<i32>().ok()
        };
        // Reaps only the recorded child, without blocking the runtime.
        let reap = || async {
            loop {
                if let Some(pid) = descendant()
                    && waitpid(Pid::from_raw(pid), WaitOptions::NOHANG)
                        .is_ok_and(|status| status.is_some())
                {
                    return;
                }
                tokio::time::sleep(Duration::from_millis(2)).await;
            }
        };
        let run = git.resolve(&f.ctx, &repo, "HEAD");
        let result = if reaped {
            tokio::join!(run, reap()).0
        } else {
            let result = run.await;
            reap().await;
            result
        };
        assert!(
            dir.path().join("group.lock").exists(),
            "after a natural exit the rest of the group is killed at once"
        );
        if reaped {
            result.unwrap();
        } else {
            assert!(matches!(result, Err(GitError::Unknown(_))), "{result:?}");
        }
        let pid = descendant().unwrap() as u32;
        assert!(atrium_host::supervise::identify(pid).unwrap().is_none());
        assert_eq!(
            *f.recorder.0.lock().unwrap(),
            [
                "intent",
                "confirm",
                if reaped { "clear" } else { "unverified" }
            ]
        );
    }
}
