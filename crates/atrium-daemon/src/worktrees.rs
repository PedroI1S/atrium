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
#[cfg(test)]
mod tests;

use std::io::{self, Read};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use atrium_core::{LeafId, RootRecord, StoreError, WorkspaceStore, WorktreeOp, WorktreeRecord};
use atrium_git::{Git, GitCtx, GitError, WorktreeEntry};
use atrium_host::supervise::CancelToken;
use atrium_protocol::git::{DiffContext, DiffScope, FileId};
use atrium_protocol::limits::*;
use atrium_protocol::wire::{DaemonCommand, ErrorCode, ServerMessage};
use atrium_protocol::workspace::*;
use serde_json::{Value, json};

use crate::blocks::{self, Action};
use crate::commands::run_decided;
use crate::git_ops::{
    check_file, check_ref, context, git_failure, late_context, patient_edit, repo, shown_ref,
    start_error,
};
use crate::workspaces::*;
use crate::worktrees::locks::Left;
use crate::{Failure, Inner, Phase, StartError, failure, now_ms, store_failure};

/// For `sessions::start_in`, whose session waits for the worktree.
pub(crate) use create::{Creation, plan};
pub(crate) use locks::{find as find_locks, record as record_locks, recover as recover_locks};

/// Running creations and removals are counted in `git_ops::State`.
#[derive(Default)]
pub(crate) struct State {
    // Protected by Edit. A full disk can accept a block but refuse the
    // corresponding end. Close that intent before deleting its block.
    pending: std::sync::Mutex<Vec<(WorkspaceId, WorktreeRecord)>>,
}

impl Edit<'_> {
    fn pending_ends(&self) -> std::sync::MutexGuard<'_, Vec<(WorkspaceId, WorktreeRecord)>> {
        self.inner
            .ws
            .worktrees
            .pending
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    pub(crate) async fn close_before_ack(&self, resource: &BlockedResource) -> Result<(), Failure> {
        loop {
            let next = self
                .pending_ends()
                .iter()
                .find(|(_, t)| match resource {
                    BlockedResource::Root { root_id } => *root_id == t.root_id,
                    BlockedResource::Worktree { worktree_id } => *worktree_id == t.worktree_id,
                    _ => false,
                })
                .cloned();
            let Some((workspace, t)) = next else {
                return Ok(());
            };
            save(self, &workspace, &t, |_| {})
                .await
                .map_err(store_failure)?;
            self.pending_ends().retain(|(_, old)| *old != t);
        }
    }
}

fn uncertain(left: &[Left]) -> bool {
    left.iter()
        .any(|(kind, _)| matches!(kind, BlockKind::CleanupUnverified { .. }))
}

/// `git_ops::stop_all` stops creations and removals too.
pub(crate) async fn stop_all(_inner: &Arc<Inner>) {}

/// `RefreshWorktree`, `CreateWorktree`, `RemoveWorktree`, `SetWorktreeBase`,
/// `GetDiff`, `GetFileDiff`, `GetCommitInfo`.
pub(crate) async fn command(inner: &Arc<Inner>, command: DaemonCommand) -> Result<Value, Failure> {
    use DaemonCommand::*;
    run_decided(inner, move |inner, decision| async move {
        let until = decision.until;
        match command {
            RefreshWorktree { worktree_id } => refresh(&inner, worktree_id, until).await,
            CreateWorktree {
                workspace_id,
                root_id,
                name,
                base,
            } => create::create(&inner, workspace_id, root_id, name, base, &decision).await,
            RemoveWorktree {
                worktree_id,
                discard_changes,
                branch,
            } => remove::remove(&inner, worktree_id, discard_changes, branch, &decision).await,
            SetWorktreeBase { worktree_id, base } => {
                set_base(&inner, worktree_id, base, until).await
            }
            GetDiff { worktree_id, scope } => {
                let read = reader(&inner, &worktree_id, until).await?;
                let base = read.base(scope)?;
                let git = git_read(&inner);
                let diff = git.diff_summary(&read.ctx, &read.path, scope, base.as_deref());
                let mut diff = diff
                    .await
                    .map_err(|e| read_failure(&inner, &worktree_id, e))?;
                // `atrium-git` left out those that are too long as they are.
                let all = diff.files.len();
                diff.files.retain(|file| {
                    let mut paths = std::iter::once(&file.path).chain(&file.old_path);
                    paths.all(|path| fits(path, MAX_PATH_BYTES))
                });
                diff.omitted_files += (all - diff.files.len()) as u32;
                Ok(json!(diff))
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
                let info = info.map_err(|e| read_failure(&inner, &worktree_id, e))?;
                info.branch.as_deref().map_or(Ok(()), shown_ref)?;
                Ok(json!(info))
            }
            _ => unreachable!("worktree dispatch"),
        }
    })
    .await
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

/// `Busy` while the worktree is being created or removed.
pub(crate) fn not_changing(inner: &Inner, id: &WorktreeId) -> Result<(), Failure> {
    match ready(inner, id) {
        Err(failure) if failure.0 == ErrorCode::Busy => Err(failure),
        _ => Ok(()),
    }
}

/// A failed read in a worktree. If a removal overtook it, that is the reason.
pub(crate) fn read_failure(inner: &Inner, id: &WorktreeId, error: GitError) -> Failure {
    let busy = not_changing(inner, id).err();
    busy.unwrap_or_else(|| git_failure(inner, error))
}

/// The root's main checkout, which is registered with it.
pub(crate) fn main_of(inner: &Inner, root: &RootId) -> Option<WorktreeId> {
    let hub = inner.hub();
    let mut trees = hub.ws.trees.values();
    let main = trees.find(|t| t.root_id == *root && t.kind == WorktreeKind::Main);
    main.map(|t| t.worktree_id.clone())
}

/// For a read in the main checkout, whichever worktree it is for. A process
/// is recorded with the checkout where it runs, because that is what is
/// blocked if nobody knows what became of it (S13). A creation and a removal
/// write under their own worktree's name, also in main: main's blocks don't
/// stop them.
pub(crate) fn in_main(inner: &Inner, root: &RootRecord, until: Instant) -> GitCtx {
    let main = main_of(inner, &root.root_id);
    let stop = inner.ws.stop_token();
    context(&root.root_id, main.as_ref(), &root.path, None, until, stop)
}

pub(crate) async fn root_record(
    store: &dyn WorkspaceStore,
    id: &RootId,
) -> Result<RootRecord, Failure> {
    let workspaces = store.workspaces().await.map_err(store_failure)?;
    let mut roots = workspaces.into_iter().flat_map(|w| w.roots);
    roots.find(|r| r.root_id == *id).ok_or_else(unknown)
}

pub(crate) async fn record(
    store: &dyn WorkspaceStore,
    id: &WorktreeId,
) -> Result<WorktreeRecord, Failure> {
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
/// (no process, no content). It is asked before git runs there, because git
/// itself would go along with whatever is in the checkout's place. The error
/// says which it is: nothing, something else, a folder that git doesn't know,
/// or one of another repository or of another worktree of this one.
pub(crate) fn git_dir(root: &RootRecord, checkout: &Path) -> Result<PathBuf, Failure> {
    let refuse = |why: &str| Err(failure(ErrorCode::Precondition, why));
    match std::fs::symlink_metadata(checkout) {
        Ok(meta) if meta.is_dir() => {}
        Ok(_) => return refuse("The worktree's folder was replaced"),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return refuse("The worktree's folder is gone");
        }
        Err(error) => return refuse(&format!("The worktree's folder can't be read: {error}")),
    }
    // Git's folder for it, its repository, and for a linked worktree the
    // `.git` file that git has noted as its own.
    let read = || -> io::Result<(PathBuf, PathBuf, Option<PathBuf>)> {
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
        let noted = if dir == common {
            None
        } else {
            // It can be relative.
            let text = small_file(&dir.join("gitdir"))?;
            Some(dir.join(std::ffi::OsStr::from_bytes(text.trim_ascii_end())))
        };
        Ok((dir, common, noted))
    };
    let unknown = "The worktree's folder isn't one that git knows";
    let Ok((dir, common, noted)) = read() else {
        return refuse(unknown);
    };
    if common != root.common_dir {
        return refuse("The worktree's folder belongs to another repository now");
    }
    // Git keeps its folders for linked worktrees nowhere else.
    if noted.is_some() && dir.parent() != Some(&common.join("worktrees")) {
        return refuse(unknown);
    }
    let own = match &noted {
        // The main checkout, which is the only one to have the repository
        // itself.
        None => checkout == root.path,
        // If the place that git has noted is gone, it isn't this one.
        Some(noted) => {
            checkout != root.path
                && noted.canonicalize().is_ok_and(|noted| {
                    let dot = checkout.join(".git").canonicalize();
                    dot.is_ok_and(|dot| dot == noted)
                })
        }
    };
    if !own {
        return refuse("The worktree's folder is another worktree of its repository now");
    }
    Ok(dir)
}

/// [`git_dir`] off the runtime's threads, until the context's deadline or
/// cancel: the folder can be on a disk that doesn't answer.
pub(crate) async fn check_checkout(
    ctx: &GitCtx,
    root: &RootRecord,
    checkout: &Path,
) -> Result<(), Failure> {
    let (root, checkout) = (root.clone(), checkout.to_owned());
    disk_at(&checkout.clone(), &ctx.cancel, ctx.deadline, move || {
        git_dir(&root, &checkout).map(|_| ())
    })
    .await
}

/// The same for any other look at the disk.
async fn look<T: Send + 'static>(
    ctx: &GitCtx,
    work: impl FnOnce() -> T + Send + 'static,
) -> Result<T, GitError> {
    let path = match &ctx.owner {
        atrium_host::supervise::ProcessOwner::Git { path, .. } => path.as_path(),
        _ => Path::new(""),
    };
    disk_at(path, &ctx.cancel, ctx.deadline, move || Ok(work()))
        .await
        .map_err(|(code, message)| match code {
            ErrorCode::Busy if ctx.cancel.is_cancelled() => GitError::Cancelled { cleaned: true },
            ErrorCode::DeadlineExceeded => GitError::Deadline,
            _ => GitError::Precondition(message),
        })
}

/// A change to the disk, off the runtime's threads too. It is waited for
/// however long it takes, and the runtime waits for it at its end: whoever
/// holds the root's lock for it must not let go before it is done.
async fn change<T: Send + 'static>(
    git: &Arc<Git>,
    work: impl FnOnce(&Git) -> Result<T, GitError> + Send + 'static,
) -> Result<T, GitError> {
    let git = git.clone();
    let done = tokio::task::spawn_blocking(move || work(&git)).await;
    done.map_err(|e| GitError::Unknown(e.to_string()))?
}

// ---- What Atrium made (S7) ----
//
// A path and a `LeafId` aren't enough to know a folder again: many file
// systems give a new folder the inode of one that was just deleted. So the
// times when things were born count too. Atrium makes the folder soon after
// the record, and git makes its own folder for the worktree soon after that,
// and neither is ever made again for the same worktree.
//
// Sometimes the times prove nothing: there is no birth time, or the folder is
// older than its record. What doubt means depends on what is at stake. A
// removal and a cleanup would delete somebody's files, so they leave the
// folder alone and say what the user can do ([`Leaf::foreign`]). A session or
// a check works in the worktree that git has at this path, as the user could
// themselves, so only proof of another folder stops it ([`made_again`]).

/// From the record to its folder: the wait for the root's lock, and the looks
/// before the folder is made.
const LEAF_WITHIN: Duration = GIT_WORKTREE_TIMEOUT.saturating_add(COMMAND_DEADLINE);
/// From the folder to git's folder for it: the context of the creation.
const REGISTERED_WITHIN: Duration = GIT_WORKTREE_TIMEOUT.saturating_add(COMMAND_DEADLINE);
/// From the record to the end of its creation: both, and what is taken back
/// or stored at the end. For who waits for a worktree to be ready.
pub(crate) const CREATED_WITHIN: Duration = LEAF_WITHIN
    .saturating_add(REGISTERED_WITHIN)
    .saturating_add(COMMAND_DEADLINE)
    .saturating_add(COMMAND_DEADLINE);
/// A file system's clock is a little behind the one that stamps the record.
const CLOCK_SLACK: Duration = Duration::from_secs(2);

const REPLACED: &str = "the folder was replaced: it isn't the one that Atrium made. Move or \
                        delete it, run `git worktree prune`, then remove it here again";
const NO_BIRTH: &str = "this file system doesn't say when a folder was made, so Atrium can't \
                        tell whether the folder was replaced. Remove it with `git worktree \
                        remove`, then remove it here again";
const OLDER: &str = "the folder is older than Atrium's record of it, as after a change of the \
                     clock, so Atrium can't tell whether the folder was replaced. Remove it with \
                     `git worktree remove`, then remove it here again";

/// When a folder was made. `None` if its file system doesn't say.
pub(crate) fn born(meta: &std::fs::Metadata) -> Option<SystemTime> {
    meta.created().ok()
}

fn soon_after(first: SystemTime, then: SystemTime, limit: Duration) -> bool {
    then + CLOCK_SLACK >= first && then <= first + limit
}

/// What is at the path of a record whose folder Atrium made, or tried to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Leaf {
    Nothing,
    /// The folder that Atrium made, born then.
    Ours(SystemTime),
    /// Something else.
    Replaced,
    /// It has the recorded inode, and it can't be told for this reason.
    Unsure(&'static str),
}

impl Leaf {
    /// Why it may not be Atrium's to delete.
    fn foreign(self) -> Option<&'static str> {
        match self {
            Self::Nothing | Self::Ours(_) => None,
            Self::Replaced => Some(REPLACED),
            Self::Unsure(why) => Some(why),
        }
    }
}

fn leaf(t: &WorktreeRecord) -> io::Result<Leaf> {
    let meta = match std::fs::symlink_metadata(&t.path) {
        Ok(meta) => meta,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Leaf::Nothing),
        Err(error) => return Err(error),
    };
    let id = LeafId {
        dev: meta.dev(),
        ino: meta.ino(),
    };
    if !meta.is_dir() || t.leaf != Some(id) {
        return Ok(Leaf::Replaced);
    }
    let recorded = UNIX_EPOCH + Duration::from_millis(t.created_ms);
    Ok(match born(&meta) {
        Some(born) if soon_after(recorded, born, LEAF_WITHIN) => Leaf::Ours(born),
        Some(born) if born > recorded => Leaf::Replaced,
        Some(_) => Leaf::Unsure(OLDER),
        None => Leaf::Unsure(NO_BIRTH),
    })
}

/// For a session or a check: whether the folder at the record's path is
/// certainly another one than Atrium made. Never for a worktree that Atrium
/// didn't make: nothing is stored about its folder.
pub(crate) fn made_again(t: &WorktreeRecord) -> bool {
    t.leaf.is_some() && matches!(leaf(t), Ok(Leaf::Replaced))
}

/// The same for two looks at one path, whoever made the folder. An earlier
/// birth proves nothing: on macOS setting an older modification time moves
/// the birth back too.
pub(crate) fn born_later(before: Option<SystemTime>, now: Option<SystemTime>) -> bool {
    before.zip(now).is_some_and(|(before, now)| now > before)
}

async fn look_at_leaf(ctx: &GitCtx, t: &WorktreeRecord) -> Result<Leaf, GitError> {
    let t = t.clone();
    let looked = look(ctx, move || leaf(&t)).await?;
    looked.map_err(|e| GitError::Precondition(format!("the folder can't be read: {e}")))
}

/// Whether the worktree that git has in Atrium's folder is Atrium's too. The
/// user can empty the folder, prune, and add a worktree of their own there.
/// Its branch says nothing: an agent may switch it.
fn registered_here(root: &RootRecord, t: &WorktreeRecord, leaf: SystemTime) -> Result<(), String> {
    let dir = git_dir(root, &t.path).map_err(|(_, message)| {
        format!(
            "{message}. Move or delete the folder, run `git worktree prune`, then remove it \
             here again"
        )
    })?;
    let meta = std::fs::symlink_metadata(dir).map_err(|e| e.to_string())?;
    match born(&meta) {
        Some(born) if soon_after(leaf, born, REGISTERED_WITHIN) => Ok(()),
        Some(_) => Err(REPLACED.into()),
        None => Err(NO_BIRTH.into()),
    }
}

/// The commit of a local branch, or `None` if there is no such branch.
async fn tip(
    git: &atrium_git::Git,
    ctx: &GitCtx,
    root: &RootRecord,
    branch: &str,
) -> Result<Option<String>, GitError> {
    let name = format!("refs/heads/{branch}");
    let error = match git.resolve(ctx, &repo(root), &name).await {
        Ok(commit) => return Ok(Some(commit)),
        Err(error) => error,
    };
    // Git says the same of a name that it has and can't read.
    let GitError::Failed { stderr_tail, .. } = &error else {
        return Err(error);
    };
    if stderr_tail.trim() != "fatal: Needed a single revision" {
        return Err(error);
    }
    let common = root.common_dir.clone();
    match look(ctx, move || has_no_ref(&common, &name)).await? {
        Ok(true) => Ok(None),
        _ => Err(error),
    }
}

/// Whether git's files show that it has no ref of this name.
fn has_no_ref(common: &Path, name: &str) -> io::Result<bool> {
    if std::fs::metadata(common)?.is_dir() && common.join("reftable").try_exists()? {
        // Its tables can't be read here. Git refuses to go on with a broken
        // one, and says so in other words.
        return Ok(true);
    }
    // In this order: git packs a ref before it deletes its own file.
    match std::fs::symlink_metadata(common.join(name)) {
        Ok(meta) if meta.is_dir() => {}
        Ok(_) => return Ok(false),
        Err(error) if absent(&error) => {}
        Err(error) => return Err(error),
    }
    let packed = match std::fs::read(common.join("packed-refs")) {
        Ok(packed) => packed,
        Err(error) if absent(&error) => return Ok(true),
        Err(error) => return Err(error),
    };
    let mut lines = packed.split(|b| *b == b'\n');
    Ok(!lines.any(|line| line.splitn(2, |b| *b == b' ').nth(1) == Some(name.as_bytes())))
}

/// Nothing is there. Any other error says nothing about it.
fn absent(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
    )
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
        && matches!(leaf(t), Ok(Leaf::Ours(born)) if registered_here(root, t, born).is_ok())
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
    let mut summary = tree_summary(workspace, t, None);
    if let Some(old) = old {
        summary.head = old.head;
        summary.git = old.git;
        summary.checks = old.checks;
        summary.threads = old.threads;
    }
    change(&mut summary);
    hub.ws.post(ServerMessage::WorktreeUpdated {
        worktree: summary.clone(),
    });
    Ok(summary)
}

/// End a creation or removal that couldn't start. A late write failure
/// needs an outcome even if the store also refuses that outcome.
pub(crate) async fn report_failure(
    edit: &Edit<'_>,
    workspace: &WorkspaceId,
    t: &mut WorktreeRecord,
    error: &Failure,
) {
    if matches!(t.op, Some(WorktreeOp::Create { .. })) {
        t.branch = None;
    }
    t.state = failed(&error.1);
    t.op = None;
    t.updated_ms = now_ms();
    if let Err(e) = save(edit, workspace, t, |_| {}).await {
        eprintln!("atriumd: couldn't store the worktree failure: {e}");
        let hub = edit.inner.hub();
        let mut worktree = hub
            .ws
            .trees
            .get(&t.worktree_id)
            .cloned()
            .unwrap_or_else(|| tree_summary(workspace, t, None));
        worktree.state = t.state.clone();
        worktree.updated_at_ms = t.updated_ms;
        hub.ws
            .broadcast(&ServerMessage::WorktreeUpdated { worktree });
    }
}

fn failed(message: &str) -> WorktreeState {
    WorktreeState::Failed {
        message: cut(message, MAX_TEXT_BYTES),
    }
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

/// Stores blocks for what git left, and says whether they are. Otherwise the
/// daemon ends, and the intent stays stored for the next start.
async fn block_left(inner: &Inner, edit: &Edit<'_>, t: &WorktreeRecord, left: &[Left]) -> bool {
    let recorded = locks::record(edit, &t.root_id, &t.worktree_id, left).await;
    if let Err((_, error)) = &recorded {
        eprintln!("atriumd: what git left wasn't blocked: {error}");
        inner.request_stop(true);
    }
    recorded.is_ok()
}

/// Stores how a creation or a removal ended, after blocks for what its git
/// `left`. While the disk is full the worktree stays as it is shown, with its
/// intent stored, until the store takes writes again or the daemon drains or
/// stops.
async fn settle(
    inner: &Arc<Inner>,
    workspace: &WorkspaceId,
    t: &mut WorktreeRecord,
    left: &[Left],
    cancel: &CancelToken,
    change: impl Fn(&mut WorktreeSummary),
) {
    t.updated_ms = now_ms();
    let Some(mut edit) = patient_edit(inner).await else {
        return;
    };
    if !block_left(inner, &edit, t, left).await {
        return;
    }
    loop {
        match save(&edit, workspace, t, &change).await {
            Ok(_) => return,
            Err(StoreError::ReadOnly { .. }) => {
                if uncertain(left) {
                    edit.pending_ends().push((workspace.clone(), t.clone()));
                }
                if inner.phase() != Phase::Running {
                    return;
                }
                drop(edit);
            }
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
        let Some(next) = patient_edit(inner).await else {
            return;
        };
        edit = next;
        if uncertain(left) {
            let mut pending = edit.pending_ends();
            // An acknowledgement may already have stored this result.
            let Some(i) = pending.iter().position(|(_, old)| old == t) else {
                return;
            };
            pending.swap_remove(i);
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
    let stop = inner.ws.stop_token();
    let ctx = context(&tree.root_id, Some(id), &path, None, until, stop);
    check_checkout(&ctx, &root, &path).await?;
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
        .map_err(|e| read_failure(inner, &id, e))
}

/// S18. Any kind of worktree.
async fn set_base(
    inner: &Arc<Inner>,
    id: WorktreeId,
    name: String,
    until: Instant,
) -> Result<Value, Failure> {
    check_ref(&name)?;
    let tree = reader(inner, &id, until).await?.tree;
    let root = root_record(inner.ws.store.as_ref(), &tree.root_id).await?;
    let ctx = in_main(inner, &root, until);
    let commit = resolve(inner, &git_read(inner), &ctx, &root, &name).await?;
    let edit = inner.ws.edit_until(inner, until).await?;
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
    // Clearing a lock doesn't need git, an idle tree or permission to spawn.
    locks::clear(inner, &id, until).await?;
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
        let edit = inner.ws.edit_until(inner, until).await?;
        let t = record(edit.store(), &id).await?;
        settled(&t)?;
        let root = root_record(edit.store(), &t.root_id).await?;
        let seen = inner.hub().ws.trees.get(&id).and_then(|t| t.head.clone());
        (t, root, seen)
    };
    blocks::check(inner, Action::Read)?;
    let stop = inner.ws.stop_token();
    let ctx = context(&t.root_id, Some(&id), &t.path, None, until, stop);
    let git = git_read(inner);
    check_checkout(&ctx, &root, &root.path).await?;
    let entry = entries(&git, &in_main(inner, &root, until), &root)
        .await
        .map_err(|e| read_failure(inner, &id, e))?
        .into_iter()
        .find(|e| e.path == t.path && !e.bare);
    let here = {
        let (root, t, entry) = (root.clone(), t.clone(), entry.clone());
        let failed = matches!(t.state, WorktreeState::Failed { .. });
        look(&ctx, move || {
            entry.is_some_and(|entry| {
                !entry.prunable
                    && git_dir(&root, &t.path).is_ok()
                    // A failed one is usable again only if git finished it.
                    && (!failed || t.kind != WorktreeKind::Owned || is_complete(&root, &t, &entry))
            })
        })
        .await
        .map_err(|e| git_failure(inner, e))?
    };
    let status = if here {
        let base = t.base.as_ref().map(|b| b.commit.as_str());
        let status = git.status(&ctx, &t.path, base).await;
        let status = status.map_err(|e| read_failure(inner, &id, e))?;
        if status
            .upstream
            .as_ref()
            .is_some_and(|u| !fits(&u.name, MAX_REF_BYTES))
        {
            let branch = entry
                .as_ref()
                .and_then(|e| e.branch.as_deref())
                .unwrap_or("HEAD");
            return Err(failure(
                ErrorCode::Precondition,
                format!("The upstream name for branch {branch} is too long for Atrium"),
            ));
        }
        Some(status)
    } else {
        None
    };
    let edit = inner.ws.edit_until(inner, until).await?;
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
        entry.branch.as_deref().map_or(Ok(()), shown_ref)?;
        now.branch = entry.branch.clone();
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
    let mut ended_now = Vec::new();
    let mut removed = Vec::new();
    for workspace in inner.ws.store.workspaces().await? {
        for mut t in inner.ws.store.worktrees().await? {
            if t.state == WorktreeState::Removing && t.op.is_none() {
                // Legacy row from before single-write admission. Without
                // an intent, recovery must not continue a removal.
                let root = |r: &RootRecord| r.root_id == t.root_id;
                if workspace.roots.iter().any(root) {
                    t.state = failed("No removal intent was recorded. Refresh the worktree.");
                    t.updated_ms = now_ms();
                    ended_now.push((workspace.workspace_id.clone(), t, Vec::new()));
                }
                continue;
            }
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
            let mut gone = false;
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
                    gone = true;
                    remove::recover(inner, guard.git(), &ctx, root, &t, branch, branch_tip).await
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
                // Its record goes, once what it left is blocked.
                Ok(()) if gone => {}
                Ok(()) => t.state = WorktreeState::Ready,
                Err(Stop::Failed(message)) => {
                    t.state = failed(&message);
                    gone = false;
                }
                Err(Stop::Leave) => continue,
            }
            // However it ended now: the crash is what can have left them.
            let left = locks::find(root, &t.path).await;
            if gone && !left.is_empty() {
                t.state = failed(remove::BLOCKED_RECORD);
                gone = false;
            }
            if gone {
                removed.push((id.clone(), t));
            } else {
                t.op = None;
                t.updated_ms = now_ms();
                ended_now.push((id.clone(), t, left));
            }
        }
    }
    // Only now: a block of one would keep the others from being cleaned up.
    // And before the intents go, which are what finds these files again.
    {
        let edit = inner.ws.edit(inner).await.map_err(start_error)?;
        for (_, t, left) in &ended_now {
            let recorded = locks::record(&edit, &t.root_id, &t.worktree_id, left).await;
            recorded.map_err(start_error)?;
        }
    }
    // Nothing else runs yet, so a record in use is blocked for good, and a
    // full disk is left to the next start.
    let now = CancelToken::default();
    now.cancel();
    for (id, mut t) in removed {
        if let Err(Stop::Failed(message)) = remove::forget(inner, &t.worktree_id, &now).await {
            t.state = failed(&message);
            t.op = None;
            t.updated_ms = now_ms();
            ended_now.push((id, t, Vec::new()));
        }
    }
    let edit = inner.ws.edit(inner).await.map_err(start_error)?;
    for (id, t, left) in &ended_now {
        match save(&edit, id, t, |_| {}).await {
            // A full disk doesn't stop the daemon from starting. The intent
            // is still stored, for the next start.
            Err(StoreError::ReadOnly { .. }) if uncertain(left) => {
                edit.pending_ends().push((id.clone(), t.clone()));
            }
            Ok(_) | Err(StoreError::ReadOnly { .. }) => {}
            Err(error) => return Err(error.into()),
        }
    }
    Ok(())
}
