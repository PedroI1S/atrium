//! Keeps the row of a process naming the program that the process runs.
//!
//! A shell replaces itself with the last command it is given (`cargo test`),
//! macOS's `/bin/sh` with another shell, and its `/usr/bin/git` with the git of
//! the developer tools. The process stays the same one. If the daemon dies, the
//! next start kills only what the row still describes, so with the first
//! program in it the process would go on for ever.
//!
//! Nothing reports an `exec`, so this looks: often at first, when it usually
//! happens, then once a second. A daemon that dies in between leaves a row that
//! names the program before, and the next start blocks what the process could
//! touch, as for any process it can't be sure of.
//!
//! Terminals aren't followed: a shell that waits for its user would be looked
//! at for as long as it is open.
use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use atrium_core::WorkspaceStore;
use atrium_host::supervise::{self, CancelToken, ProcessId, ProcessIdentity, ProcessOwner};
use tokio::sync::watch;

/// The rows that are followed once their process is known.
#[derive(Default)]
pub(super) struct Rows(Mutex<HashMap<ProcessId, Row>>);

struct Row {
    /// Until the first look.
    first: Duration,
    /// Removing the row closes this channel, including during a store wait.
    alive: watch::Sender<()>,
}

impl Rows {
    fn lock(&self) -> MutexGuard<'_, HashMap<ProcessId, Row>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(super) fn add(&self, id: ProcessId, owner: &ProcessOwner) {
        let first = match owner {
            ProcessOwner::CheckRun { .. } => Duration::from_millis(5),
            // Most calls of git have ended by then, and cost nothing more.
            ProcessOwner::Git { .. } => Duration::from_millis(100),
            ProcessOwner::Terminal { .. } => return,
        };
        let alive = watch::channel(()).0;
        self.lock().insert(id, Row { first, alive });
    }

    /// Call it before the row goes: an update that comes later than that
    /// changes nothing, because its number is never given to another one.
    pub(super) fn remove(&self, id: ProcessId) {
        self.lock().remove(&id);
    }

    /// `known` is what the row says now.
    pub(super) fn start(
        &self,
        store: &Arc<dyn WorkspaceStore>,
        stop: &CancelToken,
        id: ProcessId,
        known: ProcessIdentity,
    ) {
        if let Some(row) = self.lock().get(&id) {
            let (first, done) = (row.first, row.alive.subscribe());
            tokio::spawn(follow(store.clone(), done, stop.clone(), id, known, first));
        }
    }
}

async fn follow(
    store: Arc<dyn WorkspaceStore>,
    mut done: watch::Receiver<()>,
    stop: CancelToken,
    id: ProcessId,
    mut known: ProcessIdentity,
    first: Duration,
) {
    let tracking = async {
        let mut pause = first;
        loop {
            tokio::time::sleep(pause).await;
            pause = (pause * 2).min(Duration::from_secs(1));
            let pid = known.pid;
            #[cfg(test)]
            let caller = std::thread::current().id();
            let identify = move || {
                #[cfg(test)]
                assert_ne!(caller, std::thread::current().id());
                supervise::identify(pid)
            };
            let now = match tokio::task::spawn_blocking(identify).await {
                Ok(Ok(Some(now))) => now,
                Ok(Ok(None)) | Err(_) => return,
                // It can't be read in the middle of an `exec`.
                Ok(Err(_)) => continue,
            };
            // The pid is another process's once the runner has reaped this one.
            if (now.pgid, now.start_time) != (known.pgid, known.start_time) {
                return;
            }
            if now != known && store.process_confirm(id, &now).await.is_ok() {
                known = now;
            }
        }
    };
    tokio::select! {
        biased;
        _ = done.changed() => {}
        () = stop.cancelled() => {}
        () = tracking => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::checks::tests::{Bench, SOON, isolated, stop};
    use atrium_host::supervise::{ProcessRecorder, identify, kill_recorded, spawn_group};
    use atrium_protocol::thread::Cleanup;

    #[tokio::test]
    async fn following_a_process_ends_with_its_row_or_the_daemon() {
        let name = "blocks::follow::tests::following_a_process_ends_with_its_row_or_the_daemon";
        if !isolated(name).await {
            return;
        }
        let bench = Bench::new("[checks]\na = 'true'").await;
        let mut known = identify(std::process::id()).unwrap().unwrap();
        known.executable.clear();
        for stopping in [false, true] {
            let held = bench.gates.before("confirm_git");
            let (row, done) = watch::channel(());
            let token = CancelToken::default();
            let mut following = std::pin::pin!(follow(
                bench.inner().ws.store.clone(),
                done,
                token.clone(),
                ProcessId(-1),
                known.clone(),
                Duration::from_millis(5),
            ));
            // The program changed and the store hasn't answered.
            tokio::select! {
                () = held.reached() => {}
                () = &mut following => panic!("lost the process"),
            }
            if stopping {
                token.cancel();
            } else {
                drop(row);
            }
            std::future::poll_fn(|cx| {
                assert!(following.as_mut().poll(cx).is_ready(), "still following");
                std::task::Poll::Ready(())
            })
            .await;
        }
        stop(bench.daemon).await;
    }

    /// S13, as on macOS, whose `/usr/bin/git` becomes another program.
    #[tokio::test]
    async fn the_row_of_git_names_the_program_it_runs_now() {
        let name = "blocks::follow::tests::the_row_of_git_names_the_program_it_runs_now";
        if !isolated(name).await {
            return;
        }
        let bench = Bench::new("[checks]\na = 'true'").await;
        let inner = bench.inner();
        let recorder = crate::blocks::Recorder::new(inner, None);
        let owner = ProcessOwner::Git {
            root: None,
            worktree: None,
            op: None,
            path: bench.main.path.clone().into(),
        };
        let id = recorder.intent(&owner).await.unwrap();
        let mut command = tokio::process::Command::new("/bin/sh");
        command.args(["-c", "exec sleep 600"]).kill_on_drop(true);
        let mut git = spawn_group(command).unwrap();
        let pid = git.identity.pid;
        // As if it had been recorded before it became `sleep`, which can be
        // over by now.
        let mut first = git.identity.clone();
        first.executable = "/bin/sh".into();
        recorder.confirm(id, &first).await.unwrap();
        let store = &inner.ws.store;
        let row = async || store.processes().await.unwrap().remove(0).identity.unwrap();
        let followed = async {
            loop {
                let now = row().await;
                if now.executable.ends_with("sleep")
                    && Some(&now) == identify(pid).unwrap().as_ref()
                {
                    return now;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        };
        let now = tokio::time::timeout(SOON, followed).await.unwrap();
        // What recovery does with the row. The first one would not do.
        let killed = move || (kill_recorded(&first), kill_recorded(&now));
        let killed = tokio::task::spawn_blocking(killed);
        // It is this process's child, so its group is empty once it is reaped.
        git.child.wait().await.unwrap();
        assert_eq!(
            killed.await.unwrap(),
            (Cleanup::Unverified, Cleanup::Verified)
        );
        recorder.clear(id).await;
        assert!(store.processes().await.unwrap().is_empty());
        stop(bench.daemon).await;
    }
}
