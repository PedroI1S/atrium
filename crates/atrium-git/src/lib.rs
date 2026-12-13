//! Git for workspaces (M2 stage 1 contract `m2-stage1.md` §3.5, S3–S7, S9,
//! S13, S14, S18).
//!
//! **Declarations are the contract's; bodies (and private fields) are
//! M2S1-02's.** Changes go through `docs/agents/change-requests.md`.
//!
//! - Every process: `ProcessRecorder::intent(ctx.owner)` → `spawn_group` →
//!   `confirm` → `terminate` (S13); never a direct reap.
//! - The caller (the daemon) holds the root write lock (S3) for every method
//!   marked **W**.
//! - Methods marked **automatic-safe** may run without a user action (S9).
//! - Every git command adds `-c core.hooksPath=<empty_hooks> -c
//!   core.fsmonitor=false`, except `commit`, `merge`, `push` and
//!   `worktree add` (S9). Reads also add `--no-ext-diff --no-textconv` and
//!   `GIT_OPTIONAL_LOCKS=0`.

use std::ffi::OsString;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

use atrium_host::supervise::{CancelToken, ProcessOwner, ProcessRecorder};
use atrium_protocol::git::{
    CommitInfo, CommitRequest, DiffContext, DiffScope, DiffSummary, FileDiff, FileId, GitSummary,
    MergeMode, PullRequestRequest,
};

mod validation;

/// Older git is refused when a root is added.
pub const GIT_MIN_VERSION: (u32, u32) = (2, 39);

/// What a call is for: who owns its processes (S13), when it must be done
/// (S14), and how to cancel it.
#[derive(Debug, Clone)]
pub struct GitCtx {
    pub owner: ProcessOwner,
    pub deadline: Instant,
    pub cancel: CancelToken,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Repo {
    /// The canonical main worktree.
    pub main: PathBuf,
    pub common_dir: PathBuf,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RepoInfo {
    pub repo: Repo,
    pub is_main: bool,
    pub version: (u32, u32, u32),
    pub head: Option<String>,
    pub branch: Option<String>,
}

/// One entry of `git worktree list --porcelain`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorktreeEntry {
    pub path: PathBuf,
    pub head: Option<String>,
    pub branch: Option<String>,
    pub bare: bool,
    pub locked: bool,
    pub prunable: bool,
}

/// What `Push` runs, held by the daemon and never sent: the URL is
/// unredacted (S3, S4).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PushSpec {
    pub branch: String,
    pub commit: String,
    pub remote: String,
    pub url: String,
    pub dest_ref: String,
    pub remote_tip: Option<String>,
    pub commits: Option<u32>,
}

/// What `Merge` runs (S3, S6).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MergeSpec {
    pub branch: String,
    pub branch_commit: String,
    pub into: String,
    pub into_commit: String,
    pub mode: MergeMode,
    pub blockers: Vec<String>,
}

#[derive(Debug, thiserror::Error)]
pub enum GitError {
    #[error("git {}.{}.{} is older than 2.39", .0.0, .0.1, .0.2)]
    VersionTooOld((u32, u32, u32)),
    #[error("not a git repository")]
    NotARepository,
    #[error("not the repository's main worktree")]
    NotMainWorktree,
    #[error("invalid: {0}")]
    Invalid(String),
    #[error("precondition failed: {0}")]
    Precondition(String),
    #[error("{0} changed since the preview")]
    Changed(&'static str),
    #[error("HEAD moved")]
    HeadMoved,
    #[error("conflict in {} paths", paths.len())]
    Conflict { paths: Vec<String>, cleaned: bool },
    #[error("timed out")]
    Timeout { cleaned: bool },
    #[error("the command deadline passed")]
    Deadline,
    #[error("cancelled")]
    Cancelled { cleaned: bool },
    #[error("outcome unknown: {0}")]
    Unknown(String),
    #[error("git failed ({code:?}): {stderr_tail}")]
    Failed {
        code: Option<i32>,
        stderr_tail: String,
        cleaned: bool,
    },
    #[error("couldn't record the process: {0}")]
    Record(String),
    #[error("couldn't start git: {0}")]
    Spawn(io::Error),
}

/// The git runner. One per daemon.
pub struct Git {
    #[allow(dead_code)]
    program: Option<PathBuf>,
    #[allow(dead_code)]
    base_env: Vec<(OsString, OsString)>,
    #[allow(dead_code)]
    empty_hooks: PathBuf,
    #[allow(dead_code)]
    recorder: Arc<dyn ProcessRecorder>,
}

impl Git {
    /// `program`: `None` finds `git` on the daemon's `PATH`. `empty_hooks`:
    /// `<data_dir>/empty-hooks`, created 0700 and checked empty at start.
    pub fn new(
        program: Option<PathBuf>,
        base_env: Vec<(OsString, OsString)>,
        empty_hooks: PathBuf,
        recorder: Arc<dyn ProcessRecorder>,
    ) -> Self {
        Self {
            program,
            base_env,
            empty_hooks,
            recorder,
        }
    }

    /// Automatic-safe (S9).
    pub async fn discover(&self, ctx: &GitCtx, path: &Path) -> Result<RepoInfo, GitError> {
        let _ = (ctx, path);
        unimplemented!("M2S1-02")
    }

    /// Automatic-safe.
    pub async fn worktrees(
        &self,
        ctx: &GitCtx,
        repo: &Repo,
    ) -> Result<Vec<WorktreeEntry>, GitError> {
        let _ = (ctx, repo);
        unimplemented!("M2S1-02")
    }

    /// Automatic-safe. A commit.
    pub async fn resolve(&self, ctx: &GitCtx, repo: &Repo, name: &str) -> Result<String, GitError> {
        let _ = (ctx, repo, name);
        unimplemented!("M2S1-02")
    }

    /// **W**, automatic-safe. Fails if the branch exists.
    pub async fn create_branch(
        &self,
        ctx: &GitCtx,
        repo: &Repo,
        branch: &str,
        at: &str,
    ) -> Result<(), GitError> {
        let _ = (ctx, repo, branch, at);
        unimplemented!("M2S1-02")
    }

    /// **W**, automatic-safe. Bound to `expected_tip` (S7).
    pub async fn delete_branch(
        &self,
        ctx: &GitCtx,
        repo: &Repo,
        branch: &str,
        expected_tip: &str,
        merged_into: Option<&str>,
    ) -> Result<(), GitError> {
        let _ = (ctx, repo, branch, expected_tip, merged_into);
        unimplemented!("M2S1-02")
    }

    /// **W**.
    pub async fn add_worktree(
        &self,
        ctx: &GitCtx,
        repo: &Repo,
        path: &Path,
        branch: &str,
    ) -> Result<WorktreeEntry, GitError> {
        let _ = (ctx, repo, path, branch);
        unimplemented!("M2S1-02")
    }

    /// **W**.
    pub async fn remove_worktree(
        &self,
        ctx: &GitCtx,
        repo: &Repo,
        path: &Path,
        discard_changes: bool,
    ) -> Result<(), GitError> {
        let _ = (ctx, repo, path, discard_changes);
        unimplemented!("M2S1-02")
    }

    pub async fn status(
        &self,
        ctx: &GitCtx,
        wt: &Path,
        base_commit: Option<&str>,
    ) -> Result<GitSummary, GitError> {
        let _ = (ctx, wt, base_commit);
        unimplemented!("M2S1-02")
    }

    pub async fn diff_summary(
        &self,
        ctx: &GitCtx,
        wt: &Path,
        scope: DiffScope,
        base_commit: Option<&str>,
    ) -> Result<DiffSummary, GitError> {
        let _ = (ctx, wt, scope, base_commit);
        unimplemented!("M2S1-02")
    }

    pub async fn file_diff(
        &self,
        ctx: &GitCtx,
        wt: &Path,
        scope: DiffScope,
        base_commit: Option<&str>,
        file: &FileId,
        context: DiffContext,
    ) -> Result<FileDiff, GitError> {
        let _path = validation::file_path(file)?;
        validation::diff_context(context)?;
        let _ = (ctx, wt, scope, base_commit, file, context);
        unimplemented!("M2S1-02")
    }

    /// Leaves the real index untouched.
    pub async fn tree_fingerprint(&self, ctx: &GitCtx, wt: &Path) -> Result<String, GitError> {
        let _ = (ctx, wt);
        unimplemented!("M2S1-02")
    }

    pub async fn commit_info(&self, ctx: &GitCtx, wt: &Path) -> Result<CommitInfo, GitError> {
        let _ = (ctx, wt);
        unimplemented!("M2S1-02")
    }

    /// **W**. S5.
    pub async fn commit(
        &self,
        ctx: &GitCtx,
        wt: &Path,
        req: &CommitRequest,
    ) -> Result<String, GitError> {
        let _paths = validation::commit_paths(req)?;
        let _ = (ctx, wt, req);
        unimplemented!("M2S1-02")
    }

    /// Daemon-held, unredacted (S4).
    pub async fn push_spec(
        &self,
        ctx: &GitCtx,
        wt: &Path,
        remote: Option<&str>,
    ) -> Result<PushSpec, GitError> {
        let _ = (ctx, wt, remote);
        unimplemented!("M2S1-02")
    }

    /// **W**. S4. `Ok(upstream_set)`.
    pub async fn push(&self, ctx: &GitCtx, wt: &Path, spec: &PushSpec) -> Result<bool, GitError> {
        let _ = (ctx, wt, spec);
        unimplemented!("M2S1-02")
    }

    pub async fn merge_spec(
        &self,
        ctx: &GitCtx,
        main: &Path,
        branch: &str,
        into: &str,
        mode: MergeMode,
    ) -> Result<MergeSpec, GitError> {
        let _ = (ctx, main, branch, into, mode);
        unimplemented!("M2S1-02")
    }

    /// **W**. S6.
    pub async fn merge(
        &self,
        ctx: &GitCtx,
        main: &Path,
        spec: &MergeSpec,
    ) -> Result<String, GitError> {
        let _ = (ctx, main, spec);
        unimplemented!("M2S1-02")
    }

    pub async fn create_pr(
        &self,
        ctx: &GitCtx,
        wt: &Path,
        req: &PullRequestRequest,
    ) -> Result<String, GitError> {
        let _ = (ctx, wt, req);
        unimplemented!("M2S1-02")
    }
}
