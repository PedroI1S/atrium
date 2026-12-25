//! Check runs (M2 stage 1 contract §3.3, S2, S12, S15).
//!
//! **Contract (`docs/contracts/m2-stage1.md`).** Workers implement against
//! these types and never edit them; changes go through
//! `docs/agents/change-requests.md`.

use serde::{Deserialize, Serialize};

use crate::thread::{Cleanup, ThreadId};
use crate::workspace::{WorkspaceId, WorktreeId};

/// `run_` + 16 lowercase hex digits.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(specta::Type))]
#[serde(transparent)]
pub struct CheckRunId(pub String);

/// One check from a trusted `atrium.toml` (§3.7).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(specta::Type))]
pub struct CheckDef {
    pub name: String,
    pub command: String,
    pub timeout_s: u32,
}

/// What a run executes: frozen when the run is queued (S2).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(specta::Type))]
pub struct RunConfig {
    pub sha256: String,
    /// ≤ `MAX_CHECKS_PER_ROOT`, file order.
    pub checks: Vec<CheckDef>,
    pub prepare: Option<CheckDef>,
    pub fail_fast: bool,
    /// ≤ `MAX_ENV_VARS`.
    pub env: Vec<(String, String)>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(specta::Type))]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum CheckTrigger {
    Manual,
    AfterTurn {
        thread_id: ThreadId,
        incarnation: u32,
        turn: u32,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(specta::Type))]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum CheckRunState {
    Queued,
    Running { position: u32 },
    Finished { outcome: RunOutcome },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(specta::Type))]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum RunOutcome {
    Passed,
    Failed,
    Cancelled,
    Superseded {
        by: CheckRunId,
    },
    Interrupted,
    /// Cut at `MAX_CHECK_ERROR_BYTES`.
    Error {
        message: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(specta::Type))]
pub struct CheckRunSummary {
    pub run_id: CheckRunId,
    /// Durable enqueue order (S12).
    pub seq: u64,
    pub workspace_id: WorkspaceId,
    pub worktree_id: WorktreeId,
    pub thread_id: Option<ThreadId>,
    pub trigger: CheckTrigger,
    pub state: CheckRunState,
    /// ≤ `MAX_CHECKS_PER_ROOT` + 1 (`prepare` is result 0).
    pub results: Vec<CheckResult>,
    pub complete: bool,
    pub config_sha256: String,
    pub slot: Option<u32>,
    /// `None` when either fingerprint failed, or when the run started no check process.
    pub changed_during_run: Option<bool>,
    pub cleanup: Option<Cleanup>,
    pub queued_at_ms: u64,
    pub started_at_ms: Option<u64>,
    pub finished_at_ms: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(specta::Type))]
pub struct CheckResult {
    pub name: String,
    pub status: CheckStatus,
    pub duration_ms: Option<u64>,
    pub output_bytes: u64,
    pub dropped_bytes: u64,
    pub log_error: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(specta::Type))]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum CheckStatus {
    Pending,
    Running,
    Passed,
    Failed {
        exit_code: Option<i32>,
        signal: Option<i32>,
    },
    TimedOut,
    Cancelled,
    Skipped,
    /// Cut at `MAX_CHECK_ERROR_BYTES`.
    Error {
        message: String,
    },
}

/// `ListCheckRuns`'s value: every active run of the worktree, then at most
/// `CHECK_RUNS_KEPT_PER_WORKTREE` finished ones, newest first.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(specta::Type))]
pub struct CheckRunList {
    pub runs: Vec<CheckRunSummary>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(specta::Type))]
pub struct ChecksSummary {
    pub run_id: CheckRunId,
    pub outcome: Option<RunOutcome>,
    pub complete: bool,
    pub changed_during_run: Option<bool>,
    pub finished_at_ms: Option<u64>,
}
