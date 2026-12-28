//! What the runner asks of the daemon. Every future here runs in the runner's
//! own tasks, so no client can drop one.
//!
//! The runner asks once whether a run may start, and then takes a fingerprint
//! and waits for locks and for the store before each process. So the same
//! questions are asked again where something happens: when the run's start is
//! stored ([`updated`]), and before each process ([`Recorder::last_look`]).
use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};
use std::time::{Duration, Instant};

use atrium_checks::{RunSink, StartDecision};
use atrium_core::{StorageStatus, WorkspaceStore};
use atrium_host::BoxFuture;
use atrium_host::supervise::{
    self, CancelToken, ProcessId, ProcessIdentity, ProcessOwner, ProcessRecorder,
};
use atrium_protocol::checks::*;
use atrium_protocol::limits::{COMMAND_DEADLINE, MAX_CHECK_ERROR_BYTES};
use atrium_protocol::wire::ErrorCode;
use atrium_protocol::workspace::{WorktreeId, WorktreeState};
use tokio::sync::watch;

use super::{ended, interrupted, record, settled, slot, unsettled};
use crate::blocks::{self, Action};
use crate::sessions::place::{Folder, Registered};
use crate::workspaces::{Edit, cut, disk};
use crate::{Failure, Inner, Phase, failure};

/// One look at the whole tree, before and after a run. Past it the run says
/// it can't tell whether the tree changed (`changed_during_run: None`).
const FINGERPRINT_DEADLINE: Duration = Duration::from_secs(60);

/// What a check says that a stop or the user's cancel ended while its process
/// was being recorded. [`honest`] never lets it out.
const CUT: &str = "The check was stopped";

const REPLACED: &str = "The worktree's folder was replaced";

pub(super) struct Sink(pub(super) Weak<Inner>);

fn gone() -> String {
    "The daemon has stopped".into()
}

/// The worktree's folder as it is now. Asked before `Edit` is taken, which
/// nobody holds while a disk answers.
async fn look(inner: &Inner, worktree: &WorktreeId, until: Instant) -> Result<Folder, Failure> {
    let registered = Registered::load(inner, worktree).await?;
    registered.look(inner.ws.stop_token(), until).await
}

fn within(limit: Duration) -> Instant {
    Instant::now() + limit
}

/// How a queued run ends instead of starting, or `None`: it may start. What
/// the run was accepted for can have changed since, and can't while `Edit` is
/// held, but for the disk: `found` is what was there right before, and
/// [`Recorder::last_look`] looks again.
async fn refusal(
    edit: &Edit<'_>,
    id: &CheckRunId,
    found: Result<Folder, Failure>,
) -> Option<RunOutcome> {
    let error = |message: &str| {
        Some(RunOutcome::Error {
            message: cut(message, MAX_CHECK_ERROR_BYTES),
        })
    };
    let state = &edit.inner.ws.checks;
    let (run, folder) = {
        let book = state.book();
        let Some(open) = book.open.get(id) else {
            return error("the run has already ended");
        };
        if open.cancelled {
            return Some(RunOutcome::Cancelled);
        }
        if let Some(by) = &open.superseded_by {
            return Some(RunOutcome::Superseded { by: by.clone() });
        }
        (open.run.clone(), open.folder.clone())
    };
    let registered = match Registered::load(edit.inner, &run.worktree_id).await {
        Ok(registered) => registered,
        Err((_, message)) => return error(&message),
    };
    if registered.tree.state != WorktreeState::Ready {
        return error("the worktree isn't ready");
    }
    if registered.root.trusted_sha256.as_ref() != Some(&run.config_sha256) {
        return error("configuration changed since it was queued");
    }
    match found {
        Ok(found) if found.is(&folder) => None,
        Ok(_) => error(REPLACED),
        Err((_, message)) => error(&message),
    }
}

/// S2's questions, before the runner prepares anything for the run. A stop
/// ends the waits: nothing starts any more.
///
/// After a pause the runner asks again: for a run that was still `Queued`,
/// which starts over in another task, and for one that is `Running`, before
/// its next process.
async fn may_start(
    inner: &Arc<Inner>,
    id: &CheckRunId,
    worktree: &WorktreeId,
    slot: u32,
) -> Result<StartDecision, Failure> {
    let until = within(COMMAND_DEADLINE);
    let found = match look(inner, worktree, until).await {
        Err(undecided) if undecided.0 != ErrorCode::Precondition => return Err(undecided),
        found => found,
    };
    let edit = inner.ws.edit_until(inner, until).await?;
    {
        let mut book = inner.ws.checks.book();
        let queued = match book.open.get_mut(id) {
            Some(open) if open.run.state == CheckRunState::Queued => {
                // Of an earlier try, whose task has ended.
                open.task = None;
                true
            }
            _ => false,
        };
        // Draining: no new run, but one that runs goes on. Stopping: nothing.
        // The stop ends both as `Interrupted`. Nor does anything go on while an
        // end waits to be stored: its run still counts as running, and the
        // store has just refused a write.
        let going = match inner.phase() {
            Phase::Running => true,
            Phase::Draining => !queued,
            Phase::Stopping => false,
        };
        if !going || !book.ends.is_empty() {
            return Ok(StartDecision::Hold);
        }
    }
    match refusal(&edit, id, found).await {
        None => {}
        Some(RunOutcome::Error { message }) => return Ok(StartDecision::Reject { message }),
        // The runner is about to hear of the cancel, or of the newer run.
        Some(_) => return Ok(StartDecision::Hold),
    }
    let Some(tree) = inner.hub().ws.trees.get(worktree).cloned() else {
        return Ok(StartDecision::Hold);
    };
    let run = Action::Run(&tree.workspace_id, &tree.root_id, worktree, slot);
    if blocks::check(inner, run).is_err() {
        // `blocks::acknowledge` wakes the runner.
        return Ok(StartDecision::Hold);
    }
    if matches!(inner.store.storage_status(), StorageStatus::ReadOnly { .. }) {
        inner.ws.checks.retry_later();
        return Ok(StartDecision::Hold);
    }
    if let Some(open) = inner.ws.checks.book().open.get_mut(id) {
        open.task = tokio::task::try_id();
    }
    Ok(StartDecision::Start)
}

/// The end to store. Only a run the user cancelled is `Cancelled`, and a check
/// that a stop or a cancel cut short didn't fail.
pub(super) fn honest(inner: &Inner, mut run: CheckRunSummary) -> CheckRunSummary {
    let book = inner.ws.checks.book();
    let Some(open) = book.open.get(&run.run_id) else {
        return run;
    };
    if open.cut {
        for result in &mut run.results {
            if matches!(&result.status, CheckStatus::Error { message } if message == CUT) {
                result.status = CheckStatus::Cancelled;
            }
        }
    }
    if let CheckRunState::Finished { outcome } = &mut run.state {
        let cut = open.cut && matches!(outcome, RunOutcome::Error { .. });
        if open.cancelled && cut {
            *outcome = RunOutcome::Cancelled;
        } else if !open.cancelled
            && (cut || *outcome == RunOutcome::Cancelled && inner.phase() != Phase::Running)
        {
            *outcome = RunOutcome::Interrupted;
        }
    }
    run
}

/// Stores what the runner reports. The report that a queued run starts is
/// where it is decided, under the `Edit` that stores it: a change of trust, of
/// the settings or of the worktree is either before it, and the run ends
/// here, or after it, and the run keeps the configuration it started with.
async fn updated(inner: &Arc<Inner>, run: CheckRunSummary) -> Result<(), String> {
    let state = &inner.ws.checks;
    let id = run.run_id.clone();
    let mut run = honest(inner, run);
    let starts = |before: &CheckRunState| {
        *before == CheckRunState::Queued && matches!(run.state, CheckRunState::Running { .. })
    };
    let queued = state
        .book()
        .open
        .get(&id)
        .map(|open| open.run.state.clone());
    let found = if queued.as_ref().is_some_and(starts) {
        Some(look(inner, &run.worktree_id, within(COMMAND_DEADLINE)).await)
    } else {
        None
    };
    let stored = async {
        let edit = inner.ws.edit(inner).await.map_err(|error| error.1)?;
        let Some(before) = state.book().open.get(&id).map(|open| open.run.clone()) else {
            // It was ended here already. The runner is letting go of it.
            return Ok(Vec::new());
        };
        // The runner's own clock, a moment after the stored one.
        run.queued_at_ms = before.queued_at_ms;
        // Only this task, one report after the other, changes a run's state
        // but for its end.
        if let Some(found) = found {
            let refused = if inner.phase() == Phase::Running {
                refusal(&edit, &id, found).await
            } else {
                Some(RunOutcome::Interrupted)
            };
            if let Some(outcome) = refused {
                run = ended(before, outcome);
                // Nothing it does from here on is stored, or starts.
                if let Some(runner) = state.runner() {
                    runner.cancel(&id);
                }
            }
        }
        record(&edit, &run).await.map_err(|error| error.to_string())
    }
    .await;
    match stored {
        Ok(pruned) => {
            settled(inner, &run, pruned).await;
            Ok(())
        }
        Err(_) if !state.book().open.contains_key(&id) => Ok(()),
        Err(error) => {
            // The runner lets go of the run now and nobody else will end it.
            // Its last process is already accounted for: a check's update
            // comes before its start or after its cleanup.
            let end = match run.state {
                CheckRunState::Finished { .. } => run,
                _ => {
                    let mut end = interrupted(run);
                    for result in &mut end.results {
                        // Refused before it started.
                        if result.status == CheckStatus::Cancelled && result.duration_ms.is_none() {
                            result.status = CheckStatus::Skipped;
                        }
                    }
                    end
                }
            };
            unsettled(inner, end);
            Err(error)
        }
    }
}

impl RunSink for Sink {
    fn may_start(
        &self,
        run: &CheckRunId,
        worktree: &WorktreeId,
        slot: u32,
        _: &str,
    ) -> BoxFuture<'_, StartDecision> {
        let (run, worktree) = (run.clone(), worktree.clone());
        Box::pin(async move {
            let Some(inner) = self.0.upgrade() else {
                return StartDecision::Hold;
            };
            may_start(&inner, &run, &worktree, slot)
                .await
                .unwrap_or_else(|(_, message)| {
                    // It couldn't be decided: asked again soon, unless the
                    // daemon stops.
                    if inner.phase() != Phase::Stopping {
                        eprintln!("atriumd: a check run waits: {message}");
                        inner.ws.checks.retry_later();
                    }
                    StartDecision::Hold
                })
        })
    }

    fn updated(&self, run: &CheckRunSummary) -> BoxFuture<'_, Result<(), String>> {
        let run = run.clone();
        Box::pin(async move {
            let inner = self.0.upgrade().ok_or_else(gone)?;
            updated(&inner, run).await
        })
    }

    fn output(&self, run: &CheckRunId, position: u32, bytes: &[u8]) {
        if let Some(inner) = self.0.upgrade() {
            inner.ws.checks.output.push(run, position, bytes);
        }
    }

    fn fingerprint(
        &self,
        worktree: &WorktreeId,
        path: &Path,
    ) -> BoxFuture<'_, Result<String, String>> {
        let (worktree, path) = (worktree.clone(), path.to_owned());
        Box::pin(async move {
            let inner = self.0.upgrade().ok_or_else(gone)?;
            // Only the task of a run that still goes on may read: the end of
            // another one can be stored before the runner knows of it.
            let task = tokio::task::try_id().ok_or_else(gone)?;
            let folder = inner
                .ws
                .checks
                .book()
                .open
                .values()
                .find(|open| {
                    open.task == Some(task)
                        && open.run.worktree_id == worktree
                        && !open.cancelled
                        && open.superseded_by.is_none()
                })
                .map(|open| open.folder.clone())
                .ok_or(CUT)?;
            // Git reads the whole tree, so never another one than the run's.
            let (until, stop) = (within(FINGERPRINT_DEADLINE), inner.ws.stop_token());
            let registered = Registered::load(&inner, &worktree)
                .await
                .map_err(|error| error.1)?;
            let found = registered
                .look(stop, until)
                .await
                .map_err(|error| error.1)?;
            if !found.is(&folder) {
                return Err(REPLACED.into());
            }
            // The runner drops this call when its run is cancelled. Git still
            // has to be ended then, and its row cleared: that goes on in a
            // task of its own, which `stop_all` waits for.
            let cancel = CancelToken::default();
            let _dropped = CancelOnDrop(cancel.clone());
            let reading = Reading::new(&inner.ws.checks.reading);
            let task = tokio::spawn(async move {
                let _reading = reading;
                let root = &registered.root.root_id;
                let ctx =
                    crate::git_ops::context(root, Some(&worktree), &path, None, until, &cancel);
                let git = crate::workspaces::git_read(&inner);
                let mut taken = std::pin::pin!(git.tree_fingerprint(&ctx, &path));
                tokio::select! {
                    taken = &mut taken => taken,
                    () = inner.ws.stop_token().cancelled() => {
                        cancel.cancel();
                        taken.await
                    }
                }
            });
            let taken = task.await.map_err(|error| error.to_string())?;
            taken.map_err(|error| error.to_string())
        })
    }
}

struct CancelOnDrop(CancelToken);

impl Drop for CancelOnDrop {
    fn drop(&mut self) {
        self.0.cancel();
    }
}

/// Counts a fingerprint whose git isn't accounted for yet.
struct Reading(watch::Sender<usize>);

impl Reading {
    fn new(all: &watch::Sender<usize>) -> Self {
        all.send_modify(|all| *all += 1);
        Self(all.clone())
    }
}

impl Drop for Reading {
    fn drop(&mut self) {
        self.0.send_modify(|all| *all -= 1);
    }
}

#[cfg(test)]
#[tokio::test]
async fn following_a_process_ends_with_its_row_or_the_daemon() {
    use super::tests::{Bench, isolated, stop};
    if !isolated("checks::sink::following_a_process_ends_with_its_row_or_the_daemon").await {
        return;
    }
    let bench = Bench::new("[checks]\na = 'true'").await;
    let mut known = supervise::identify(std::process::id()).unwrap().unwrap();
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
            known.clone()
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

/// The processes that have a row, and their runs.
#[derive(Default)]
struct Rows(Mutex<HashMap<ProcessId, Row>>);

struct Row {
    run: CheckRunId,
    /// Removing the row closes this channel, including during a store wait.
    alive: watch::Sender<()>,
}

impl Rows {
    fn lock(&self) -> MutexGuard<'_, HashMap<ProcessId, Row>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Keeps a check's row naming the program that its process runs. A shell
/// replaces itself with the last command it is given (`cargo test`), and
/// macOS's `/bin/sh` with another shell; the process stays the same one. If
/// the daemon dies, the next start kills only what the row still describes,
/// so with the first program in it the check would go on for ever.
///
/// Nothing reports an `exec`, so this looks: often at first, when the shell
/// does it, then once a second. A daemon that dies in between leaves a row
/// that names the program before, and the next start blocks what the check
/// could touch, as for any process it can't be sure of.
///
/// A row that the runner clears meanwhile stays gone: its number is never
/// given to another one, and an update of it changes nothing.
async fn follow(
    store: Arc<dyn WorkspaceStore>,
    mut done: watch::Receiver<()>,
    stop: CancelToken,
    id: ProcessId,
    mut known: ProcessIdentity,
) {
    let tracking = async {
        let mut pause = Duration::from_millis(5);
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

/// `blocks::Recorder`, plus what only a check run has: its worktree and its
/// slot are looked at once more before each process, a stop doesn't wait for
/// the store, and the row follows the process ([`follow`]).
pub(super) struct Recorder {
    inner: Weak<Inner>,
    blocks: Arc<blocks::Recorder>,
    rows: Rows,
}

impl Recorder {
    pub(super) fn new(inner: &Arc<Inner>) -> Arc<Self> {
        Arc::new(Self {
            inner: Arc::downgrade(inner),
            blocks: blocks::Recorder::new(inner, None),
            rows: Rows::default(),
        })
    }

    /// The last thing before the runner spawns: the run still goes on, and its
    /// folder and its slot are the ones it was started with. The folder can be
    /// replaced at any time, also between two checks of one run.
    async fn last_look(
        inner: &Inner,
        run: &CheckRunId,
        worktree: &WorktreeId,
        slot: u32,
    ) -> Result<(), String> {
        let ended = || "the run has already ended".to_owned();
        let state = &inner.ws.checks;
        let until = within(COMMAND_DEADLINE);
        let found = look(inner, worktree, until).await.map_err(|e| e.1)?;
        let (folder, workspace) = {
            let book = state.book();
            let open = book.open.get(run).ok_or_else(ended)?;
            (open.folder.clone(), open.run.workspace_id.clone())
        };
        if !found.is(&folder) {
            return Err(REPLACED.into());
        }
        let data_dir = state.parts.get().ok_or_else(gone)?.data_dir.clone();
        let slots = inner.ws.slots_root.clone();
        let verify = move || {
            slot::verify(&data_dir, &slots, &workspace, slot).map_err(|error| {
                let why = format!("the build slot can't be used: {error}");
                failure(ErrorCode::Precondition, why)
            })
        };
        let stop = inner.ws.stop_token();
        disk(stop, until, verify).await.map_err(|e| e.1)?;
        let mut book = state.book();
        let open = book.open.get_mut(run).ok_or_else(ended)?;
        if open.cancelled {
            open.cut = true;
            return Err(CUT.into());
        }
        Ok(())
    }

    /// Remembers that the run's last check was cut short, not failed.
    fn cut(inner: &Inner, run: &CheckRunId) -> String {
        if let Some(open) = inner.ws.checks.book().open.get_mut(run) {
            open.cut = true;
        }
        CUT.into()
    }
}

impl ProcessRecorder for Recorder {
    fn intent(&self, owner: &ProcessOwner) -> BoxFuture<'_, Result<ProcessId, String>> {
        let owner = owner.clone();
        Box::pin(async move {
            let inner = self.inner.upgrade().ok_or_else(gone)?;
            let ProcessOwner::CheckRun {
                run,
                worktree,
                slot,
            } = &owner
            else {
                return self.blocks.intent(&owner).await;
            };
            // Refuses every process once the daemon is stopping.
            let id = match self.blocks.intent(&owner).await {
                Ok(id) => id,
                Err(_) if inner.phase() == Phase::Stopping => return Err(Self::cut(&inner, run)),
                Err(refused) => return Err(refused),
            };
            if let Err(message) = Self::last_look(&inner, run, worktree, *slot).await {
                self.blocks.clear(id).await;
                return Err(match inner.phase() {
                    Phase::Stopping => Self::cut(&inner, run),
                    _ => message,
                });
            }
            self.rows.lock().insert(
                id,
                Row {
                    run: run.clone(),
                    alive: watch::channel(()).0,
                },
            );
            Ok(id)
        })
    }

    /// The process runs already. The runner drops this call on a cancel and at
    /// the check's timeout. What is left to end here is a wait for the store
    /// that a stop cuts short before the runner hears of it, or that lasts too
    /// long: the row has no identity until then. After an error or a drop the
    /// runner kills the group and only then asks for its row to be cleared. A
    /// confirmation that the store takes late comes before that, in the order
    /// they were sent.
    fn confirm(
        &self,
        id: ProcessId,
        identity: &ProcessIdentity,
    ) -> BoxFuture<'_, Result<(), String>> {
        let confirmed = self.blocks.confirm(id, identity);
        let identity = identity.clone();
        Box::pin(async move {
            let row = self
                .rows
                .lock()
                .get(&id)
                .map(|row| (row.run.clone(), row.alive.subscribe()));
            let Some((inner, (run, done))) = self.inner.upgrade().zip(row) else {
                return confirmed.await;
            };
            let confirmed = async {
                confirmed.await?;
                tokio::spawn(follow(
                    inner.ws.store.clone(),
                    done,
                    inner.ws.stop_token().clone(),
                    id,
                    identity,
                ));
                Ok(())
            };
            tokio::select! {
                confirmed = confirmed => confirmed,
                () = inner.ws.stop_token().cancelled() => Err(Self::cut(&inner, &run)),
                () = tokio::time::sleep(COMMAND_DEADLINE) => {
                    Err("the process couldn't be recorded in time".into())
                }
            }
        })
    }

    fn clear(&self, id: ProcessId) -> BoxFuture<'_, ()> {
        self.rows.lock().remove(&id);
        self.blocks.clear(id)
    }

    fn unverified(&self, id: ProcessId, message: &str) -> BoxFuture<'_, ()> {
        self.rows.lock().remove(&id);
        self.blocks.unverified(id, message)
    }
}
