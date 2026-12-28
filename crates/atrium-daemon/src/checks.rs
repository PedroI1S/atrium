//! Check runs: the daemon's `RunSink`, trust, automatic runs and the inbox
//! (contract `m2-stage1.md` §3.4, S2, S8, S12, S15).
//!
//! **Order.** A run is stored, handed to the runner and published under one
//! `Edit`, so `seq` is also the runner's order and nobody is told about a run
//! that can't be cancelled yet. `Runner::enqueue` is synchronous: it doesn't
//! wait for the sink, whose own steps take `Edit` after us, but at most for
//! the runner's own lock, which it holds while it starts a process.
//!
//! **Decisions.** Between a request and a process lie the queue, locks, the
//! store and a fingerprint of the tree. So what a run depends on is asked
//! where the run is stored, where its start is stored, and before each
//! process (`sink`); the last answer counts.
//!
//! **Ends.** A run's end is stored as the runner reported it, except that a
//! run the daemon's stop cut short is `Interrupted`, not `Cancelled`: nobody
//! cancelled it. An end the store refuses is kept and tried again
//! ([`settle`]), and no other run starts meanwhile; if the daemon goes first,
//! [`recover`] ends it at the next start.

pub(crate) mod files;
mod logs;
mod sink;
mod slot;
#[cfg(test)]
pub(crate) mod tests;

use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError, Weak};
use std::time::Duration;

use atrium_checks::{AtriumToml, RunRequest, Runner, RunnerConfig};
use atrium_core::{RunRecord, StorageStatus, StoreResult, WorkspaceRecord};
use atrium_protocol::checks::*;
use atrium_protocol::limits::*;
use atrium_protocol::thread::{Cleanup, Location, ThreadId, ThreadSummary};
use atrium_protocol::wire::{DaemonCommand, ErrorCode, ServerMessage};
use atrium_protocol::workspace::*;
use serde_json::{Value, json};
use tokio::sync::{Notify, watch};

use crate::commands::{Decision, run_decided};
use crate::sessions::place::{Folder, Registered};
use crate::workspaces::{self, Edit, invalid, new_id, unknown, validate_id};
use crate::{Failure, Inner, Phase, StartError, failure, now_ms, store_failure, worktrees};

/// How often a refused store write or a held run is tried again while the
/// store doesn't take it. `upkeep::watch_storage` looks as often.
const RETRY_EVERY: Duration = Duration::from_secs(2);

/// Built in [`recover`], before anything can ask for a run. The state is made
/// before `Inner` exists, and the sink and the recorder point back at it, so
/// they hold it weakly.
struct Parts {
    runner: Runner,
    /// Canonical, as the runner has it: the names of the slots depend on it.
    data_dir: PathBuf,
    /// `<data_dir>/checks` (S15).
    logs: PathBuf,
}

/// A run the store doesn't have finished yet.
struct Open {
    /// As last stored.
    run: CheckRunSummary,
    /// The worktree's folder when the run was accepted. It runs there or not
    /// at all.
    folder: Folder,
    /// The runner calls may_start and both fingerprints in one task. The
    /// fingerprint callback has no run id, and several slots can use a tree.
    /// A run that a pause sends back to the queue starts again in another one.
    task: Option<tokio::task::Id>,
    /// The user cancelled it.
    cancelled: bool,
    /// The automatic run that replaced it before it started.
    superseded_by: Option<CheckRunId>,
    /// A stop or a cancel ended its check before that was recorded.
    cut: bool,
}

#[derive(Default)]
struct Book {
    open: HashMap<CheckRunId, Open>,
    /// Ends the store refused, as they must be stored.
    ends: Vec<CheckRunSummary>,
    /// The highest `seq` shown as each worktree's `checks`.
    newest: HashMap<WorktreeId, u64>,
    /// What recovery learned about the process of an interrupted run.
    killed: HashMap<CheckRunId, Cleanup>,
    /// The latest completed turn of each worktree that asks for checks. Only
    /// the latest counts: its run would supersede the others.
    turns: BTreeMap<WorktreeId, CheckTrigger>,
}

#[derive(Default)]
pub(crate) struct State {
    parts: OnceLock<Parts>,
    book: Mutex<Book>,
    output: logs::Live,
    /// Something waits for the store: tried again every [`RETRY_EVERY`].
    retry: AtomicBool,
    settling: tokio::sync::Mutex<()>,
    work: Arc<Notify>,
    /// Fingerprints whose git isn't accounted for yet. The runner may have let
    /// go of them.
    reading: watch::Sender<usize>,
}

impl State {
    /// Never held with the hub's lock, nor across an await.
    fn book(&self) -> MutexGuard<'_, Book> {
        self.book.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn runner(&self) -> Option<&Runner> {
        self.parts.get().map(|parts| &parts.runner)
    }

    fn retry_later(&self) {
        self.retry.store(true, Ordering::Release);
    }
}

// ---------------------------------------------------------------------------
// Commands
// ---------------------------------------------------------------------------

/// `RunChecks`, `CancelCheckRun`, `ListCheckRuns`.
pub(crate) async fn command(inner: &Arc<Inner>, command: DaemonCommand) -> Result<Value, Failure> {
    run_decided(inner, move |inner, decision| async move {
        match command {
            DaemonCommand::RunChecks {
                worktree_id,
                checks,
                thread_id,
            } => {
                let trigger = CheckTrigger::Manual;
                let run =
                    enqueue(&inner, &worktree_id, checks, thread_id, trigger, &decision).await?;
                Ok(json!(run))
            }
            DaemonCommand::CancelCheckRun { run_id } => cancel(&inner, &run_id).await,
            DaemonCommand::ListCheckRuns { worktree_id } => list(&inner, &worktree_id).await,
            _ => unreachable!("checks dispatch"),
        }
    })
    .await
}

fn precondition(message: &str) -> Failure {
    failure(ErrorCode::Precondition, message)
}

/// The names to run, in file order, and whether that is every check (§3.7).
fn select(toml: &AtriumToml, names: Option<&[String]>) -> Result<(Vec<String>, bool), Failure> {
    let all = || toml.checks.iter().map(|check| &check.name);
    // With nothing to run, "every check passed" would be a verdict on nothing.
    if toml.checks.is_empty() {
        return Err(precondition("atrium.toml has no checks"));
    }
    if let Some(names) = names
        && !names.iter().all(|name| all().any(|known| known == name))
    {
        return Err(invalid("Unknown check name"));
    }
    let selected: Vec<String> = all()
        .filter(|name| names.is_none_or(|names| names.contains(name)))
        .cloned()
        .collect();
    let complete = selected.len() == toml.checks.len();
    Ok((selected, complete))
}

/// S2. Everything the run depends on is decided under the `Edit` that stores
/// it: the trust of the bytes just read, the settings, the worktree and the
/// room in the queue. The run takes its commands from those same bytes.
async fn enqueue(
    inner: &Arc<Inner>,
    worktree: &WorktreeId,
    names: Option<Vec<String>>,
    thread_id: Option<ThreadId>,
    trigger: CheckTrigger,
    decision: &Decision,
) -> Result<CheckRunSummary, Failure> {
    // The sizes first: what is too long is `Invalid`, whatever else is wrong.
    if names.as_ref().is_some_and(|names| {
        names.is_empty()
            || names.len() > MAX_CHECKS_PER_ROOT
            || names.iter().any(|name| name.len() > MAX_CHECK_NAME_BYTES)
    }) {
        return Err(invalid("Invalid selection of checks"));
    }
    if thread_id
        .as_ref()
        .is_some_and(|thread| thread.0.len() > MAX_TEXT_BYTES)
    {
        return Err(invalid("Invalid identifier"));
    }
    let asked = worktrees::ready(inner, worktree)?;
    // The folder that the run is for. Looked at before `Edit`: a disk can
    // hang. It is compared again before anything runs there.
    let folder = Registered::load(inner, worktree)
        .await?
        .look(inner.ws.stop_token(), decision.until)
        .await?;
    let (edit, loaded) =
        workspaces::config::current(inner, &asked.workspace_id, &asked.root_id, decision.until)
            .await
            .map_err(|(code, message)| match code {
                // The request is fine: it is the checkout that can't be read.
                ErrorCode::Invalid => precondition(&message),
                _ => (code, message),
            })?;
    let tree = worktrees::ready(inner, worktree)?;
    let workspace = edit.summary(&tree.workspace_id)?;
    let root = workspace
        .roots
        .iter()
        .find(|root| root.root_id == tree.root_id && tree.root_id == asked.root_id)
        .ok_or_else(unknown)?;
    if let Some(thread) = &thread_id {
        let hub = inner.hub();
        let thread = hub
            .thread(thread)
            .ok_or_else(|| failure(ErrorCode::UnknownThread, "unknown thread"))?;
        if !matches!(&thread.location, Location::Worktree { worktree_id, .. } if worktree_id == worktree)
        {
            return Err(invalid("The thread runs in another place"));
        }
    }
    let ConfigState::Present {
        sha256,
        trusted,
        run_after,
        ..
    } = &loaded.file.state
    else {
        return Err(precondition("No usable atrium.toml in the main checkout"));
    };
    let Some(toml) = &loaded.parsed else {
        return Err(precondition("atrium.toml has errors"));
    };
    if !trusted {
        return Err(failure(
            ErrorCode::Untrusted,
            "Review and trust atrium.toml first",
        ));
    }
    let after_turn = matches!(trigger, CheckTrigger::AfterTurn { .. });
    if after_turn && (!workspace.settings.auto_checks || *run_after != RunAfter::Turn) {
        return Err(precondition("Automatic checks are off"));
    }
    let (selected, complete) = select(toml, names.as_deref())?;
    let config = atrium_checks::run_config(toml, sha256);
    if !room(inner, &tree.workspace_id) {
        return Err(failure(ErrorCode::LimitReached, "The check queue is full"));
    }
    let mut run = CheckRunSummary {
        run_id: CheckRunId(
            new_id("run_").map_err(|error| failure(ErrorCode::Internal, error.to_string()))?,
        ),
        seq: 0,
        workspace_id: tree.workspace_id.clone(),
        worktree_id: tree.worktree_id.clone(),
        thread_id,
        trigger,
        state: CheckRunState::Queued,
        results: config
            .prepare
            .iter()
            .chain(config.checks.iter().filter(|c| selected.contains(&c.name)))
            .map(|check| CheckResult {
                name: check.name.clone(),
                status: CheckStatus::Pending,
                duration_ms: None,
                output_bytes: 0,
                dropped_bytes: 0,
                log_error: false,
            })
            .collect(),
        complete,
        config_sha256: sha256.clone(),
        slot: None,
        changed_during_run: None,
        cleanup: None,
        queued_at_ms: now_ms(),
        started_at_ms: None,
        finished_at_ms: None,
    };
    let record = RunRecord {
        summary: run.clone(),
        config,
        selected,
    };
    run.seq = edit
        .store()
        .insert_run(&record)
        .await
        .map_err(store_failure)?;
    let state = &inner.ws.checks;
    state.book().open.insert(
        run.run_id.clone(),
        Open {
            run: run.clone(),
            folder,
            task: None,
            cancelled: false,
            superseded_by: None,
            cut: false,
        },
    );
    let request = RunRequest {
        run_id: run.run_id.clone(),
        seq: run.seq,
        workspace_id: run.workspace_id.clone(),
        worktree_id: run.worktree_id.clone(),
        thread_id: run.thread_id.clone(),
        worktree_path: tree.path.into(),
        root_path: root.path.clone().into(),
        trigger: run.trigger.clone(),
        selected: record.selected,
        complete: run.complete,
        config: record.config,
    };
    // The store can have taken long. From `act` on the run is accepted, and
    // nothing is waited for until the runner has it. `room` left a place, so
    // a runner that refuses is closed: the daemon is stopping.
    let accepted = decision.act(inner).and_then(|()| {
        match state.runner().map(|runner| runner.enqueue(request)) {
            Some(Ok(_)) => Ok(()),
            _ => Err(crate::blocks::stopping()),
        }
    });
    if let Err(refused) = accepted {
        abandon(edit, run).await;
        return Err(refused);
    }
    if after_turn {
        supersede(state, &run);
    }
    publish(inner, &run);
    Ok(run)
}

/// The runner has just replaced the automatic runs of this worktree that wait
/// or take their first fingerprint. It leaves one alone whose start it is
/// reporting already. That report waits for the `Edit` that the caller holds,
/// so that run hasn't started either: this mark ends it there.
fn supersede(state: &State, by: &CheckRunSummary) {
    for open in state.book().open.values_mut() {
        let old = &open.run;
        if old.worktree_id == by.worktree_id
            && old.seq < by.seq
            && old.state == CheckRunState::Queued
            && matches!(old.trigger, CheckTrigger::AfterTurn { .. })
        {
            open.superseded_by.get_or_insert_with(|| by.run_id.clone());
        }
    }
}

/// Ends a stored run that the runner never got. Its row stays, as that of any
/// run that was interrupted.
async fn abandon(edit: Edit<'_>, run: CheckRunSummary) {
    let inner = edit.inner;
    let end = interrupted(run);
    let stored = record(&edit, &end).await;
    drop(edit);
    match stored {
        Ok(pruned) => settled(inner, &end, pruned).await,
        Err(_) => unsettled(inner, end),
    }
}

/// S14 counts stored rows. Supersession and cancellation are asynchronous,
/// so neither frees a place until record() has stored the end under Edit.
fn room(inner: &Inner, workspace: &WorkspaceId) -> bool {
    let book = inner.ws.checks.book();
    let open = book
        .open
        .values()
        .filter(|o| &o.run.workspace_id == workspace);
    let queued = open
        .clone()
        .filter(|o| o.run.state == CheckRunState::Queued)
        .count();
    queued < MAX_QUEUED_RUNS_PER_WORKSPACE
        && open.count() < MAX_QUEUED_RUNS_PER_WORKSPACE + MAX_RUNNER_SLOTS as usize
}

/// Cancels a queued or running run. `false`: the runner doesn't have it.
fn cancel_run(state: &State, id: &CheckRunId) -> bool {
    let mark = |cancelled| {
        let mut book = state.book();
        let open = book.open.get_mut(id)?;
        Some(std::mem::replace(&mut open.cancelled, cancelled))
    };
    // Marked first: the end can be stored before `cancel` returns.
    let Some(before) = mark(true) else {
        return false;
    };
    let cancelled = state.runner().is_some_and(|runner| runner.cancel(id));
    if !cancelled {
        mark(before);
    }
    cancelled
}

async fn cancel(inner: &Arc<Inner>, id: &CheckRunId) -> Result<Value, Failure> {
    validate_id(&id.0, "run_")?;
    if cancel_run(&inner.ws.checks, id) {
        return Ok(Value::Null);
    }
    let known = inner.ws.store.run_ids().await.map_err(store_failure)?;
    Err(if known.contains(id) {
        precondition("The run has already ended")
    } else {
        unknown()
    })
}

async fn list(inner: &Arc<Inner>, worktree: &WorktreeId) -> Result<Value, Failure> {
    validate_id(&worktree.0, "wt_")?;
    if !inner.hub().ws.trees.contains_key(worktree) {
        return Err(unknown());
    }
    let runs = inner.ws.store.runs(worktree).await.map_err(store_failure)?;
    let (mut runs, mut finished): (Vec<_>, Vec<_>) = runs
        .into_iter()
        .partition(|run| !matches!(run.state, CheckRunState::Finished { .. }));
    finished.truncate(CHECK_RUNS_KEPT_PER_WORKTREE);
    runs.append(&mut finished);
    Ok(json!(CheckRunList { runs }))
}

// ---------------------------------------------------------------------------
// Storing and showing a run
// ---------------------------------------------------------------------------

/// Shows a stored run, and the worktree's `checks` when the run is its newest.
/// The caller still holds the `Edit` it was stored under.
fn publish(inner: &Inner, run: &CheckRunSummary) {
    let newest = {
        let mut book = inner.ws.checks.book();
        let seq = book.newest.entry(run.worktree_id.clone()).or_default();
        *seq = (*seq).max(run.seq);
        *seq == run.seq
    };
    let mut hub = inner.hub();
    hub.ws
        .post(ServerMessage::CheckRunUpdated { run: run.clone() });
    if newest
        && let Some(mut worktree) = hub.ws.trees.get(&run.worktree_id).cloned()
        && worktree.checks.as_ref() != Some(&summary(run))
    {
        worktree.checks = Some(summary(run));
        hub.ws.post(ServerMessage::WorktreeUpdated { worktree });
    }
}

fn summary(run: &CheckRunSummary) -> ChecksSummary {
    ChecksSummary {
        run_id: run.run_id.clone(),
        outcome: match &run.state {
            CheckRunState::Finished { outcome } => Some(outcome.clone()),
            _ => None,
        },
        complete: run.complete,
        changed_during_run: run.changed_during_run,
        finished_at_ms: run.finished_at_ms,
    }
}

/// Stores a run's new state, then shows it: to who follows the running check,
/// and to the clients. `Err` changed nothing that anybody can see. Returns
/// the log folders for [`settled`].
async fn record(edit: &Edit<'_>, run: &CheckRunSummary) -> StoreResult<Vec<PathBuf>> {
    let state = &edit.inner.ws.checks;
    let finished = matches!(run.state, CheckRunState::Finished { .. });
    let pruned = if finished {
        edit.store().finish_run(run).await?
    } else {
        edit.store().update_run(run).await?;
        Vec::new()
    };
    {
        let mut book = state.book();
        if finished {
            book.open.remove(&run.run_id);
        } else if let Some(open) = book.open.get_mut(&run.run_id) {
            open.run = run.clone();
        }
    }
    // A check's start is stored before its process exists, so this comes
    // before its first byte.
    state.output.follow(run);
    publish(edit.inner, run);
    Ok(pruned)
}

/// What a stored end leaves to do, once its `Edit` is released.
async fn settled(inner: &Inner, run: &CheckRunSummary, pruned: Vec<PathBuf>) {
    if !matches!(run.state, CheckRunState::Finished { .. }) {
        return;
    }
    // S15: the rows are gone, now the files.
    unlink_logs(inner, pruned);
    // S12: the verdict, or the pruning, may have set or cleared flags. Of any
    // thread in the worktree: what the list shows can be older than the store.
    let threads = inner.hub().members(&run.worktree_id);
    for thread in &threads {
        inner.refresh_thread(thread).await;
    }
}

/// Keeps an end that the store refused for [`settle`].
fn unsettled(inner: &Inner, end: CheckRunSummary) {
    let state = &inner.ws.checks;
    state.book().ends.push(end);
    state.retry_later();
}

/// The run as it ends when something other than itself ended it. A check that
/// was running is `Cancelled`, as an interrupted tool call is in M1.
fn interrupted(run: CheckRunSummary) -> CheckRunSummary {
    ended(run, RunOutcome::Interrupted)
}

fn ended(mut run: CheckRunSummary, outcome: RunOutcome) -> CheckRunSummary {
    for result in &mut run.results {
        match result.status {
            CheckStatus::Pending => result.status = CheckStatus::Skipped,
            CheckStatus::Running => result.status = CheckStatus::Cancelled,
            _ => {}
        }
    }
    run.state = CheckRunState::Finished { outcome };
    run.finished_at_ms = Some(now_ms());
    run
}

/// Stores the ends that the store refused, and lets the runner go on once the
/// store can be written again.
async fn settle(inner: &Arc<Inner>) {
    let state = &inner.ws.checks;
    // A stop waits for the ends that `work` is storing.
    let _settling = state.settling.lock().await;
    if !state.retry.swap(false, Ordering::AcqRel) {
        return;
    }
    // They stay in the book until they are stored: no run starts before
    // (`may_start`), or the runs that still count as running would pile up.
    let ends = state.book().ends.clone();
    for run in ends {
        let stored = match inner.ws.edit(inner).await {
            Ok(edit) => record(&edit, &run).await.map_err(|error| error.to_string()),
            Err((_, message)) => Err(message),
        };
        match stored {
            Ok(pruned) => {
                {
                    let ends = &mut state.book().ends;
                    ends.retain(|end| end.run_id != run.run_id);
                }
                settled(inner, &run, pruned).await;
            }
            Err(error) => eprintln!(
                "atriumd: the end of {:?} isn't stored yet: {error}",
                run.run_id
            ),
        }
    }
    let waiting = !state.book().ends.is_empty();
    if waiting || matches!(inner.store.storage_status(), StorageStatus::ReadOnly { .. }) {
        // Held runs wait for this too.
        state.retry_later();
    } else if inner.phase() != Phase::Stopping {
        wake(inner);
    }
}

// ---------------------------------------------------------------------------
// Automatic runs (S2)
// ---------------------------------------------------------------------------

/// A live session stored a `Completed` turn. With automatic checks off this
/// does nothing at all: not even `atrium.toml` is read (S9).
pub(crate) fn turn_completed(inner: &Inner, thread: &ThreadId, incarnation: u32, turn: u32) {
    let worktree = {
        let hub = inner.hub();
        let Some(Location::Worktree {
            workspace_id,
            worktree_id,
        }) = hub.thread(thread).map(|thread| &thread.location)
        else {
            return;
        };
        if hub
            .ws
            .spaces
            .get(workspace_id)
            .is_none_or(|workspace| !workspace.settings.auto_checks)
        {
            return;
        }
        worktree_id.clone()
    };
    let state = &inner.ws.checks;
    state.book().turns.insert(
        worktree,
        CheckTrigger::AfterTurn {
            thread_id: thread.clone(),
            incarnation,
            turn,
        },
    );
    state.work.notify_one();
}

/// Queues the run of a completed turn, if the configuration wants it. One at
/// a time, so a later turn's run always has the higher `seq`.
async fn automatic(inner: &Arc<Inner>, worktree: WorktreeId, trigger: CheckTrigger) {
    let CheckTrigger::AfterTurn { thread_id, .. } = &trigger else {
        return;
    };
    let thread = Some(thread_id.clone());
    let queued = run_decided(inner, move |inner, decision| async move {
        enqueue(&inner, &worktree, None, thread, trigger, &decision).await?;
        Ok(Value::Null)
    })
    .await;
    match queued {
        // Off, untrusted, or the thread or the worktree is gone: nothing is
        // wanted, and the workspace's summary already says why.
        Ok(_)
        | Err((
            ErrorCode::Precondition
            | ErrorCode::Untrusted
            | ErrorCode::UnknownTarget
            | ErrorCode::UnknownThread,
            _,
        )) => {}
        Err((_, message)) => eprintln!("atriumd: no automatic checks: {message}"),
    }
}

/// The daemon's own work on runs: automatic runs, and what waits for the
/// store. While the daemon drains, a run that has started goes on and no other
/// starts (`may_start`). Holds `Inner` weakly between steps: a start that
/// fails later on must still let go of the lock.
async fn work(inner: Weak<Inner>, mut phase: watch::Receiver<Phase>, work: Arc<Notify>) {
    let mut tick = tokio::time::interval(RETRY_EVERY);
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        tokio::select! {
            // From here on it is `stop_all`'s.
            _ = phase.wait_for(|phase| *phase == Phase::Stopping) => return,
            () = work.notified() => {}
            _ = tick.tick() => {}
        }
        let Some(inner) = inner.upgrade() else { return };
        settle(&inner).await;
        while inner.phase() == Phase::Running {
            let Some((worktree, trigger)) = inner.ws.checks.book().turns.pop_first() else {
                break;
            };
            automatic(&inner, worktree, trigger).await;
        }
    }
}

// ---------------------------------------------------------------------------
// Called by the rest of the daemon
// ---------------------------------------------------------------------------

/// `blocks::recover` found a check's process: what became of it goes into the
/// end of its run.
pub(crate) fn recovered(inner: &Inner, run: &CheckRunId, cleanup: Cleanup) {
    inner.ws.checks.book().killed.insert(run.clone(), cleanup);
}

/// Every run a previous daemon left queued or running is `Interrupted`. A
/// queued one isn't started either: after a restart nothing runs until the
/// user, or a new turn, asks for it.
pub(crate) async fn recover(inner: &Arc<Inner>) -> Result<(), StartError> {
    crate::sessions::recover_starts(inner).await?;
    let state = &inner.ws.checks;
    let data_dir = inner.options.paths.data_dir.canonicalize()?;
    let weak = Arc::downgrade(inner);
    let parts = Parts {
        logs: data_dir.join("checks"),
        data_dir: data_dir.clone(),
        runner: Runner::new(
            RunnerConfig {
                data_dir,
                slots_root: inner.ws.slots_root.clone(),
            },
            Arc::new(sink::Sink(weak.clone())),
            sink::Recorder::new(inner),
        ),
    };
    let _ = state.parts.set(parts);
    for record in inner.ws.store.open_runs().await? {
        let mut run = record.summary;
        let was_running = run
            .results
            .iter()
            .any(|result| result.status == CheckStatus::Running);
        let killed = state.book().killed.remove(&run.run_id);
        if was_running || killed.is_some() {
            // Without a process record nothing says what the check left:
            // what an earlier check left clean isn't an answer.
            run.cleanup = killed;
        }
        // `sweep_logs` removes the folders of what this prunes.
        inner.ws.store.finish_run(&interrupted(run)).await?;
    }
    Ok(())
}

/// S15: the folders whose rows are gone, which a crash between the two left.
pub(crate) async fn sweep_logs(inner: &Arc<Inner>) -> Result<(), StartError> {
    let Some(parts) = inner.ws.checks.parts.get() else {
        return Ok(());
    };
    let kept = inner.ws.store.run_ids().await?;
    let base = parts.logs.clone();
    let swept = tokio::task::spawn_blocking(move || logs::sweep(&base, &kept)).await;
    if let Ok(Err(error)) = swept {
        // What is left is tried again at the next start.
        eprintln!("atriumd: old check logs weren't removed: {error}");
    }
    Ok(())
}

/// The log folders of runs whose rows have just been deleted (S15). Never
/// before: a crash in between leaves orphans, which [`sweep_logs`] removes.
pub(crate) fn unlink_logs(inner: &Inner, dirs: Vec<PathBuf>) {
    let Some(parts) = inner.ws.checks.parts.get().filter(|_| !dirs.is_empty()) else {
        return;
    };
    let base = parts.logs.clone();
    tokio::task::spawn_blocking(move || {
        for dir in dirs {
            let name = dir.file_name().unwrap_or_default();
            if let Err(error) = logs::remove(&base, name) {
                eprintln!("atriumd: a check log wasn't removed: {error}");
            }
        }
    });
}

/// Where the check logs are: agents never read them (S15).
pub(crate) fn logs_dir(inner: &Inner) -> Option<PathBuf> {
    inner.ws.checks.parts.get().map(|parts| parts.logs.clone())
}

/// Called under the `Edit` that stored the settings. Turning automatic checks
/// off cancels the automatic runs that haven't started, so none is left that
/// could start later. `set_slots` also re-asks for held runs.
pub(crate) fn settings_changed(inner: &Inner, ws: &WorkspaceRecord) {
    let state = &inner.ws.checks;
    if !ws.settings.auto_checks {
        let waiting: Vec<CheckRunId> = {
            let book = state.book();
            let automatic = |run: &CheckRunSummary| {
                run.workspace_id == ws.workspace_id
                    && run.state == CheckRunState::Queued
                    && matches!(run.trigger, CheckTrigger::AfterTurn { .. })
            };
            let runs = book.open.values().map(|open| &open.run);
            runs.filter(|run| automatic(run))
                .map(|run| run.run_id.clone())
                .collect()
        };
        for run in &waiting {
            cancel_run(state, run);
        }
    }
    if let Some(runner) = state.runner() {
        runner.set_slots(&ws.workspace_id, ws.settings.runner_slots);
    }
}

/// Call it after a block is gone, whatever removed it.
pub(crate) fn wake(inner: &Inner) {
    if let Some(runner) = inner.ws.checks.runner() {
        runner.wake();
    }
}

/// Ends every run. `workspaces::stop_all` bounds it. The waits of the sink have
/// ended already, with `stop_token`. The runner doesn't wait for the git of a
/// fingerprint that it dropped, so this does: git's row would stay otherwise.
pub(crate) async fn stop_all(inner: &Arc<Inner>) {
    let state = &inner.ws.checks;
    if let Some(runner) = state.runner() {
        runner.shutdown(CHECK_KILL_GRACE).await;
    }
    let _ = state.reading.subscribe().wait_for(|all| *all == 0).await;
    settle(inner).await;
}

/// After discovery, before the socket opens: each worktree's newest run, and
/// the task behind automatic runs and retries.
pub(crate) async fn ready(inner: &Arc<Inner>) -> Result<(), StartError> {
    let state = &inner.ws.checks;
    let trees: Vec<WorktreeId> = inner.hub().ws.trees.keys().cloned().collect();
    for id in trees {
        let Some(run) = inner.ws.store.runs(&id).await?.into_iter().next() else {
            continue;
        };
        state.book().newest.insert(id.clone(), run.seq);
        let mut hub = inner.hub();
        if let Some(mut worktree) = hub.ws.trees.get(&id).cloned() {
            worktree.checks = Some(summary(&run));
            hub.ws.post(ServerMessage::WorktreeUpdated { worktree });
        }
    }
    tokio::spawn(work(
        Arc::downgrade(inner),
        inner.phase.subscribe(),
        state.work.clone(),
    ));
    Ok(())
}

/// Called under the hub lock. Pure decision only, no I/O or locks.
pub(crate) fn should_notify(
    feed: &crate::hub::WorkspaceFeed,
    previous: &ThreadSummary,
    next: &ThreadSummary,
    focused: bool,
    last_ms: Option<u64>,
    now_ms: u64,
) -> bool {
    let Location::Worktree { workspace_id, .. } = &next.location else {
        return false;
    };
    atrium_core::attention::should_notify_checks_failed(
        previous.checks_failed.as_ref(),
        next.checks_failed.as_ref(),
        feed.spaces
            .get(workspace_id)
            .is_some_and(|workspace| workspace.settings.notify_checks_failed),
        focused,
        last_ms,
        now_ms,
    )
}
