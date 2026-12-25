//! Checks (M2 stage 1 contract `m2-stage1.md` §3.5, §3.7, S2, S8, S13, S15).
//!
//! **Declarations are the contract's; bodies (and private fields) are
//! M2S1-03's.** Changes go through `docs/agents/change-requests.md`.
//!
//! - [`parse`] reads the `atrium.toml` grammar of §3.7. `CheckDef` and
//!   `RunConfig` are `atrium_protocol::checks` types.
//! - [`Runner`] runs queued runs, one per build-folder slot, through a
//!   [`RunSink`] the daemon implements. It writes the check logs itself.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use atrium_host::BoxFuture;
use atrium_host::supervise::ProcessRecorder;
use atrium_protocol::checks::{CheckDef, CheckRunId, CheckRunSummary, CheckTrigger, RunConfig};
use atrium_protocol::git::MergeMode;
use atrium_protocol::thread::ThreadId;
use atrium_protocol::workspace::{ConfigError, RunAfter, WorkspaceId, WorktreeId};

/// A parsed `atrium.toml` (§3.7).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AtriumToml {
    /// File order.
    pub checks: Vec<CheckDef>,
    pub run_after: RunAfter,
    pub fail_fast: bool,
    pub prepare: Option<CheckDef>,
    pub env: Vec<(String, String)>,
    pub worktree: WorktreeConfig,
    pub merge: MergeMode,
    /// Stage-2 keys and unknown top-level tables.
    pub notices: Vec<String>,
}

/// `[worktree]`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorktreeConfig {
    pub dir: Option<String>,
    /// Default `atrium/`.
    pub branch_prefix: String,
    pub base: Option<String>,
}

/// §3.7. `Err` holds at most `MAX_CONFIG_ERRORS` errors.
pub fn parse(text: &str) -> Result<AtriumToml, Vec<ConfigError>> {
    parser::parse(text)
}

/// Lowercase hex SHA-256.
pub fn sha256_hex(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    format!("{:x}", Sha256::digest(bytes))
}

/// The frozen snapshot a run executes (S2).
pub fn run_config(toml: &AtriumToml, sha256: &str) -> RunConfig {
    RunConfig {
        sha256: sha256.to_owned(),
        checks: toml.checks.clone(),
        prepare: toml.prepare.clone(),
        fail_fast: toml.fail_fast,
        env: toml.env.clone(),
    }
}

mod parser;
mod runner;

/// A run, already stored by the daemon (persist before enqueue).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunRequest {
    pub run_id: CheckRunId,
    pub seq: u64,
    pub workspace_id: WorkspaceId,
    pub worktree_id: WorktreeId,
    pub thread_id: Option<ThreadId>,
    pub worktree_path: PathBuf,
    pub root_path: PathBuf,
    pub trigger: CheckTrigger,
    pub selected: Vec<String>,
    pub complete: bool,
    pub config: RunConfig,
}

/// `RunSink::may_start`'s answer. `Hold` keeps a queued run queued, and a
/// running one running without a process, until [`Runner::wake`]; `Reject`
/// finishes it `Error`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StartDecision {
    Start,
    Hold,
    Reject { message: String },
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum RunError {
    #[error("the workspace's queue is full")]
    QueueFull,
}

/// Where the runner keeps its files.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunnerConfig {
    /// The canonical Atrium data dir: logs at
    /// `<data_dir>/checks/<run_id>/<position>.log` (S15); hashed into slot
    /// names (S8).
    pub data_dir: PathBuf,
    /// `<cache>/atrium` (S8): slots at `<slots_root>/<12 hex>/<n>`.
    pub slots_root: PathBuf,
}

/// Implemented by the daemon.
pub trait RunSink: Send + Sync {
    /// Order per run, each awaited before the next: `may_start` →
    /// `fingerprint` (before) → `updated(Running)` → [per check:
    /// `updated(check Running)` → `output`* → `updated(check done)`] →
    /// `fingerprint` (after) → `updated(Finished)`.
    ///
    /// A failed `updated` pauses the runner. After the pause, `may_start` is
    /// asked again before the next check process (`prepare` included) of a run
    /// whose `Start` was asked for before it, also of a running one. For a
    /// running run, `Hold` keeps it running, in its slot, without a process or
    /// a process record, until `wake`; a cancel or `shutdown` ends the wait.
    /// `Reject` ends its current check and the run as `Error`. No
    /// `fingerprint` (after) if the run started no check process.
    fn may_start(
        &self,
        run: &CheckRunId,
        worktree: &WorktreeId,
        slot: u32,
        config_sha256: &str,
    ) -> BoxFuture<'_, StartDecision>;
    /// `Ok` only once persisted. `Err`: the runner stops the run's processes
    /// (S13), starts nothing more until `wake`, and leaves the stored row as
    /// it was; recovery finishes it `Interrupted`.
    fn updated(&self, run: &CheckRunSummary) -> BoxFuture<'_, Result<(), String>>;
    /// Live output only (the runner writes the log itself, S15). Never
    /// blocks: in order per check; the daemon drops it for lagging streams.
    fn output(&self, run: &CheckRunId, position: u32, bytes: &[u8]);
    fn fingerprint(
        &self,
        worktree: &WorktreeId,
        path: &Path,
    ) -> BoxFuture<'_, Result<String, String>>;
}

/// One per daemon.
pub struct Runner {
    #[allow(dead_code)]
    config: RunnerConfig,
    #[allow(dead_code)]
    sink: Arc<dyn RunSink>,
    #[allow(dead_code)]
    recorder: Arc<dyn ProcessRecorder>,
    inner: Arc<runner::Inner>,
}

impl Runner {
    pub fn new(
        config: RunnerConfig,
        sink: Arc<dyn RunSink>,
        recorder: Arc<dyn ProcessRecorder>,
    ) -> Self {
        let inner = runner::Inner::new(config.clone(), sink.clone(), recorder.clone());
        Self {
            config,
            sink,
            recorder,
            inner,
        }
    }

    pub fn set_slots(&self, workspace: &WorkspaceId, slots: u32) {
        self.inner.set_slots(workspace, slots);
    }

    /// Re-asks `may_start` for held runs. The daemon calls it on block
    /// removal, when the store is writable again, and after `set_slots`.
    pub fn wake(&self) {
        self.inner.wake();
    }

    /// `req` is already stored (persist before enqueue).
    pub fn enqueue(&self, req: RunRequest) -> Result<CheckRunSummary, RunError> {
        self.inner.enqueue(req)
    }

    pub fn cancel(&self, run: &CheckRunId) -> bool {
        self.inner.cancel(run)
    }

    pub fn shutdown(&self, grace: Duration) -> BoxFuture<'_, ()> {
        Box::pin(self.inner.shutdown(grace))
    }
}
