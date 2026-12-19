//! Worktrees: refresh, creation, removal, base, diffs and commit info
//! (contract `m2-stage1.md` §3.4, S7, S9, S18).
//!
//! Creation and removal store their intent, answer, and go on in a task that
//! holds the root's write lock (`create.rs`, `remove.rs`). What they leave
//! after a crash is handled at start from the record alone, with the git
//! methods that read no content.

mod create;
mod locks;
mod remove;

use std::io::{self, Read};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use atrium_core::{LeafId, RootRecord, StoreError, WorkspaceStore, WorktreeOp, WorktreeRecord};
use atrium_git::{GitCtx, GitError, WorktreeEntry};
use atrium_host::supervise::CancelToken;
use atrium_protocol::git::{DiffContext, DiffScope, FileId};
use atrium_protocol::limits::*;
use atrium_protocol::wire::{DaemonCommand, ErrorCode, ServerMessage};
use atrium_protocol::workspace::*;
use serde_json::{Value, json};

use crate::blocks::{self, Action};
use crate::git_ops::{
    check_file, check_ref, context, git_failure, patient_edit, repo, start_error,
};
use crate::workspaces::*;
use crate::{Failure, Inner, Phase, StartError, failure, now_ms, store_failure};

pub(crate) use locks::{record as record_locks, recover as recover_locks};

/// Running creations and removals are counted in `git_ops::State`.
#[derive(Default)]
pub(crate) struct State {}

/// `git_ops::stop_all` stops creations and removals too.
pub(crate) async fn stop_all(_inner: &Arc<Inner>) {}

/// `RefreshWorktree`, `CreateWorktree`, `RemoveWorktree`, `SetWorktreeBase`,
/// `GetDiff`, `GetFileDiff`, `GetCommitInfo`.
pub(crate) async fn command(inner: &Arc<Inner>, command: DaemonCommand) -> Result<Value, Failure> {
    use DaemonCommand::*;
    run_command(inner, move |inner, until| async move {
        match command {
            RefreshWorktree { worktree_id } => refresh(&inner, worktree_id, until).await,
            CreateWorktree {
                workspace_id,
                root_id,
                name,
                base,
            } => create::create(&inner, workspace_id, root_id, name, base, until)
                .await
                .map(|worktree| json!(worktree)),
            RemoveWorktree {
                worktree_id,
                discard_changes,
                branch,
            } => remove::remove(&inner, worktree_id, discard_changes, branch, until).await,
            SetWorktreeBase { worktree_id, base } => {
                set_base(&inner, worktree_id, base, until).await
            }
            GetDiff { worktree_id, scope } => {
                let read = reader(&inner, &worktree_id, until).await?;
                let base = read.base(scope)?;
                let git = git_read(&inner);
                let diff = git.diff_summary(&read.ctx, &read.path, scope, base.as_deref());
                diff.await
                    .map(|diff| json!(diff))
                    .map_err(|e| git_failure(&inner, e))
            }
            GetFileDiff {
                worktree_id,
                scope,
                file,
                context,
            } => file_diff(&inner, worktree_id, scope, file, context, until).await,
            GetCommitInfo { worktree_id } => {
                let read = reader(&inner, &worktree_id, until).await?;
                let info = git_read(&inner).commit_info(&read.ctx, &read.path).await;
                info.map(|info| json!(info))
                    .map_err(|e| git_failure(&inner, e))
            }
            _ => unreachable!("worktree dispatch"),
        }
    })
    .await
}

/// The creation that `CreateWorktree` runs, for `sessions::start_in`. Returns
/// the durable `Creating` summary. Wait for `Ready` outside the command
/// reader and check again under Edit before launching.
#[allow(dead_code)] // C
pub(crate) async fn create_for_session(
    inner: &Arc<Inner>,
    workspace: WorkspaceId,
    root: RootId,
    name: String,
    base: Option<String>,
) -> Result<WorktreeSummary, Failure> {
    let until = Instant::now() + COMMAND_DEADLINE;
    create::create(inner, workspace, root, name, base, until).await
}

// ---- What the rest shares ----

/// A worktree that commands may use.
pub(crate) fn ready(inner: &Inner, id: &WorktreeId) -> Result<WorktreeSummary, Failure> {
    validate_id(&id.0, "wt_")?;
    let tree = inner.hub().ws.trees.get(id).cloned();
    let tree = tree.ok_or_else(unknown)?;
    match tree.state {
        WorktreeState::Ready => Ok(tree),
        WorktreeState::Creating | WorktreeState::Removing => Err(failure(
            ErrorCode::Busy,
            "The worktree is being created or removed",
        )),
        WorktreeState::Missing | WorktreeState::Failed { .. } => Err(failure(
            ErrorCode::Precondition,
            "The worktree isn't usable: refresh it",
        )),
    }
}

pub(crate) async fn root_record(
    store: &dyn WorkspaceStore,
    id: &RootId,
) -> Result<RootRecord, Failure> {
    let workspaces = store.workspaces().await.map_err(store_failure)?;
    let mut roots = workspaces.into_iter().flat_map(|w| w.roots);
    roots.find(|r| r.root_id == *id).ok_or_else(unknown)
}

async fn record(store: &dyn WorkspaceStore, id: &WorktreeId) -> Result<WorktreeRecord, Failure> {
    let trees = store.worktrees().await.map_err(store_failure)?;
    let mut trees = trees.into_iter();
    trees.find(|t| t.worktree_id == *id).ok_or_else(unknown)
}

/// A short file of git's own, without following a link or waiting on a pipe.
fn small_file(path: &Path) -> io::Result<Vec<u8>> {
    let flags = libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_NOCTTY;
    let file = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(flags)
        .open(path)?;
    let limit = 4 * MAX_PATH_BYTES as u64;
    if !file.metadata()?.is_file() || file.metadata()?.len() > limit {
        return Err(io::Error::other("not a short file"));
    }
    let mut bytes = Vec::new();
    file.take(limit).read_to_end(&mut bytes)?;
    Ok(bytes)
}

/// The git folder of a checkout of this root, found from git's files alone
/// (no process, no content). An error says that the checkout is gone or
/// belongs to another repository, so it is asked before git runs there.
pub(crate) fn git_dir(root: &RootRecord, checkout: &Path) -> Result<PathBuf, Failure> {
    let find = || -> io::Result<(PathBuf, PathBuf)> {
        let dot = checkout.join(".git");
        let dir = if std::fs::symlink_metadata(&dot)?.is_dir() {
            dot
        } else {
            let text = small_file(&dot)?;
            let path = text
                .strip_prefix(b"gitdir: ")
                .ok_or_else(|| io::Error::other("not a .git file"))?
                .trim_ascii_end();
            checkout.join(std::ffi::OsStr::from_bytes(path))
        }
        .canonicalize()?;
        let common = match small_file(&dir.join("commondir")) {
            Ok(text) => dir
                .join(std::ffi::OsStr::from_bytes(text.trim_ascii_end()))
                .canonicalize()?,
            Err(error) if error.kind() == io::ErrorKind::NotFound => dir.clone(),
            Err(error) => return Err(error),
        };
        Ok((dir, common))
    };
    match find() {
        Ok((dir, common)) if common == root.common_dir => Ok(dir),
        Ok(_) => Err(failure(ErrorCode::Precondition, "Repository changed")),
        Err(_) => Err(failure(
            ErrorCode::Precondition,
            "The checkout is missing or isn't a git worktree",
        )),
    }
}

fn leaf_of(path: &Path) -> Option<LeafId> {
    let meta = std::fs::symlink_metadata(path).ok()?;
    meta.is_dir().then(|| LeafId {
        dev: meta.dev(),
        ino: meta.ino(),
    })
}

/// The entries of the root's repository, main checkout first.
async fn entries(
    git: &atrium_git::Git,
    ctx: &GitCtx,
    root: &RootRecord,
) -> Result<Vec<WorktreeEntry>, GitError> {
    let entries = git.worktrees(ctx, &repo(root)).await?;
    if entries.first().is_none_or(|e| e.path != root.path) {
        return Err(GitError::Precondition("the main checkout changed".into()));
    }
    Ok(entries)
}

/// Whether git finished this checkout: what `add_worktree` asks of its own
/// (S7), from the entry and git's files.
fn is_complete(root: &RootRecord, t: &WorktreeRecord, entry: &WorktreeEntry) -> bool {
    !entry.locked
        && !entry.prunable
        && t.leaf.is_some()
        && leaf_of(&t.path) == t.leaf
        && git_dir(root, &t.path).is_ok_and(|dir| dir.join("index").is_file())
}

/// Stores a record and shows it. The rest of the summary stays what the
/// hub has: checks, threads and the last refresh belong to others.
async fn save(
    edit: &Edit<'_>,
    workspace: &WorkspaceId,
    t: &WorktreeRecord,
    change: impl FnOnce(&mut WorktreeSummary),
) -> Result<WorktreeSummary, StoreError> {
    edit.store().put_worktree(t).await?;
    let mut hub = edit.inner.hub();
    let old = hub.ws.trees.get(&t.worktree_id).cloned();
    let mut summary = WorktreeSummary {
        worktree_id: t.worktree_id.clone(),
        workspace_id: workspace.clone(),
        root_id: t.root_id.clone(),
        path: t.path.display().to_string(),
        kind: t.kind,
        branch: t.branch.clone(),
        head: old.as_ref().and_then(|o| o.head.clone()),
        base: t.base.clone(),
        state: t.state.clone(),
        git: old.as_ref().and_then(|o| o.git.clone()),
        checks: old.as_ref().and_then(|o| o.checks.clone()),
        threads: old.map(|o| o.threads).unwrap_or_default(),
        updated_at_ms: t.updated_ms,
    };
    change(&mut summary);
    hub.ws.post(ServerMessage::WorktreeUpdated {
        worktree: summary.clone(),
    });
    Ok(summary)
}

/// Why a creation or a removal isn't done.
enum Stop {
    /// Stored as `Failed`: nothing is under way any more.
    Failed(String),
    /// The record keeps its intent, and the next start ends it.
    Leave,
}

const STORE_RETRY: Duration = Duration::from_millis(200);
/// How long a removed worktree's record waits for reads of the same root to
/// end: the store refuses while one has a process recorded (S13).
const RECORD_PATIENCE: Duration = Duration::from_secs(30);

/// Stores how a creation or a removal ended, after the lock files that a
/// failed one left. While the disk is full the worktree stays as it is
/// shown, with its intent stored, until the store takes writes again or the
/// daemon drains or stops.
async fn settle(
    inner: &Arc<Inner>,
    workspace: &WorkspaceId,
    root: &RootRecord,
    t: &mut WorktreeRecord,
    cancel: &CancelToken,
    change: impl Fn(&mut WorktreeSummary),
) {
    t.updated_ms = now_ms();
    loop {
        let Some(edit) = patient_edit(inner).await else {
            return;
        };
        if matches!(t.state, WorktreeState::Failed { .. })
            && let Err((_, error)) =
                locks::record(&edit, root, &t.worktree_id, &t.path, t.branch.as_deref()).await
        {
            // The next start looks for them again.
            eprintln!("atriumd: a lock file's block wasn't stored: {error}");
        }
        match save(&edit, workspace, t, &change).await {
            Ok(_) => return,
            Err(StoreError::ReadOnly { .. }) if inner.phase() == Phase::Running => drop(edit),
            Err(StoreError::ReadOnly { .. }) => return,
            Err(error) => {
                eprintln!("atriumd: a worktree's state wasn't stored: {error}");
                inner.request_stop(true);
                return;
            }
        }
        tokio::select! {
            () = tokio::time::sleep(STORE_RETRY) => {}
            () = cancel.cancelled() => return,
        }
    }
}

// ---- Reads ----

struct Reader {
    tree: WorktreeSummary,
    path: PathBuf,
    ctx: GitCtx,
}

impl Reader {
    fn base(&self, scope: DiffScope) -> Result<Option<String>, Failure> {
        match (scope, &self.tree.base) {
            (DiffScope::Uncommitted, _) => Ok(None),
            (DiffScope::SinceBase, Some(base)) => Ok(Some(base.commit.clone())),
            (DiffScope::SinceBase, None) => Err(failure(
                ErrorCode::Precondition,
                "The worktree has no base: set one",
            )),
        }
    }
}

async fn reader(inner: &Arc<Inner>, id: &WorktreeId, until: Instant) -> Result<Reader, Failure> {
    let tree = ready(inner, id)?;
    blocks::check(inner, Action::Read)?;
    let root = root_record(inner.ws.store.as_ref(), &tree.root_id).await?;
    let path = PathBuf::from(&tree.path);
    git_dir(&root, &path)?;
    let stop = inner.ws.stop_token();
    let ctx = context(&tree.root_id, Some(id), &path, None, until, stop);
    Ok(Reader { tree, path, ctx })
}

async fn file_diff(
    inner: &Arc<Inner>,
    id: WorktreeId,
    scope: DiffScope,
    file: FileId,
    lines: DiffContext,
    until: Instant,
) -> Result<Value, Failure> {
    check_file(&file)?;
    let read = reader(inner, &id, until).await?;
    let base = read.base(scope)?;
    git_read(inner)
        .file_diff(&read.ctx, &read.path, scope, base.as_deref(), &file, lines)
        .await
        .map(|diff| json!(diff))
        .map_err(|e| git_failure(inner, e))
}

/// S18. Any kind of worktree.
async fn set_base(
    inner: &Arc<Inner>,
    id: WorktreeId,
    name: String,
    until: Instant,
) -> Result<Value, Failure> {
    check_ref(&name)?;
    let read = reader(inner, &id, until).await?;
    let root = root_record(inner.ws.store.as_ref(), &read.tree.root_id).await?;
    let commit = resolve(inner, &git_read(inner), &read.ctx, &root, &name).await?;
    let edit = inner.ws.edit(inner).await?;
    let tree = ready(inner, &id)?;
    let mut t = record(edit.store(), &id).await?;
    available(inner, until)?;
    t.base = Some(BaseRef { name, commit });
    t.updated_ms = now_ms();
    let summary = save(&edit, &tree.workspace_id, &t, |summary| {
        // It was counted from the base before.
        if let Some(git) = &mut summary.git {
            git.ahead_of_base = None;
        }
    })
    .await
    .map_err(store_failure)?;
    Ok(json!(summary))
}

async fn resolve(
    inner: &Inner,
    git: &atrium_git::Git,
    ctx: &GitCtx,
    root: &RootRecord,
    name: &str,
) -> Result<String, Failure> {
    git.resolve(ctx, &repo(root), name)
        .await
        .map_err(|e| match e {
            GitError::Failed { .. } => failure(ErrorCode::Precondition, "Unknown base"),
            e => git_failure(inner, e),
        })
}

/// S9: the user asked. It finds the state, the branch and the status, and
/// lifts the blocks of lock files that are gone (S13).
async fn refresh(inner: &Arc<Inner>, id: WorktreeId, until: Instant) -> Result<Value, Failure> {
    validate_id(&id.0, "wt_")?;
    let settled = |t: &WorktreeRecord| {
        if t.op.is_some() {
            return Err(failure(
                ErrorCode::Busy,
                "The worktree is being created or removed",
            ));
        }
        Ok(())
    };
    let (t, root, seen) = {
        let edit = inner.ws.edit(inner).await?;
        let t = record(edit.store(), &id).await?;
        settled(&t)?;
        let root = root_record(edit.store(), &t.root_id).await?;
        locks::clear(&edit, &t).await?;
        let seen = inner.hub().ws.trees.get(&id).and_then(|t| t.head.clone());
        (t, root, seen)
    };
    blocks::check(inner, Action::Read)?;
    let stop = inner.ws.stop_token();
    let ctx = context(&t.root_id, Some(&id), &t.path, None, until, stop);
    let git = git_read(inner);
    git_dir(&root, &root.path)?;
    let entry = entries(&git, &ctx, &root)
        .await
        .map_err(|e| git_failure(inner, e))?
        .into_iter()
        .find(|e| e.path == t.path && !e.bare);
    let failed = matches!(t.state, WorktreeState::Failed { .. });
    let here = entry.as_ref().is_some_and(|entry| {
        !entry.prunable
            && git_dir(&root, &t.path).is_ok()
            // A failed one is usable again only if git finished it.
            && (!failed || t.kind != WorktreeKind::Owned || is_complete(&root, &t, entry))
    });
    let status = if here {
        let base = t.base.as_ref().map(|b| b.commit.as_str());
        let status = git.status(&ctx, &t.path, base).await;
        Some(status.map_err(|e| git_failure(inner, e))?)
    } else {
        None
    };
    let edit = inner.ws.edit(inner).await?;
    let mut now = record(edit.store(), &id).await?;
    settled(&now)?;
    available(inner, until)?;
    let workspace = {
        let hub = inner.hub();
        let tree = hub.ws.trees.get(&id).ok_or_else(unknown)?;
        tree.workspace_id.clone()
    };
    let before = now.clone();
    now.state = match (here, before.state.clone()) {
        (true, _) => WorktreeState::Ready,
        (false, state @ WorktreeState::Failed { .. }) => state,
        (false, _) => WorktreeState::Missing,
    };
    if let Some(entry) = &entry
        && now.kind != WorktreeKind::Owned
    {
        // A branch over its cap isn't shown cut (S14).
        now.branch = entry
            .branch
            .clone()
            .filter(|branch| branch.len() <= MAX_REF_BYTES);
    }
    if now != before {
        now.updated_ms = now_ms();
    }
    let head = entry.and_then(|entry| entry.head);
    let change = |summary: &mut WorktreeSummary| {
        // Of two refreshes, the later status stays.
        let newer = |old: &atrium_protocol::git::GitSummary| {
            status
                .as_ref()
                .is_some_and(|new| new.computed_at_ms < old.computed_at_ms)
        };
        // And a commit that ended meanwhile isn't undone by what was read
        // before it.
        if summary.head == seen && !summary.git.as_ref().is_some_and(newer) {
            summary.head = head;
            summary.git = status.clone();
        }
    };
    let summary = save(&edit, &workspace, &now, change)
        .await
        .map_err(store_failure)?;
    Ok(json!(summary))
}

// ---- Start ----

/// Requirement 6, after the operations: creations and removals that a crash
/// interrupted. Acts only on a record's own `op`, leaf and branch, and runs
/// only automatic-safe git (S7, S9).
pub(crate) async fn recover(inner: &Arc<Inner>) -> Result<(), StartError> {
    for workspace in inner.ws.store.workspaces().await? {
        for mut t in inner.ws.store.worktrees().await? {
            let Some(op) = t.op.clone() else { continue };
            let mut roots = workspace.roots.iter();
            let Some(root) = roots.find(|r| r.root_id == t.root_id) else {
                continue;
            };
            let id = &workspace.workspace_id;
            let until = Instant::now() + COMMAND_DEADLINE;
            let stop = inner.ws.stop_token();
            let guard = RootWrite::acquire(inner, &root.root_id, Some(&t.worktree_id), until).await;
            let ctx = context(&t.root_id, Some(&t.worktree_id), &t.path, None, until, stop);
            let ended = match (&guard, op) {
                (
                    Ok(guard),
                    WorktreeOp::Create {
                        branch,
                        branch_created,
                        base_commit,
                    },
                ) => {
                    create::recover(
                        guard.git(),
                        &ctx,
                        root,
                        &mut t,
                        branch,
                        branch_created,
                        &base_commit,
                    )
                    .await
                }
                (
                    Ok(guard),
                    WorktreeOp::Remove {
                        branch, branch_tip, ..
                    },
                ) => {
                    let ended =
                        remove::recover(inner, guard.git(), &ctx, root, &t, branch, branch_tip);
                    match ended.await {
                        Ok(()) => continue,
                        Err(stop) => Err(stop),
                    }
                }
                (Err((_, message)), op) => {
                    if let WorktreeOp::Create {
                        branch,
                        branch_created,
                        ..
                    } = op
                    {
                        t.branch = branch_created.then_some(branch);
                    }
                    Err(Stop::Failed(format!(
                        "Interrupted by a restart, and not cleaned up: {message}"
                    )))
                }
            };
            match ended {
                Ok(()) => t.state = WorktreeState::Ready,
                Err(Stop::Failed(message)) => {
                    t.state = WorktreeState::Failed {
                        message: cut(&message, MAX_TEXT_BYTES),
                    };
                }
                Err(Stop::Leave) => continue,
            }
            t.op = None;
            t.updated_ms = now_ms();
            let edit = inner.ws.edit(inner).await.map_err(start_error)?;
            match save(&edit, id, &t, |_| {}).await {
                // A full disk doesn't stop the daemon from starting. The
                // intent is still stored, for the next start.
                Ok(_) | Err(StoreError::ReadOnly { .. }) => {}
                Err(error) => return Err(error.into()),
            }
        }
    }
    Ok(())
}
