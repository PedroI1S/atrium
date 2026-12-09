//! Git status, diffs, commits, push, PRs and merges (M2 stage 1 contract
//! §3.2, S3–S7, S14, S18).
//!
//! **Contract (`docs/contracts/m2-stage1.md`).** Workers implement against
//! these types and never edit them; changes go through
//! `docs/agents/change-requests.md`.

use serde::{Deserialize, Serialize};

use crate::workspace::WorktreeId;

/// `op_` + 16 lowercase hex digits.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(specta::Type))]
#[serde(transparent)]
pub struct GitOpId(pub String);

/// `pv_` + 16 lowercase hex digits. Held by the daemon, one use, expires
/// after `PREVIEW_TTL` (S3).
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(specta::Type))]
#[serde(transparent)]
pub struct PreviewId(pub String);

/// Lowercase hex of the path's bytes, relative to the worktree. Lossless for
/// non-UTF-8 names; never truncated (S14).
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(specta::Type))]
#[serde(transparent)]
pub struct FileId(pub String);

/// Transient: computed on a user action (S9), never stored.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(specta::Type))]
pub struct GitSummary {
    pub changed_files: u32,
    pub additions: u32,
    pub deletions: u32,
    pub untracked: u32,
    pub conflicted: u32,
    pub ahead_of_base: Option<u32>,
    pub upstream: Option<UpstreamStatus>,
    pub operation: Option<GitOperation>,
    /// Status output passed `MAX_GIT_OUTPUT_BYTES`: the counts are lower
    /// bounds.
    pub overflow: bool,
    pub computed_at_ms: u64,
}

/// From local refs only; Atrium never fetches.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(specta::Type))]
pub struct UpstreamStatus {
    pub name: String,
    pub ahead: u32,
    pub behind: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(specta::Type))]
#[serde(rename_all = "snake_case")]
pub enum GitOperation {
    Merge,
    Rebase,
    CherryPick,
    Revert,
    Bisect,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(specta::Type))]
#[serde(rename_all = "snake_case")]
pub enum DiffScope {
    /// Against `merge-base(HEAD, base.commit)` (S18).
    SinceBase,
    /// Against HEAD (the empty tree when HEAD is unborn).
    Uncommitted,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(specta::Type))]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum DiffContext {
    /// `n` ≤ 100.
    Lines {
        n: u32,
    },
    Full,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(specta::Type))]
pub struct DiffSummary {
    pub scope: DiffScope,
    pub from_commit: Option<String>,
    /// ≤ `MAX_DIFF_FILES`, and cut at `MAX_DIFF_SUMMARY_BYTES` serialized.
    pub files: Vec<DiffFile>,
    pub omitted_files: u32,
    pub additions: u32,
    pub deletions: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(specta::Type))]
pub struct DiffFile {
    pub id: FileId,
    pub path: String,
    pub old_id: Option<FileId>,
    pub old_path: Option<String>,
    pub status: FileStatus,
    pub additions: u32,
    pub deletions: u32,
    pub binary: bool,
    pub too_large: bool,
    pub symlink: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(specta::Type))]
#[serde(rename_all = "snake_case")]
pub enum FileStatus {
    Added,
    Modified,
    Deleted,
    Renamed,
    TypeChanged,
    Untracked,
    Conflicted,
}

/// Cut by serialized size at `MAX_FILE_DIFF_RESPONSE_BYTES` (S14).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(specta::Type))]
pub struct FileDiff {
    pub id: FileId,
    pub hunks: Vec<Hunk>,
    pub truncated: bool,
    pub truncated_lines: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(specta::Type))]
pub struct Hunk {
    pub old_start: u32,
    pub old_lines: u32,
    pub new_start: u32,
    pub new_lines: u32,
    pub header: String,
    pub lines: Vec<DiffLine>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(specta::Type))]
pub struct DiffLine {
    pub kind: LineKind,
    pub old_no: Option<u32>,
    pub new_no: Option<u32>,
    /// ≤ `MAX_DIFF_LINE_BYTES`; `cut` when it was longer.
    pub text: String,
    pub cut: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(specta::Type))]
#[serde(rename_all = "snake_case")]
pub enum LineKind {
    Context,
    Added,
    Removed,
    NoNewlineMarker,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(specta::Type))]
pub struct CommitInfo {
    pub author: String,
    pub head: Option<String>,
    pub branch: Option<String>,
    pub operation: Option<GitOperation>,
    pub gh_installed: bool,
}

/// S5.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(specta::Type))]
pub struct CommitRequest {
    /// ≤ `MAX_COMMIT_FILES`.
    pub files: Vec<FileId>,
    /// ≤ `MAX_COMMIT_MESSAGE_BYTES`.
    pub message: String,
    /// `None` = unborn. Checked under the root write lock (S3).
    pub expected_head: Option<String>,
}

/// S3, S4. The URL itself stays in the daemon.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(specta::Type))]
pub struct PushPreview {
    pub preview_id: PreviewId,
    pub branch: String,
    pub commit: String,
    pub remote: String,
    /// The push URL with userinfo removed.
    pub url_display: String,
    pub dest_ref: String,
    pub remote_tip: Option<String>,
    pub commits: Option<u32>,
    pub expires_at_ms: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(specta::Type))]
#[serde(rename_all = "snake_case")]
pub enum MergeMode {
    NoFf,
    FfOnly,
}

/// S3, S6.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(specta::Type))]
pub struct MergePreview {
    pub preview_id: PreviewId,
    pub branch: String,
    pub branch_commit: String,
    pub into: String,
    pub into_commit: String,
    pub main_worktree_id: WorktreeId,
    pub mode: MergeMode,
    /// ≤ `MAX_BLOCKERS`.
    pub blockers: Vec<String>,
    pub omitted_blockers: u32,
    pub expires_at_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(specta::Type))]
pub struct PullRequestRequest {
    pub base: String,
    /// ≤ `MAX_PR_TITLE_BYTES`.
    pub title: String,
    /// ≤ `MAX_PR_BODY_BYTES`.
    pub body: String,
    pub draft: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(specta::Type))]
#[serde(rename_all = "snake_case")]
pub enum GitOpKind {
    Commit,
    Push,
    Merge,
    PullRequest,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(specta::Type))]
pub struct GitOpSummary {
    pub op_id: GitOpId,
    pub worktree_id: WorktreeId,
    pub kind: GitOpKind,
    pub state: GitOpState,
    pub started_at_ms: u64,
    pub finished_at_ms: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(specta::Type))]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum GitOpState {
    Running,
    Finished { outcome: GitOpOutcome },
}

/// `cleaned` is true only when the post-failure check (S6, S7) found the
/// starting state.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(specta::Type))]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum GitOpOutcome {
    Committed {
        commit: String,
    },
    /// `upstream_set` false: pushed, tracking not installed.
    Pushed {
        commit: String,
        upstream_set: bool,
    },
    Merged {
        commit: String,
    },
    PullRequest {
        url: String,
    },
    /// Nothing was run.
    Refused {
        code: GitRefusal,
        message: String,
    },
    Conflict {
        /// ≤ `MAX_CONFLICT_PATHS`.
        paths: Vec<String>,
        omitted: u32,
        cleaned: bool,
    },
    Failed {
        message: String,
        cleaned: bool,
    },
    Cancelled {
        cleaned: bool,
    },
    TimedOut {
        cleaned: bool,
    },
    /// Push: the remote may have the commit. Nothing retries.
    Unknown {
        message: String,
    },
    /// The daemon stopped or crashed.
    Interrupted {
        cleaned: bool,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(specta::Type))]
#[serde(rename_all = "snake_case")]
pub enum GitRefusal {
    PreviewChanged,
    PreviewExpired,
    Precondition,
    Invalid,
    Busy,
    Blocked,
}
