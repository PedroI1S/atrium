//! Check output: the stored logs (S15) and what is being written now. The
//! runner writes the files; this removes and opens them, and passes live
//! output on.
use std::collections::{HashMap, HashSet};
use std::ffi::OsStr;
use std::fs::File;
use std::io;
use std::os::unix::fs::MetadataExt;
use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Instant;

use atrium_protocol::checks::*;
use atrium_protocol::limits::{MAX_STREAM_QUEUE_BYTES, STREAM_FRAME_BYTES};
use tokio::sync::broadcast;

use super::files;
use crate::workspaces::{disk, invalid, unknown, validate_id};
use crate::{Failure, Inner, failure, store_failure};

// ---------------------------------------------------------------------------
// Files
// ---------------------------------------------------------------------------

/// `checks` itself, unless there is none yet. Through a link, removing a run's
/// logs would remove something else.
fn base_folder(base: &Path) -> io::Result<Option<File>> {
    match files::folder(base) {
        Ok(base) => Ok(Some(base)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

fn is_run(name: &OsStr) -> bool {
    name.to_str()
        .is_some_and(|name| validate_id(name, "run_").is_ok())
}

/// Removes one run's folder. Links inside it, or in its place, are removed
/// and never followed. A folder that is gone is fine.
pub(super) fn remove(base: &Path, run: &OsStr) -> io::Result<()> {
    match base_folder(base)? {
        Some(base) if is_run(run) => files::remove(&base, run),
        _ => Ok(()),
    }
}

/// Removes every run folder that no row in `kept` names. Anything whose name
/// isn't a run's is left alone. One that can't be removed doesn't keep the
/// others; the first error is returned.
pub(super) fn sweep(base: &Path, kept: &HashSet<CheckRunId>) -> io::Result<()> {
    let Some(base) = base_folder(base)? else {
        return Ok(());
    };
    let mut result = Ok(());
    for name in files::names(&base)? {
        let known = name
            .to_str()
            .is_some_and(|name| kept.contains(&CheckRunId(name.into())));
        if is_run(&name) && !known {
            result = result.and(files::remove(&base, &name));
        }
    }
    result
}

/// A check's log as the runner wrote it, and nothing that was put in its
/// place.
fn open_log(base: &Path, run: &CheckRunId, position: u32) -> io::Result<File> {
    let base = files::folder(base)?;
    files::private(&base)?;
    let folder = files::folder_in(&base, &run.0)?;
    files::private(&folder)?;
    let (log, found) = files::file_in(&folder, &format!("{position}.log"))?;
    if found.mode() & 0o7777 != 0o600 || found.nlink() != 1 {
        return Err(io::Error::other("not the log that was written"));
    }
    Ok(log)
}

// ---------------------------------------------------------------------------
// Live output
// ---------------------------------------------------------------------------

type Chunk = Arc<[u8]>;

/// The running checks' output. A follower that doesn't keep up loses its
/// place (`broadcast`'s `Lagged`), and the check never waits for one.
#[derive(Default)]
pub(super) struct Live(Mutex<HashMap<(CheckRunId, u32), broadcast::Sender<Chunk>>>);

impl Live {
    fn checks(&self) -> MutexGuard<'_, HashMap<(CheckRunId, u32), broadcast::Sender<Chunk>>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Opens the channel of the check that is about to run, and closes those
    /// of checks that aren't running any more. The runner has written a
    /// check's log before it says that the check is done.
    pub(super) fn follow(&self, run: &CheckRunSummary) {
        let running = |position: u32| {
            !matches!(run.state, CheckRunState::Finished { .. })
                && run
                    .results
                    .get(position as usize)
                    .is_some_and(|result| result.status == CheckStatus::Running)
        };
        let mut checks = self.checks();
        checks.retain(|(id, position), _| *id != run.run_id || running(*position));
        for position in (0..run.results.len() as u32).filter(|position| running(*position)) {
            checks
                .entry((run.run_id.clone(), position))
                .or_insert_with(|| {
                    broadcast::channel(MAX_STREAM_QUEUE_BYTES / STREAM_FRAME_BYTES).0
                });
        }
    }

    pub(super) fn subscribe(
        &self,
        run: &CheckRunId,
        position: u32,
    ) -> Option<broadcast::Receiver<Chunk>> {
        let checks = self.checks();
        let sender = checks.get(&(run.clone(), position))?;
        Some(sender.subscribe())
    }

    pub(super) fn push(&self, run: &CheckRunId, position: u32, bytes: &[u8]) {
        let checks = self.checks();
        if let Some(sender) = checks.get(&(run.clone(), position))
            && sender.receiver_count() > 0
        {
            for chunk in bytes.chunks(STREAM_FRAME_BYTES) {
                let _ = sender.send(chunk.into());
            }
        }
    }
}

/// What `OpenCheckOutput` streams (M2S1-07b).
#[allow(dead_code)]
pub(crate) enum Output {
    /// From now on, in chunks of at most one frame. It closes when the check
    /// is done: then `OutputEnded`. `Lagged` ends the stream.
    Live(broadcast::Receiver<Chunk>),
    /// A check that is done. The file holds the first
    /// `CHECK_OUTPUT_HEAD_BYTES`, then the tail; `result.dropped_bytes` were
    /// left out between them. Open, it outlives pruning.
    Stored { log: File, result: CheckResult },
}

/// The stored result of one check.
async fn result(
    inner: &Inner,
    run: &CheckRunId,
    position: u32,
    until: Instant,
) -> Result<CheckResult, Failure> {
    // The store finds runs by worktree only.
    let trees: Vec<_> = inner.hub().ws.trees.keys().cloned().collect();
    for tree in trees {
        if Instant::now() >= until {
            return Err(crate::workspaces::deadline());
        }
        let runs = tokio::select! {
            biased;
            () = inner.ws.stop_token().cancelled() => return Err(crate::blocks::stopping()),
            () = tokio::time::sleep_until(until.into()) => return Err(crate::workspaces::deadline()),
            runs = inner.ws.store.runs(&tree) => runs.map_err(store_failure)?,
        };
        if let Some(stored) = runs.into_iter().find(|stored| stored.run_id == *run) {
            return stored
                .results
                .into_iter()
                .nth(position as usize)
                .ok_or_else(|| invalid("No such check in this run"));
        }
    }
    Err(unknown())
}

/// A check's channel is open from right after its start is stored until right
/// after its result is. A look that falls between the two steps is taken
/// again under `Edit`, which is held across both. `until` is the command's.
#[allow(dead_code)]
pub(crate) async fn output(
    inner: &Arc<Inner>,
    run: &CheckRunId,
    position: u32,
    until: Instant,
) -> Result<Output, Failure> {
    use atrium_protocol::wire::ErrorCode;
    validate_id(&run.0, "run_")?;
    let live = || inner.ws.checks.output.subscribe(run, position);
    if let Some(live) = live() {
        return Ok(Output::Live(live));
    }
    let mut found = result(inner, run, position, until).await?;
    if found.status == CheckStatus::Running {
        let edit = inner.ws.edit_until(inner, until).await?;
        if let Some(live) = live() {
            return Ok(Output::Live(live));
        }
        // A position never runs twice. Its result is now final or pruned.
        drop(edit);
        found = result(inner, run, position, until).await?;
    }
    if matches!(
        found.status,
        CheckStatus::Pending | CheckStatus::Running | CheckStatus::Skipped
    ) {
        return Err(failure(
            ErrorCode::Precondition,
            "The check has no output to show",
        ));
    }
    let base = super::logs_dir(inner).ok_or_else(unknown)?;
    let run = run.clone();
    let log = disk(inner.ws.stop_token(), until, move || {
        open_log(&base, &run, position).map_err(|error| {
            let why = format!("The log can't be read: {error}");
            failure(ErrorCode::Precondition, why)
        })
    })
    .await?;
    Ok(Output::Stored { log, result: found })
}
