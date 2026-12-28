//! Git for workspaces (M2 stage 1 contract `m2-stage1.md` §3.5, S3–S7, S9,
//! S13, S14, S18).
//!
//! **Declarations are the contract's; bodies (and private fields) are
//! M2S1-02's.** Changes go through `docs/agents/change-requests.md`.
//!
//! - Every process: `ProcessRecorder::intent(ctx.owner)` → `spawn_recorded` →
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

mod changes;
mod commit;
mod merge;
mod outcome;
mod patch;
mod pr;
mod push;
mod repository;
mod runner;
mod snapshot;
mod validation;
mod worktree;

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
    /// None for a detached HEAD or a branch name that is not UTF-8.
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
    fn owned(&self) -> Self {
        Self::new(
            self.program.clone(),
            self.base_env.clone(),
            self.empty_hooks.clone(),
            self.recorder.clone(),
        )
    }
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
        self.discover_impl(ctx, path).await
    }

    /// Automatic-safe.
    pub async fn worktrees(
        &self,
        ctx: &GitCtx,
        repo: &Repo,
    ) -> Result<Vec<WorktreeEntry>, GitError> {
        self.worktrees_impl(ctx, repo).await
    }

    /// Automatic-safe. A commit.
    pub async fn resolve(&self, ctx: &GitCtx, repo: &Repo, name: &str) -> Result<String, GitError> {
        self.resolve_at(ctx, &repo.main, name).await
    }

    /// Hold the root write lock until completion. Cancel and await this call; never drop its future.
    /// **W**, automatic-safe. Fails if the branch exists.
    pub async fn create_branch(
        &self,
        ctx: &GitCtx,
        repo: &Repo,
        branch: &str,
        at: &str,
    ) -> Result<(), GitError> {
        self.check_branch(ctx, &repo.main, branch).await?;
        let commit = self.resolve(ctx, repo, at).await?;
        let reference = format!("refs/heads/{branch}");
        self.refuse_symbolic(ctx, &repo.main, &reference).await?;
        if self
            .optional(
                ctx,
                &repo.main,
                &["rev-parse", "--verify", "--end-of-options", &reference],
            )
            .await?
            .is_some()
        {
            return Err(GitError::Precondition("branch already exists".into()));
        }
        // `git branch` would create the branch that a dangling symbolic ref
        // points to. The empty old value: the ref must not exist. (Git 2.39
        // replaces a dangling one that appeared since the check, and only it.)
        let message = format!("branch: Created from {commit}");
        let argv = [
            "update-ref",
            "--no-deref",
            "-m",
            &message,
            &reference,
            &commit,
            "",
        ];
        let (ending, result) = self
            .run_write(
                ctx,
                &repo.main,
                &runner::args(&argv),
                false,
                Default::default(),
            )
            .await;
        let cleanup = commit::cleanup_ctx(ctx);
        if outcome::proven(
            ending,
            self.branch_tip(&cleanup, &repo.main, branch)
                .await
                .is_ok_and(|tip| tip == commit),
            false,
        ) {
            return Ok(());
        }
        result?;
        Err(GitError::Unknown("created branch not verified".into()))
    }

    /// Hold the root write lock until completion. Cancel and await this call; never drop its future.
    /// **W**, automatic-safe. Bound to `expected_tip` (S7).
    pub async fn delete_branch(
        &self,
        ctx: &GitCtx,
        repo: &Repo,
        branch: &str,
        expected_tip: &str,
        merged_into: Option<&str>,
    ) -> Result<(), GitError> {
        self.check_branch(ctx, &repo.main, branch).await?;
        repository::semantic(expected_tip)?;
        let reference = format!("refs/heads/{branch}");
        self.refuse_symbolic(ctx, &repo.main, &reference).await?;
        if self.branch_tip(ctx, &repo.main, branch).await? != expected_tip {
            return Err(GitError::Changed("branch"));
        }
        if self
            .worktrees(ctx, repo)
            .await?
            .iter()
            .any(|w| w.branch.as_deref() == Some(branch))
        {
            return Err(GitError::Precondition("branch is checked out".into()));
        }
        if let Some(into) = merged_into {
            let into = self.resolve(ctx, repo, into).await?;
            let merged = self
                .text(
                    ctx,
                    &repo.main,
                    &[
                        "branch",
                        "--format=%(refname)",
                        "--merged",
                        &into,
                        "--list",
                        branch,
                    ],
                )
                .await?;
            if !merged.lines().any(|line| line == reference) {
                return Err(GitError::Precondition("branch is not merged".into()));
            }
        }
        // If the ref turned symbolic since the check, only that ref goes.
        let argv = ["update-ref", "--no-deref", "-d", &reference, expected_tip];
        let (ending, result) = self
            .run_write(
                ctx,
                &repo.main,
                &runner::args(&argv),
                false,
                Default::default(),
            )
            .await;
        if !matches!(ending, outcome::End::Zero) {
            result?;
            return Err(GitError::Unknown("branch deletion not verified".into()));
        }
        let cleanup = commit::cleanup_ctx(ctx);
        self.prove_absent(&cleanup, &repo.main, &reference)
            .await
            .map_err(|e| {
                GitError::Unknown(format!(
                    "git deleted {reference}, but couldn't confirm that it is gone; check it \
                     with `git show-ref`: {}",
                    repository::reason(&e)
                ))
            })
    }

    /// Hold the root write lock until completion. Cancel and await this call; never drop its future.
    /// **W**.
    pub async fn add_worktree(
        &self,
        ctx: &GitCtx,
        repo: &Repo,
        path: &Path,
        branch: &str,
    ) -> Result<WorktreeEntry, GitError> {
        self.add_worktree_impl(ctx, repo, path, branch).await
    }

    /// Hold the root write lock until completion. Cancel and await this call; never drop its future.
    /// **W**.
    pub async fn remove_worktree(
        &self,
        ctx: &GitCtx,
        repo: &Repo,
        path: &Path,
        discard_changes: bool,
    ) -> Result<(), GitError> {
        self.remove_worktree_impl(ctx, repo, path, discard_changes)
            .await
    }

    pub async fn status(
        &self,
        ctx: &GitCtx,
        wt: &Path,
        base_commit: Option<&str>,
    ) -> Result<GitSummary, GitError> {
        let git = self.owned();
        let wt = wt.to_owned();
        let base_commit = base_commit.map(str::to_owned);
        runner::operation(ctx, move |ctx| async move {
            git.status_impl(&ctx, &wt, base_commit.as_deref()).await
        })
        .await
    }

    pub async fn diff_summary(
        &self,
        ctx: &GitCtx,
        wt: &Path,
        scope: DiffScope,
        base_commit: Option<&str>,
    ) -> Result<DiffSummary, GitError> {
        let git = self.owned();
        let wt = wt.to_owned();
        let base_commit = base_commit.map(str::to_owned);
        runner::operation(ctx, move |ctx| async move {
            git.diff_summary_impl(&ctx, &wt, scope, base_commit.as_deref())
                .await
        })
        .await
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
        let path = validation::file_path(file)?;
        validation::diff_context(context)?;
        let git = self.owned();
        let wt = wt.to_owned();
        let base_commit = base_commit.map(str::to_owned);
        runner::operation(ctx, move |ctx| async move {
            git.file_diff_impl(&ctx, &wt, scope, base_commit.as_deref(), &path, context)
                .await
        })
        .await
    }

    /// Leaves the real index untouched.
    pub async fn tree_fingerprint(&self, ctx: &GitCtx, wt: &Path) -> Result<String, GitError> {
        let git = self.owned();
        let wt = wt.to_owned();
        runner::operation(ctx, move |ctx| async move {
            git.fingerprint_impl(&ctx, &wt).await
        })
        .await
    }
    async fn fingerprint_impl(&self, ctx: &GitCtx, wt: &Path) -> Result<String, GitError> {
        use std::os::unix::{ffi::OsStrExt, fs::MetadataExt};
        let snapshot = self.snapshot(ctx, wt).await?;
        if snapshot.unavailable.is_empty() {
            let argv = runner::args(&["write-tree"]);
            let tree = self
                .run(ctx, wt, &argv, false, None, &snapshot.env)
                .await?
                .bytes;
            return Ok(String::from_utf8_lossy(&tree).trim().to_owned());
        }
        // An unreadable conflicted file is still unmerged: that makes no tree.
        // Of a file without readable content, what can be seen stands for it.
        let argv = ["ls-files", "--stage", "-z"];
        let mut input = self.listing(ctx, wt, &argv, None, &snapshot.env).await?;
        for path in &snapshot.unavailable {
            let seen = match std::fs::symlink_metadata(wt.join(std::ffi::OsStr::from_bytes(path))) {
                Ok(m) => format!(
                    "{:o}:{}:{}:{}:{}:{}",
                    m.mode(),
                    m.len(),
                    m.mtime(),
                    m.mtime_nsec(),
                    m.ctime(),
                    m.ctime_nsec()
                ),
                Err(e) => format!("{:?}", e.kind()),
            };
            input.extend(snapshot::nul_terminated([path, seen.as_bytes()]));
        }
        let argv = runner::args(&["hash-object", "--stdin"]);
        let hash = self
            .run(ctx, wt, &argv, false, Some(input), &snapshot.env)
            .await?
            .bytes;
        Ok(String::from_utf8_lossy(&hash).trim().to_owned())
    }

    /// `branch` is also `None` if its name is over `MAX_REF_BYTES` (S14).
    pub async fn commit_info(&self, ctx: &GitCtx, wt: &Path) -> Result<CommitInfo, GitError> {
        let author = self
            .optional(ctx, wt, &["var", "GIT_AUTHOR_IDENT"])
            .await?
            .unwrap_or_default();
        let author = author
            .rfind('>')
            .map_or(author.clone(), |end| author[..=end].to_owned());
        use std::os::unix::fs::PermissionsExt;
        let search_path = self
            .base_env
            .iter()
            .rev()
            .find(|(key, _)| key == "PATH")
            .map(|(_, value)| value.clone())
            .or_else(|| std::env::var_os("PATH"))
            .unwrap_or_default();
        let gh_installed = std::env::split_paths(&search_path).any(|dir| {
            std::fs::metadata(dir.join("gh"))
                .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
        });
        Ok(CommitInfo {
            author: changes::cut(&author, atrium_protocol::limits::MAX_TEXT_BYTES),
            head: self.head(ctx, wt).await?,
            branch: self
                .branch(ctx, wt)
                .await?
                .filter(|name| name.len() <= atrium_protocol::limits::MAX_REF_BYTES),
            operation: self.operation(ctx, wt).await?,
            gh_installed,
        })
    }

    /// Hold the root write lock until completion. Cancel and await this call; never drop its future.
    /// **W**. S5.
    pub async fn commit(
        &self,
        ctx: &GitCtx,
        wt: &Path,
        req: &CommitRequest,
    ) -> Result<String, GitError> {
        let paths = validation::commit_paths(req)?;
        let git = self.owned();
        let wt = wt.to_owned();
        let req = req.clone();
        runner::operation(ctx, move |ctx| async move {
            git.commit_impl(&ctx, &wt, &req, &paths).await
        })
        .await
    }

    /// Daemon-held, unredacted (S4).
    pub async fn push_spec(
        &self,
        ctx: &GitCtx,
        wt: &Path,
        remote: Option<&str>,
    ) -> Result<PushSpec, GitError> {
        self.push_spec_impl(ctx, wt, remote).await
    }

    /// Hold the root write lock until completion. Cancel and await this call; never drop its future.
    /// **W**. S4. `Ok(upstream_set)`.
    pub async fn push(&self, ctx: &GitCtx, wt: &Path, spec: &PushSpec) -> Result<bool, GitError> {
        let git = self.owned();
        let wt = wt.to_owned();
        let spec = spec.clone();
        runner::operation(ctx, move |ctx| async move {
            git.push_impl(&ctx, &wt, &spec).await
        })
        .await
    }

    pub async fn merge_spec(
        &self,
        ctx: &GitCtx,
        main: &Path,
        branch: &str,
        into: &str,
        mode: MergeMode,
    ) -> Result<MergeSpec, GitError> {
        self.merge_spec_impl(ctx, main, branch, into, mode).await
    }

    /// Hold the root write lock until completion. Cancel and await this call; never drop its future.
    /// **W**. S6.
    pub async fn merge(
        &self,
        ctx: &GitCtx,
        main: &Path,
        spec: &MergeSpec,
    ) -> Result<String, GitError> {
        let git = self.owned();
        let main = main.to_owned();
        let spec = spec.clone();
        runner::operation(ctx, move |ctx| async move {
            git.merge_impl(&ctx, &main, &spec).await
        })
        .await
    }

    pub async fn create_pr(
        &self,
        ctx: &GitCtx,
        wt: &Path,
        req: &PullRequestRequest,
    ) -> Result<String, GitError> {
        self.create_pr_impl(ctx, wt, req).await
    }
}
