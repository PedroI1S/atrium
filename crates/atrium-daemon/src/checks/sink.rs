//! What the runner asks of the daemon. Every future here runs in the runner's
//! own tasks, so no client can drop one.
use std::path::Path;
use std::sync::{Arc, Weak};
use std::time::{Duration, Instant};

use atrium_checks::{RunSink, StartDecision};
use atrium_core::StorageStatus;
use atrium_git::GitCtx;
use atrium_host::BoxFuture;
use atrium_host::supervise::{ProcessId, ProcessIdentity, ProcessOwner, ProcessRecorder};
use atrium_protocol::checks::*;
use atrium_protocol::workspace::{WorktreeId, WorktreeState};

use super::{interrupted, store};
use crate::blocks::{self, Action};
use crate::{Failure, Inner, Phase};

/// One look at the whole tree, before and after a run. Past it the run says
/// it can't tell whether the tree changed (`changed_during_run: None`).
const FINGERPRINT_DEADLINE: Duration = Duration::from_secs(60);

pub(super) struct Sink(pub(super) Weak<Inner>);

fn gone() -> String {
    "The daemon has stopped".into()
}

/// S2's three questions, right before the run starts.
async fn may_start(
    inner: &Arc<Inner>,
    worktree: &WorktreeId,
    slot: u32,
    sha256: &str,
) -> Result<StartDecision, Failure> {
    let reject = |message: &str| {
        Ok(StartDecision::Reject {
            message: message.into(),
        })
    };
    // Draining or stopping: no new run. The stop ends it as `Interrupted`.
    if inner.phase() != Phase::Running {
        return Ok(StartDecision::Hold);
    }
    let edit = inner.ws.edit(inner).await?;
    let Some(tree) = inner.hub().ws.trees.get(worktree).cloned() else {
        return reject("the worktree is gone");
    };
    if tree.state != WorktreeState::Ready {
        return reject("the worktree isn't ready");
    }
    let workspace = edit.workspace(&tree.workspace_id).await?;
    let trusted = workspace
        .roots
        .iter()
        .find(|root| root.root_id == tree.root_id)
        .and_then(|root| root.trusted_sha256.as_deref());
    if trusted != Some(sha256) {
        return reject("configuration changed since it was queued");
    }
    let run = Action::Run(&tree.workspace_id, &tree.root_id, worktree, slot);
    if blocks::check(inner, run).is_err() {
        // `blocks::acknowledge` wakes the runner.
        return Ok(StartDecision::Hold);
    }
    if matches!(inner.store.storage_status(), StorageStatus::ReadOnly { .. }) {
        inner.ws.checks.retry_later();
        return Ok(StartDecision::Hold);
    }
    Ok(StartDecision::Start)
}

/// The end to store. Only a run the user cancelled is `Cancelled`.
pub(super) fn honest(inner: &Inner, mut run: CheckRunSummary) -> CheckRunSummary {
    if let CheckRunState::Finished { outcome } = &mut run.state
        && let Some(open) = inner.ws.checks.book().open.get(&run.run_id)
        && !open.cancelled
        && match outcome {
            RunOutcome::Cancelled => inner.phase() != Phase::Running,
            RunOutcome::Error { .. } => open.stopped,
            _ => false,
        }
    {
        *outcome = RunOutcome::Interrupted;
    }
    run
}

impl RunSink for Sink {
    fn may_start(
        &self,
        _: &CheckRunId,
        worktree: &WorktreeId,
        slot: u32,
        config_sha256: &str,
    ) -> BoxFuture<'_, StartDecision> {
        let (worktree, sha256) = (worktree.clone(), config_sha256.to_owned());
        Box::pin(async move {
            let Some(inner) = self.0.upgrade() else {
                return StartDecision::Hold;
            };
            may_start(&inner, &worktree, slot, &sha256)
                .await
                .unwrap_or_else(|(_, message)| {
                    // It couldn't be decided: asked again soon.
                    eprintln!("atriumd: a check run waits: {message}");
                    inner.ws.checks.retry_later();
                    StartDecision::Hold
                })
        })
    }

    fn updated(&self, run: &CheckRunSummary) -> BoxFuture<'_, Result<(), String>> {
        let run = run.clone();
        Box::pin(async move {
            let inner = self.0.upgrade().ok_or_else(gone)?;
            let state = &inner.ws.checks;
            let mut run = honest(&inner, run);
            if let Some(open) = state.book().open.get(&run.run_id) {
                // The runner's own clock, a moment after the stored one.
                run.queued_at_ms = open.run.queued_at_ms;
            }
            // Before the runner hears of it, and so before the first byte.
            state.output.follow(&run);
            let Err(error) = store(&inner, &run).await else {
                return Ok(());
            };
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
            state.output.follow(&end);
            state.book().ends.push(end);
            state.retry_later();
            Err(error)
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
            let root = inner
                .hub()
                .ws
                .trees
                .get(&worktree)
                .map(|tree| tree.root_id.clone())
                .ok_or("the worktree is gone")?;
            let ctx = GitCtx {
                owner: ProcessOwner::Git {
                    op: None,
                    root: Some(root),
                    worktree: Some(worktree),
                    path: path.clone(),
                },
                deadline: Instant::now() + FINGERPRINT_DEADLINE,
                cancel: inner.ws.checks.stop.clone(),
            };
            crate::workspaces::git_read(&inner)
                .tree_fingerprint(&ctx, &path)
                .await
                .map_err(|error| error.to_string())
        })
    }
}

/// `blocks::Recorder`, which refuses every process once the daemon is
/// stopping. A run that ends on that is `Interrupted`, not a failed check.
pub(super) struct Recorder {
    inner: Weak<Inner>,
    blocks: Arc<blocks::Recorder>,
}

impl Recorder {
    pub(super) fn new(inner: &Arc<Inner>) -> Arc<Self> {
        Arc::new(Self {
            inner: Arc::downgrade(inner),
            blocks: blocks::Recorder::new(inner, None),
        })
    }
}

impl ProcessRecorder for Recorder {
    fn intent(&self, owner: &ProcessOwner) -> BoxFuture<'_, Result<ProcessId, String>> {
        let owner = owner.clone();
        Box::pin(async move {
            let refused = match self.blocks.intent(&owner).await {
                Ok(id) => return Ok(id),
                Err(refused) => refused,
            };
            if let ProcessOwner::CheckRun { run, .. } = &owner
                && let Some(inner) = self.inner.upgrade()
                && inner.phase() == Phase::Stopping
            {
                if let Some(open) = inner.ws.checks.book().open.get_mut(run) {
                    open.stopped = true;
                }
                return Err("The daemon is stopping".into());
            }
            Err(refused)
        })
    }

    fn confirm(
        &self,
        id: ProcessId,
        identity: &ProcessIdentity,
    ) -> BoxFuture<'_, Result<(), String>> {
        self.blocks.confirm(id, identity)
    }

    fn clear(&self, id: ProcessId) -> BoxFuture<'_, ()> {
        self.blocks.clear(id)
    }

    fn unverified(&self, id: ProcessId, message: &str) -> BoxFuture<'_, ()> {
        self.blocks.unverified(id, message)
    }
}
