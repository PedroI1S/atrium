//! Workspaces, roots, worktrees and blocks (M2 stage 1 contract §3.1).
//!
//! **Contract (`docs/contracts/m2-stage1.md`).** Workers implement against
//! these types and never edit them; changes go through
//! `docs/agents/change-requests.md`.

use serde::{Deserialize, Serialize};

use crate::checks::ChecksSummary;
use crate::git::{GitOpId, GitSummary};
use crate::policy::Preset;
use crate::thread::ThreadId;

/// `ws_` + 16 lowercase hex digits.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(specta::Type))]
#[serde(transparent)]
pub struct WorkspaceId(pub String);

/// `rt_` + 16 lowercase hex digits.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(specta::Type))]
#[serde(transparent)]
pub struct RootId(pub String);

/// `wt_` + 16 lowercase hex digits.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(specta::Type))]
#[serde(transparent)]
pub struct WorktreeId(pub String);

/// `blk_` + 16 lowercase hex digits.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(specta::Type))]
#[serde(transparent)]
pub struct BlockId(pub String);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(specta::Type))]
pub struct WorkspaceSummary {
    pub workspace_id: WorkspaceId,
    pub name: String,
    pub roots: Vec<RootSummary>,
    pub settings: WorkspaceSettings,
    pub created_at_ms: u64,
    pub updated_at_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(specta::Type))]
pub struct RootSummary {
    pub root_id: RootId,
    pub path: String,
    pub config: ConfigState,
    /// Worktrees past `MAX_WORKTREES_TOTAL`, or over a path or branch cap,
    /// that aren't recorded (S14).
    pub omitted_worktrees: u32,
}

/// The root's main-checkout `atrium.toml` (S2).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(specta::Type))]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ConfigState {
    Missing,
    TooLarge {
        bytes: u64,
    },
    Present {
        sha256: String,
        trusted: bool,
        /// ≤ `MAX_CONFIG_ERRORS`.
        errors: Vec<ConfigError>,
        /// Check names in file order, ≤ `MAX_CHECKS_PER_ROOT`.
        checks: Vec<String>,
        run_after: RunAfter,
        /// ≤ `MAX_NOTICES`.
        notices: Vec<String>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(specta::Type))]
pub struct ConfigError {
    pub line: Option<u32>,
    /// ≤ `MAX_CONFIG_ERROR_BYTES`.
    pub message: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(specta::Type))]
#[serde(rename_all = "snake_case")]
pub enum RunAfter {
    Turn,
    /// Behaves as `Manual` in stage 1.
    Done,
    Manual,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(specta::Type))]
pub struct WorkspaceSettings {
    /// Careful, Normal or Trusted; Home and FullAccess are refused [D-013].
    pub default_preset: Preset,
    /// Opt-in automatic checks after a completed turn (S2) [D-013].
    pub auto_checks: bool,
    /// `1..=MAX_RUNNER_SLOTS` (D-123).
    pub runner_slots: u32,
    pub notify_checks_failed: bool,
}

impl Default for WorkspaceSettings {
    fn default() -> Self {
        Self {
            default_preset: Preset::Normal,
            auto_checks: false,
            runner_slots: 1,
            notify_checks_failed: true,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(specta::Type))]
pub struct WorktreeSummary {
    pub worktree_id: WorktreeId,
    pub workspace_id: WorkspaceId,
    pub root_id: RootId,
    pub path: String,
    pub kind: WorktreeKind,
    /// `None`: detached HEAD.
    pub branch: Option<String>,
    /// `None`: unborn HEAD.
    pub head: Option<String>,
    /// Owned: from creation. Main and Discovered: `SetWorktreeBase` or the
    /// discovery default (S18).
    pub base: Option<BaseRef>,
    pub state: WorktreeState,
    /// The last user-requested refresh (S9). Never stored.
    pub git: Option<GitSummary>,
    pub checks: Option<ChecksSummary>,
    /// Newest first, ≤ `MAX_THREADS_LISTED_PER_WORKTREE`.
    pub threads: Vec<ThreadId>,
    pub updated_at_ms: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(specta::Type))]
#[serde(rename_all = "snake_case")]
pub enum WorktreeKind {
    /// The root's main checkout.
    Main,
    /// Created by Atrium (S7): the only kind Atrium removes.
    Owned,
    /// Found by `git worktree list`; never removed by Atrium.
    Discovered,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(specta::Type))]
pub struct BaseRef {
    pub name: String,
    pub commit: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(specta::Type))]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum WorktreeState {
    Creating,
    Ready,
    Missing,
    Removing,
    Failed { message: String },
}

/// What `RemoveWorktree` does with the worktree's branch (S7).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(specta::Type))]
#[serde(rename_all = "snake_case")]
pub enum BranchDeletion {
    Keep,
    IfMerged,
    Force,
}

/// A persisted safety block (S13). Blocks are independent records: each is
/// lifted on its own.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(specta::Type))]
pub struct Block {
    pub block_id: BlockId,
    pub resource: BlockedResource,
    pub kind: BlockKind,
    pub since_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(specta::Type))]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum BlockedResource {
    Worktree {
        worktree_id: WorktreeId,
    },
    Root {
        root_id: RootId,
    },
    Slot {
        workspace_id: WorkspaceId,
        slot: u32,
    },
    /// A probe before the root was registered: `AddWorkspace`/`AddRoot` of
    /// that path refuse.
    Path {
        path: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(specta::Type))]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum BlockKind {
    /// Acknowledgeable.
    CleanupUnverified { message: String },
    /// Clears only when a refresh finds the file gone. Atrium never deletes
    /// lock files.
    LockFile { path: String },
    /// Acknowledgeable.
    MergeResidue { op_id: GitOpId, message: String },
}

/// `GetConfig`'s value: the complete file when it is UTF-8 and at most
/// `ATRIUM_TOML_MAX_BYTES`, with the SHA-256 of exactly those bytes (S14).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(specta::Type))]
pub struct ConfigFile {
    pub text: Option<String>,
    pub sha256: Option<String>,
    pub state: ConfigState,
}
