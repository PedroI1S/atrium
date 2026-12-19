//! Check runs: the daemon's `RunSink`, trust, automatic runs and the inbox
//! (contract `m2-stage1.md` §3.4, S2, S8, S12, S15).
//!
//! **Order.** A run is stored, handed to the runner and published under one
//! `Edit`, so `seq` is also the runner's order and nobody is told about a run
//! that can't be cancelled yet. `Runner::enqueue` is synchronous: it never
//! waits for the sink, whose own steps take `Edit` after us.
//!
//! **Ends.** A run's end is stored as the runner reported it, except that a
//! run the daemon's stop cut short is `Interrupted`, not `Cancelled`: nobody
//! cancelled it. An end the store refuses is kept and tried again
//! ([`settle`]); if the daemon goes first, [`recover`] ends it at the next
//! start.

mod logs;
mod sink;
#[cfg(test)]
pub(crate) mod tests;

use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError, Weak};
use std::time::{Duration, Instant};

use atrium_checks::{AtriumToml, RunRequest, Runner, RunnerConfig};
use atrium_core::{RunRecord, StorageStatus, WorkspaceRecord};
use atrium_host::supervise::CancelToken;
use atrium_protocol::checks::*;
use atrium_protocol::limits::*;
use atrium_protocol::thread::{Cleanup, Location, ThreadId, ThreadSummary};
use atrium_protocol::wire::{DaemonCommand, ErrorCode, ServerMessage};
use atrium_protocol::workspace::*;
use serde_json::{Value, json};
use tokio::sync::{Notify, watch};

use crate::workspaces::{self, Edit, available, invalid, new_id, unknown, validate_id};
use crate::{Failure, Inner, Phase, StartError, failure, now_ms, store_failure};

/// How often a refused store write or a held run is tried again while the
/// store doesn't take it. `upkeep::watch_storage` looks as often.
const RETRY_EVERY: Duration = Duration::from_secs(2);

/// Built in [`recover`], before anything can ask for a run. The state is made
/// before `Inner` exists, and the sink and the recorder point back at it, so
/// they hold it weakly.
struct Parts {
    runner: Runner,
    /// `<canonical data dir>/checks` (S15).
    logs: PathBuf,
}

/// A run the store doesn't have finished yet.
struct Open {
    /// As last stored.
    run: CheckRunSummary,
    /// The user cancelled it.
    cancelled: bool,
    /// The daemon's stop refused it a process.
    stopped: bool,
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
    work: Arc<Notify>,
    /// Ends the fingerprints that are being taken.
    stop: CancelToken,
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
    workspaces::run_command(inner, move |inner, until| async move {
        match command {
            DaemonCommand::RunChecks {
                worktree_id,
                checks,
                thread_id,
            } => {
                let trigger = CheckTrigger::Manual;
                let run = enqueue(&inner, &worktree_id, checks, thread_id, trigger, until).await?;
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

fn ready_tree(inner: &Inner, id: &WorktreeId) -> Result<WorktreeSummary, Failure> {
    validate_id(&id.0, "wt_")?;
    let tree = inner.hub().ws.trees.get(id).cloned().ok_or_else(unknown)?;
    if tree.state != WorktreeState::Ready {
        return Err(precondition("The worktree isn't ready"));
    }
    Ok(tree)
}

/// The names to run, in file order, and whether that is every check (§3.7).
fn select(toml: &AtriumToml, names: Option<&[String]>) -> Result<(Vec<String>, bool), Failure> {
    let all = || toml.checks.iter().map(|check| &check.name);
    // With nothing to run, "every check passed" would be a verdict on nothing.
    if toml.checks.is_empty() {
        return Err(precondition("atrium.toml has no checks"));
    }
    if let Some(names) = names
        && let Some(_unknown) = names.iter().find(|name| !all().any(|known| known == *name))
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

/// S2. Everything the run depends on is read and decided under the `Edit`
/// that stores it: the file's current bytes, their trust, the settings, the
/// worktree and the room in the queue.
async fn enqueue(
    inner: &Arc<Inner>,
    worktree: &WorktreeId,
    names: Option<Vec<String>>,
    thread_id: Option<ThreadId>,
    trigger: CheckTrigger,
    until: Instant,
) -> Result<CheckRunSummary, Failure> {
    let asked = ready_tree(inner, worktree)?;
    if names
        .as_ref()
        .is_some_and(|names| names.is_empty() || names.len() > MAX_CHECKS_PER_ROOT)
    {
        return Err(invalid("Invalid selection of checks"));
    }
    let (edit, loaded) =
        workspaces::config::current(inner, &asked.workspace_id, &asked.root_id, until)
            .await
            .map_err(|(code, message)| match code {
                // The request is fine: it is the checkout that can't be read.
                ErrorCode::Invalid => precondition(&message),
                _ => (code, message),
            })?;
    let tree = ready_tree(inner, worktree)?;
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
    if room(inner, &tree, after_turn) == 0 {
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
    available(inner, until)?;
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
    start(&edit, &run, record, &tree.path, &root.path).await?;
    publish(inner, &run);
    Ok(run)
}

/// Places left in the workspace's queue, not counting the automatic runs that
/// this one would replace. Decided before the run is stored. What the store
/// has queued is never less than what the runner has, so it can't refuse.
fn room(inner: &Inner, tree: &WorktreeSummary, after_turn: bool) -> usize {
    let queued = inner
        .ws
        .checks
        .book()
        .open
        .values()
        .filter(|open| {
            open.run.workspace_id == tree.workspace_id
                && open.run.state == CheckRunState::Queued
                && !(after_turn
                    && open.run.worktree_id == tree.worktree_id
                    && matches!(open.run.trigger, CheckTrigger::AfterTurn { .. }))
        })
        .count();
    MAX_QUEUED_RUNS_PER_WORKSPACE.saturating_sub(queued)
}

/// Hands a stored run to the runner, still under its `Edit`.
async fn start(
    edit: &Edit<'_>,
    run: &CheckRunSummary,
    record: RunRecord,
    worktree_path: &str,
    root_path: &str,
) -> Result<(), Failure> {
    let state = &edit.inner.ws.checks;
    state.book().open.insert(
        run.run_id.clone(),
        Open {
            run: run.clone(),
            cancelled: false,
            stopped: false,
        },
    );
    let request = RunRequest {
        run_id: run.run_id.clone(),
        seq: run.seq,
        workspace_id: run.workspace_id.clone(),
        worktree_id: run.worktree_id.clone(),
        thread_id: run.thread_id.clone(),
        worktree_path: worktree_path.into(),
        root_path: root_path.into(),
        trigger: run.trigger.clone(),
        selected: record.selected,
        complete: run.complete,
        config: record.config,
    };
    if state
        .runner()
        .is_some_and(|runner| runner.enqueue(request).is_ok())
    {
        return Ok(());
    }
    // `room` left a place, so the runner is closed: the daemon is stopping.
    // Nobody was told about the run. If its end can't be stored, the next
    // start stores it.
    state.book().open.remove(&run.run_id);
    let _ = edit.store().finish_run(&interrupted(run.clone())).await;
    Err(failure(ErrorCode::Busy, "Daemon stopping"))
}

async fn cancel(inner: &Arc<Inner>, id: &CheckRunId) -> Result<Value, Failure> {
    validate_id(&id.0, "run_")?;
    let state = &inner.ws.checks;
    let mark = |cancelled| {
        let mut book = state.book();
        book.open
            .get_mut(id)
            .map(|open| std::mem::replace(&mut open.cancelled, cancelled))
    };
    // Marked first: the end can be stored before `cancel` returns.
    if let Some(before) = mark(true) {
        if state.runner().is_some_and(|runner| runner.cancel(id)) {
            return Ok(Value::Null);
        }
        mark(before);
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

/// Stores a run's new state, then shows it. `Err` changed nothing a client
/// can see.
async fn store(inner: &Arc<Inner>, run: &CheckRunSummary) -> Result<(), String> {
    let state = &inner.ws.checks;
    let finished = matches!(run.state, CheckRunState::Finished { .. });
    let pruned = {
        let edit = inner.ws.edit(inner).await.map_err(|error| error.1)?;
        let stored = if finished {
            edit.store().finish_run(run).await
        } else {
            edit.store().update_run(run).await.map(|()| Vec::new())
        };
        let pruned = stored.map_err(|error| error.to_string())?;
        {
            let mut book = state.book();
            if finished {
                book.open.remove(&run.run_id);
            } else if let Some(open) = book.open.get_mut(&run.run_id) {
                open.run = run.clone();
            }
        }
        publish(inner, run);
        pruned
    };
    if finished {
        // S15: the rows are gone, now the files.
        unlink_logs(inner, pruned);
        // S12: the verdict, or the pruning, may have set or cleared flags.
        let threads: Vec<ThreadId> = {
            let hub = inner.hub();
            let flagged = |id: &ThreadId| {
                run.thread_id.as_ref() == Some(id)
                    || hub
                        .thread(id)
                        .is_some_and(|thread| thread.checks_failed.is_some())
            };
            let members = hub.members(&run.worktree_id);
            members.into_iter().filter(flagged).collect()
        };
        for thread in &threads {
            inner.refresh_thread(thread).await;
        }
    }
    Ok(())
}

/// The run as it ends when something other than itself ended it. A check that
/// was running is `Cancelled`, as an interrupted tool call is in M1.
fn interrupted(mut run: CheckRunSummary) -> CheckRunSummary {
    for result in &mut run.results {
        match result.status {
            CheckStatus::Pending => result.status = CheckStatus::Skipped,
            CheckStatus::Running => result.status = CheckStatus::Cancelled,
            _ => {}
        }
    }
    run.state = CheckRunState::Finished {
        outcome: RunOutcome::Interrupted,
    };
    run.finished_at_ms = Some(now_ms());
    run
}

/// Stores the ends that the store refused, and lets the runner go on once the
/// store can be written again.
async fn settle(inner: &Arc<Inner>) {
    let state = &inner.ws.checks;
    if !state.retry.swap(false, Ordering::AcqRel) {
        return;
    }
    let ends = std::mem::take(&mut state.book().ends);
    for run in ends {
        if let Err(error) = store(inner, &run).await {
            eprintln!(
                "atriumd: the end of {:?} isn't stored yet: {error}",
                run.run_id
            );
            state.book().ends.push(run);
            state.retry_later();
        }
    }
    if matches!(inner.store.storage_status(), StorageStatus::ReadOnly { .. }) {
        // Held runs wait for this too.
        state.retry_later();
    } else if inner.phase() == Phase::Running {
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
    let queued = workspaces::run_command(inner, move |inner, until| async move {
        enqueue(&inner, &worktree, None, thread, trigger, until).await?;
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

/// The daemon's own work on runs: automatic runs, what waits for the store,
/// and their end as soon as the daemon is asked to stop. From then on no
/// process starts, so a run could only fail. Holds `Inner` weakly between
/// steps: a start that fails later on must still let go of the lock.
async fn work(inner: Weak<Inner>, mut phase: watch::Receiver<Phase>, work: Arc<Notify>) {
    let mut tick = tokio::time::interval(RETRY_EVERY);
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        let running = tokio::select! {
            changed = phase.wait_for(|phase| *phase != Phase::Running) => {
                drop(changed);
                false
            }
            () = work.notified() => true,
            _ = tick.tick() => true,
        };
        let Some(inner) = inner.upgrade() else { return };
        if !running {
            // `workspaces::stop_all` asks again and waits within its bound.
            let _ = tokio::time::timeout(COMMAND_DEADLINE, stop_all(&inner)).await;
            return;
        }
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
    let state = &inner.ws.checks;
    let data_dir = inner.options.paths.data_dir.canonicalize()?;
    let weak = Arc::downgrade(inner);
    let parts = Parts {
        logs: data_dir.join("checks"),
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

/// `set_slots` also re-asks for held runs.
pub(crate) fn settings_changed(inner: &Inner, ws: &WorkspaceRecord) {
    if let Some(runner) = inner.ws.checks.runner() {
        runner.set_slots(&ws.workspace_id, ws.settings.runner_slots);
    }
}

/// Call it after a block is gone, whatever removed it.
pub(crate) fn wake(inner: &Inner) {
    if let Some(runner) = inner.ws.checks.runner() {
        runner.wake();
    }
}

/// Ends every run. `workspaces::stop_all` bounds it.
pub(crate) async fn stop_all(inner: &Arc<Inner>) {
    let state = &inner.ws.checks;
    state.stop.cancel();
    if let Some(runner) = state.runner() {
        runner.shutdown(CHECK_KILL_GRACE).await;
    }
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
