//! Removing an owned worktree (S7). The intent first, then git's removal,
//! then the branch, if asked and still at the recorded tip, then the record.

use super::*;
use crate::git_ops::{Tracked, track};
use atrium_git::Git;
use atrium_protocol::git::GitOpState;
use atrium_protocol::terminal::TerminalState;
use atrium_protocol::thread::Location;

/// Where a removal stands, from the folder and from git's list.
enum Place {
    /// Our folder, and git has it.
    Present,
    /// Our folder, which git doesn't know (any more).
    Unregistered,
    /// No folder of ours, and git doesn't have it.
    Gone,
}

/// The folder is looked at first: if it isn't the one Atrium made, no git
/// command runs.
async fn place(
    git: &Git,
    ctx: &GitCtx,
    root: &RootRecord,
    t: &WorktreeRecord,
) -> Result<Place, GitError> {
    let refuse = |why: &str| Err(GitError::Precondition(why.into()));
    let leaf = look_at_leaf(ctx, t).await?;
    if let Some(why) = leaf.foreign() {
        if t.leaf.is_none() && t.state != WorktreeState::Ready {
            // The creation ended before it made a folder.
            return Ok(Place::Gone);
        }
        return refuse(why);
    }
    let registered = entries(git, ctx, root)
        .await?
        .iter()
        .any(|e| e.path == t.path);
    match (leaf, registered) {
        (Leaf::Ours(born), true) => {
            let (root, t) = (root.clone(), t.clone());
            let ours = look(ctx, move || registered_here(&root, &t, born));
            ours.await?.map_err(GitError::Precondition)?;
            Ok(Place::Present)
        }
        (_, true) => {
            // Atrium never prunes.
            refuse(
                "the folder is gone, but git still has the worktree: run `git worktree prune`, \
                 then remove it again",
            )
        }
        (Leaf::Ours(_), false) => Ok(Place::Unregistered),
        (_, false) => Ok(Place::Gone),
    }
}

/// S7, S13: no live session, terminal, run, operation or process. Call it
/// under Edit. Once the removal is stored under that same Edit, no read gets
/// a process there any more (`Recorder::admit`).
async fn idle(edit: &Edit<'_>, id: &WorktreeId) -> Result<(), Failure> {
    let busy = |what: &str| Err(failure(ErrorCode::Busy, format!("{what} in the worktree")));
    let live: Vec<_> = edit.inner.sessions().keys().cloned().collect();
    for thread in live {
        let listed = edit.inner.hub().thread(&thread).cloned();
        let summary = match listed {
            Some(summary) => Some(summary),
            // Archived, and its session is still ending.
            None => edit
                .inner
                .store
                .thread(&thread)
                .await
                .map_err(store_failure)?,
        };
        if summary.is_some_and(
            |s| matches!(&s.location, Location::Worktree { worktree_id, .. } if worktree_id == id),
        ) {
            return busy("A session is live");
        }
    }
    let store = edit.store();
    let terminals = store.terminals().await.map_err(store_failure)?;
    if terminals
        .iter()
        .any(|t| t.worktree_id == *id && !matches!(t.state, TerminalState::Exited { .. }))
    {
        return busy("A terminal is running");
    }
    let runs = store.open_runs().await.map_err(store_failure)?;
    if runs.iter().any(|r| r.summary.worktree_id == *id) {
        return busy("A check run is queued or running");
    }
    let ops = store.git_ops().await.map_err(store_failure)?;
    if ops
        .iter()
        .any(|op| op.worktree_id == *id && op.state == GitOpState::Running)
    {
        return busy("A git operation is running");
    }
    use atrium_host::supervise::ProcessOwner::*;
    let processes = store.processes().await.map_err(store_failure)?;
    if processes.iter().any(|row| match &row.owner {
        Git { worktree, .. } => worktree.as_ref() == Some(id),
        CheckRun { worktree, .. } | Terminal { worktree, .. } => worktree == id,
    }) {
        return busy("A command is still running");
    }
    Ok(())
}

/// The record, if it may be removed now.
async fn removable(
    inner: &Inner,
    edit: &Edit<'_>,
    id: &WorktreeId,
) -> Result<WorktreeRecord, Failure> {
    let t = record(edit.store(), id).await?;
    if t.kind != WorktreeKind::Owned {
        return Err(failure(
            ErrorCode::Precondition,
            "Atrium removes only the worktrees it created",
        ));
    }
    if t.op.is_some() {
        return Err(failure(
            ErrorCode::Busy,
            "The worktree is being created or removed",
        ));
    }
    blocks::check(inner, Action::Write(&t.root_id, Some(id)))?;
    idle(edit, id).await?;
    Ok(t)
}

pub(super) async fn remove(
    inner: &Arc<Inner>,
    id: WorktreeId,
    discard_changes: bool,
    deletion: BranchDeletion,
    until: Instant,
) -> Result<Value, Failure> {
    validate_id(&id.0, "wt_")?;
    let (t, root) = {
        let edit = inner.ws.edit_until(inner, until).await?;
        let t = removable(inner, &edit, &id).await?;
        let root = root_record(edit.store(), &t.root_id).await?;
        (t, root)
    };
    // What would be refused later is refused now, where the user sees why.
    let git = git_read(inner);
    let stop = inner.ws.stop_token();
    let ctx = context(&t.root_id, Some(&id), &t.path, None, until, stop);
    let failed = |e| git_failure(inner, e);
    match place(&git, &ctx, &root, &t).await.map_err(failed)? {
        Place::Present if !discard_changes => {
            check_checkout(&ctx, &root, &t.path).await?;
            let status = git.status(&ctx, &t.path, None).await.map_err(failed)?;
            if status.changed_files + status.untracked + status.conflicted > 0
                || status.overflow
                || status.operation.is_some()
            {
                return Err(failure(
                    ErrorCode::Precondition,
                    "The worktree has changes: commit or discard them",
                ));
            }
        }
        _ => {}
    }
    let branch_tip = match (&t.branch, deletion) {
        (None, _) | (_, BranchDeletion::Keep) => None,
        (Some(branch), _) => tip(&git, &ctx, &root, branch).await.map_err(failed)?,
    };

    let edit = inner.ws.edit_until(inner, until).await?;
    let now = removable(inner, &edit, &id).await?;
    if now.leaf != t.leaf || now.branch != t.branch {
        return Err(failure(ErrorCode::Precondition, "The worktree changed"));
    }
    let workspace = {
        let hub = inner.hub();
        let tree = hub.ws.trees.get(&id).ok_or_else(unknown)?;
        tree.workspace_id.clone()
    };
    available(inner, until)?;
    let tracked = track(inner, &id.0)?;
    let mut t = now;
    t.state = WorktreeState::Removing;
    t.op = Some(WorktreeOp::Remove {
        discard_changes,
        branch: deletion,
        branch_tip: branch_tip.clone(),
    });
    t.updated_ms = now_ms();
    save(&edit, &workspace, &t, |_| {})
        .await
        .map_err(store_failure)?;
    drop(edit);
    let task = Removal {
        inner: inner.clone(),
        workspace,
        root,
        t,
        discard_changes,
        deletion,
        branch_tip,
        tracked,
    };
    tokio::spawn(task.run());
    Ok(Value::Null)
}

struct Removal {
    inner: Arc<Inner>,
    workspace: WorkspaceId,
    root: RootRecord,
    t: WorktreeRecord,
    discard_changes: bool,
    deletion: BranchDeletion,
    branch_tip: Option<String>,
    tracked: Tracked,
}

impl Removal {
    async fn run(mut self) {
        let until = Instant::now() + GIT_WORKTREE_TIMEOUT;
        let guard = tokio::select! {
            biased;
            () = self.tracked.cancel.cancelled() => Err(failure(ErrorCode::Busy, "Daemon stopping")),
            guard = RootWrite::acquire(
                &self.inner,
                &self.t.root_id,
                Some(&self.t.worktree_id),
                until,
            ) => guard,
        };
        let ended = match &guard {
            Ok(guard) => self.unmake(guard.git()).await,
            Err((_, message)) => Err(Stop::Failed(format!("Not removed: {message}"))),
        };
        let Err(Stop::Failed(message)) = ended else {
            return;
        };
        self.t.state = WorktreeState::Failed {
            message: cut(&message, MAX_TEXT_BYTES),
        };
        self.t.op = None;
        let cancel = self.tracked.cancel.clone();
        let (workspace, root, t) = (&self.workspace, &self.root, &mut self.t);
        let branch = t.branch.clone();
        settle(&self.inner, workspace, root, t, branch, &cancel, |_| {}).await;
    }

    async fn unmake(&self, git: &Git) -> Result<(), Stop> {
        let (root, t) = (&self.root, &self.t);
        let limit = GIT_WORKTREE_TIMEOUT + COMMAND_DEADLINE;
        let ctx = self.context(limit, &self.tracked.cancel);
        let not_removed = |e: GitError| Stop::Failed(format!("Not removed: {e}"));
        if let Place::Present = place(git, &ctx, root, t).await.map_err(not_removed)? {
            let removed = git
                .remove_worktree(&ctx, &repo(root), &t.path, self.discard_changes)
                .await;
            // However git ended, what counts is what is there now.
            let late = self.context(COMMAND_DEADLINE, self.inner.ws.cleanup_token());
            match (place(git, &late, root, t).await, removed) {
                (Ok(Place::Gone | Place::Unregistered), _) => {}
                (_, Err(error)) => {
                    return Err(Stop::Failed(format!(
                        "Not removed, and files may be missing: {error}"
                    )));
                }
                (Err(error), _) => return Err(not_removed(error)),
                (Ok(Place::Present), Ok(())) => {
                    return Err(Stop::Failed("Not removed: git left it in place".into()));
                }
            }
        }
        let late = self.context(COMMAND_DEADLINE, self.inner.ws.cleanup_token());
        let cancel = &self.tracked.cancel;
        let tip = self.branch_tip.clone();
        complete(&self.inner, git, &late, root, t, self.deletion, tip, cancel).await
    }

    fn context(&self, limit: Duration, cancel: &CancelToken) -> GitCtx {
        context(
            &self.t.root_id,
            Some(&self.t.worktree_id),
            &self.t.path,
            None,
            Instant::now() + limit,
            cancel,
        )
    }
}

/// The steps after git's own removal, all of them automatic-safe, so that
/// recovery can end a removal here too.
#[allow(clippy::too_many_arguments)]
async fn complete(
    inner: &Arc<Inner>,
    git: &Git,
    ctx: &GitCtx,
    root: &RootRecord,
    t: &WorktreeRecord,
    deletion: BranchDeletion,
    branch_tip: Option<String>,
    cancel: &CancelToken,
) -> Result<(), Stop> {
    let failed = |e: GitError| Stop::Failed(format!("Not removed: {e}"));
    if let Place::Unregistered = place(git, ctx, root, t).await.map_err(failed)? {
        let leaf = t.leaf.map(|l| (l.dev, l.ino)).unwrap_or_default();
        let removed = git.remove_empty_leaf(&t.path, leaf).map_err(failed)?;
        if !removed && look_at_leaf(ctx, t).await.map_err(failed)? != Leaf::Nothing {
            return Err(Stop::Failed(
                "git no longer has the worktree, but its folder still has files. Delete the \
                 folder, then remove the worktree again"
                    .into(),
            ));
        }
    }
    if let (Some(branch), Some(expected)) = (&t.branch, branch_tip) {
        delete_branch(inner, git, ctx, root, t, branch, &expected, deletion).await?;
    }
    forget(inner, &t.worktree_id, cancel).await
}

#[allow(clippy::too_many_arguments)]
async fn delete_branch(
    inner: &Inner,
    git: &Git,
    ctx: &GitCtx,
    root: &RootRecord,
    t: &WorktreeRecord,
    branch: &str,
    expected: &str,
    deletion: BranchDeletion,
) -> Result<(), Stop> {
    let into = match (deletion, &t.base) {
        (BranchDeletion::Force, _) => None,
        (BranchDeletion::IfMerged, Some(base)) => Some(base.name.as_str()),
        _ => return Ok(()),
    };
    let result = async {
        // Gone already: a crash came after the deletion, or the user did it.
        if tip(git, ctx, root, branch).await?.is_none() {
            return Ok(());
        }
        // The base as a branch, if there is one: git prefers a tag.
        let into = match into {
            Some(into) => match tip(git, ctx, root, into).await? {
                Some(commit) => Some(commit),
                None => match git.resolve(ctx, &repo(root), into).await {
                    // Nothing to compare with: it isn't known to be merged.
                    Err(GitError::Failed { .. }) => return Ok(()),
                    commit => Some(commit?),
                },
            },
            None => None,
        };
        git.delete_branch(ctx, &repo(root), branch, expected, into.as_deref())
            .await
    }
    .await;
    match result {
        Ok(()) => Ok(()),
        // Not merged, or moved since: `IfMerged` keeps it.
        Err(GitError::Precondition(_) | GitError::Changed(_)) if into.is_some() => Ok(()),
        Err(_) if inner.phase() == Phase::Stopping => Err(Stop::Leave),
        Err(error) => Err(Stop::Failed(format!(
            "The folder was removed, but the branch {branch} was kept: {error}"
        ))),
    }
}

/// Deletes the record and its history, and shows it once that is stored.
async fn forget(inner: &Arc<Inner>, id: &WorktreeId, cancel: &CancelToken) -> Result<(), Stop> {
    let patience = Instant::now() + RECORD_PATIENCE;
    loop {
        let Some(edit) = patient_edit(inner).await else {
            return Err(Stop::Leave);
        };
        match edit.store().remove_worktree_record(id).await {
            Ok(dirs) => {
                let mut hub = inner.hub();
                let threads = hub.members(id);
                hub.ws.post(ServerMessage::WorktreeRemoved {
                    worktree_id: id.clone(),
                });
                for thread in &threads {
                    hub.thread_removed(thread);
                }
                drop(hub);
                crate::checks::unlink_logs(inner, dirs);
                return Ok(());
            }
            // A read of the same root has a process recorded.
            Err(StoreError::Busy(_)) if Instant::now() < patience && !cancel.is_cancelled() => {}
            // As in `settle`: a full disk doesn't keep a daemon from ending.
            Err(StoreError::ReadOnly { .. }) if inner.phase() == Phase::Running => {}
            Err(StoreError::ReadOnly { .. }) => return Err(Stop::Leave),
            Err(StoreError::Busy(_)) if inner.phase() != Phase::Running => return Err(Stop::Leave),
            Err(StoreError::Busy(why)) => {
                return Err(Stop::Failed(format!(
                    "The folder was removed, but the record is in use: {why}"
                )));
            }
            Err(error) => {
                eprintln!("atriumd: a removed worktree's record wasn't deleted: {error}");
                inner.request_stop(true);
                return Err(Stop::Leave);
            }
        }
        drop(edit);
        tokio::select! {
            () = tokio::time::sleep(STORE_RETRY) => {}
            () = cancel.cancelled() => return Err(Stop::Leave),
        }
    }
}

/// After a crash. If the folder is still there, the removal is not taken up
/// again: that would be git deleting files with no user action (S3, S9).
pub(super) async fn recover(
    inner: &Arc<Inner>,
    git: &Git,
    ctx: &GitCtx,
    root: &RootRecord,
    t: &WorktreeRecord,
    deletion: BranchDeletion,
    branch_tip: Option<String>,
) -> Result<(), Stop> {
    let interrupted =
        |why: &str| Stop::Failed(format!("The removal was interrupted by a restart: {why}"));
    git_dir(root, &root.path).map_err(|(_, message)| interrupted(&message))?;
    match place(git, ctx, root, t).await {
        Ok(Place::Present) => {
            return Err(interrupted(
                "the worktree is still there, and files may be missing",
            ));
        }
        Ok(Place::Gone | Place::Unregistered) => {}
        Err(error) => return Err(interrupted(&error.to_string())),
    }
    // Nothing else runs yet, so a record in use is blocked for good, and a
    // full disk is left to the next start.
    let now = CancelToken::default();
    now.cancel();
    complete(inner, git, ctx, root, t, deletion, branch_tip, &now).await
}
