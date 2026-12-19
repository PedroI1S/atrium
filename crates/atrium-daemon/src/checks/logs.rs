//! Check output: the stored logs (S15) and what is being written now. The
//! runner writes the files; this removes and opens them, and passes live
//! output on.
use std::collections::{HashMap, HashSet};
use std::ffi::OsStr;
use std::fs::{self, File, OpenOptions};
use std::io;
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use atrium_protocol::checks::*;
use atrium_protocol::limits::{MAX_STREAM_QUEUE_BYTES, STREAM_FRAME_BYTES};
use tokio::sync::broadcast;

use crate::workspaces::{invalid, unknown, validate_id};
use crate::{Failure, Inner, failure, store_failure};

// ---------------------------------------------------------------------------
// Files
// ---------------------------------------------------------------------------

/// `checks` itself must be the daemon's own folder: through a link, removing
/// a run's logs would remove something else.
fn own_folder(base: &Path) -> io::Result<bool> {
    match fs::symlink_metadata(base) {
        Ok(found) if found.is_dir() => Ok(true),
        Ok(_) => Err(io::Error::other("the checks folder isn't a folder")),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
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
    if !is_run(run) || !own_folder(base)? {
        return Ok(());
    }
    let path = base.join(run);
    let removed = match fs::symlink_metadata(&path) {
        Ok(found) if found.is_dir() => fs::remove_dir_all(&path),
        Ok(_) => fs::remove_file(&path),
        Err(error) => Err(error),
    };
    match removed {
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
        _ => Ok(()),
    }
}

/// Removes every run folder that no row in `kept` names. Anything whose name
/// isn't a run's is left alone. One that can't be removed doesn't keep the
/// others; the first error is returned.
pub(super) fn sweep(base: &Path, kept: &HashSet<CheckRunId>) -> io::Result<()> {
    if !own_folder(base)? {
        return Ok(());
    }
    let mut result = Ok(());
    for entry in fs::read_dir(base)? {
        let removed = entry.and_then(|entry| {
            let name = entry.file_name();
            let known = name
                .to_str()
                .is_some_and(|name| kept.contains(&CheckRunId(name.into())));
            if known { Ok(()) } else { remove(base, &name) }
        });
        result = result.and(removed);
    }
    result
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

/// Subscribes first and reads the store second, so a check that ends in
/// between is found in one of the two.
#[allow(dead_code)]
pub(crate) async fn output(
    inner: &Arc<Inner>,
    run: &CheckRunId,
    position: u32,
) -> Result<Output, Failure> {
    use atrium_protocol::wire::ErrorCode;
    validate_id(&run.0, "run_")?;
    let state = &inner.ws.checks;
    if let Some(live) = state.output.subscribe(run, position) {
        return Ok(Output::Live(live));
    }
    // The store finds runs by worktree only.
    let trees: Vec<_> = inner.hub().ws.trees.keys().cloned().collect();
    let mut found = None;
    for tree in trees {
        let runs = inner.ws.store.runs(&tree).await.map_err(store_failure)?;
        found = runs.into_iter().find(|stored| stored.run_id == *run);
        if found.is_some() {
            break;
        }
    }
    let result = found
        .ok_or_else(unknown)?
        .results
        .into_iter()
        .nth(position as usize)
        .ok_or_else(|| invalid("No such check in this run"))?;
    if matches!(
        result.status,
        CheckStatus::Pending | CheckStatus::Running | CheckStatus::Skipped
    ) {
        return Err(failure(
            ErrorCode::Precondition,
            "The check has no output to show",
        ));
    }
    let base = super::logs_dir(inner).ok_or_else(unknown)?;
    let log = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(base.join(&run.0).join(format!("{position}.log")))
        .and_then(|file| {
            if file.metadata()?.is_file() {
                Ok(file)
            } else {
                Err(io::Error::other("not a file"))
            }
        })
        .map_err(|error| {
            failure(
                ErrorCode::Precondition,
                format!("The log can't be read: {error}"),
            )
        })?;
    Ok(Output::Stored { log, result })
}
