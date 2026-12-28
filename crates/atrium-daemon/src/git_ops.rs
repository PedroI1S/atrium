//! Commit, push, pull requests and merges as asynchronous operations
//! (contract `m2-stage1.md` §3.4, S3–S6, S13, S14).
//!
//! A command checks its input, decides once, stores the operation
//! ([`begin`]) and answers. A task that no client can drop then waits for the root's
//! write lock, revalidates, runs git to the end and stores what was proved,
//! still under the lock. Everything that can go wrong after the answer is an
//! outcome of the operation, `Refused` if nothing was run.
//!
//! **Stopping.** [`track`] admits an operation only while the daemon runs,
//! and counts it until its outcome is stored:
//! - `Draining`: new operations are refused, and so is one that still waits
//!   for its root's lock. One that holds it runs to its own end, and the
//!   daemon doesn't stop before (`Inner::running_turns` counts it).
//! - `Stopping`: every operation is cancelled. One that holds its root's lock
//!   may still start the processes that its cleanup needs, until
//!   `workspaces::stop_all` is over.

mod outcome;
#[cfg(test)]
mod tests;

use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use atrium_core::RootRecord;
use atrium_git::{GitCtx, GitError, MergeSpec, PushSpec, Repo};
use atrium_host::supervise::{CancelToken, ProcessOwner};
use atrium_protocol::git::*;
use atrium_protocol::limits::*;
use atrium_protocol::wire::{DaemonCommand, ErrorCode, ServerMessage};
use atrium_protocol::workspace::*;
use serde_json::{Value, json};
use tokio::sync::Notify;

use crate::blocks::{self, Action};
use crate::commands::{Decision, run_decided};
use crate::workspaces::*;
use crate::worktrees::{self, check_checkout, ready, root_record};
use crate::{Failure, Inner, Phase, StartError, failure, now_ms, store_failure};
use outcome::{push_failed, refused, unprinted, url_display};

/// Operations at once, the ones that wait for a lock included.
const MAX_RUNNING: usize = 32;
/// Previews kept. Past it the least useful one goes: used, then oldest.
const MAX_PREVIEWS: usize = 64;

#[derive(Default)]
pub(crate) struct State {
    running: Mutex<Running>,
    ended: Notify,
    previews: Mutex<HashMap<PreviewId, Preview>>,
}

/// Git operations, worktree creations and removals. Each has a number of its
/// own: a worktree's removal can start while the task that created it, or
/// that failed to remove it, still ends, and both have the worktree's id.
#[derive(Default)]
struct Running {
    last: u64,
    all: HashMap<u64, (String, CancelToken)>,
}

struct Preview {
    expires: Instant,
    used: bool,
    /// It showed a safety block, which isn't in the spec.
    blocked: bool,
    /// The worktree that the operation is recorded against.
    worktree: WorktreeId,
    spec: Spec,
}

#[derive(Clone)]
enum Spec {
    Push(PushSpec),
    Merge(MergeSpec),
}

fn locked<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// An operation that the daemon waits for when it drains and cancels when it
/// stops. Keep it until the outcome is stored.
pub(crate) struct Tracked {
    inner: Arc<Inner>,
    number: u64,
    pub(crate) cancel: CancelToken,
}

/// The phase is read under the lock that [`cancel_all`] takes after the phase
/// changed, so no operation is missed by it.
pub(crate) fn track(inner: &Arc<Inner>, id: &str) -> Result<Tracked, Failure> {
    let mut running = locked(&inner.ws.git_ops.running);
    if inner.phase() != Phase::Running {
        return Err(blocks::stopping());
    }
    if running.all.len() >= MAX_RUNNING {
        return Err(failure(ErrorCode::Busy, "Too many operations are running"));
    }
    let cancel = CancelToken::default();
    running.last += 1;
    let number = running.last;
    running.all.insert(number, (id.to_owned(), cancel.clone()));
    Ok(Tracked {
        inner: inner.clone(),
        number,
        cancel,
    })
}

impl Drop for Tracked {
    fn drop(&mut self) {
        let state = &self.inner.ws.git_ops;
        locked(&state.running).all.remove(&self.number);
        state.ended.notify_waiters();
        // A draining daemon may stop now.
        self.inner.quieter.notify_waiters();
    }
}

pub(crate) fn running(inner: &Inner) -> usize {
    locked(&inner.ws.git_ops.running).all.len()
}

pub(crate) fn cancel_all(inner: &Inner) {
    let running = locked(&inner.ws.git_ops.running);
    running.all.values().for_each(|(_, cancel)| cancel.cancel());
}

/// Returns once every operation, cancelled by [`cancel_all`], has stored its
/// outcome. The caller bounds the wait.
pub(crate) async fn stop_all(inner: &Arc<Inner>) {
    let state = &inner.ws.git_ops;
    loop {
        let ended = state.ended.notified();
        tokio::pin!(ended);
        ended.as_mut().enable();
        if running(inner) == 0 {
            return;
        }
        ended.await;
    }
}

/// The context of one call to git. `op` only for this module's operations.
pub(crate) fn context(
    root: &RootId,
    worktree: Option<&WorktreeId>,
    path: &Path,
    op: Option<&GitOpId>,
    deadline: Instant,
    cancel: &CancelToken,
) -> GitCtx {
    GitCtx {
        owner: ProcessOwner::Git {
            op: op.cloned(),
            root: Some(root.clone()),
            worktree: worktree.cloned(),
            path: path.into(),
        },
        deadline,
        cancel: cancel.clone(),
    }
}

/// For what has to happen after a cancel: that of the operation doesn't end
/// it, and a stop only when it waits no longer.
pub(crate) fn late_context(
    inner: &Inner,
    root: &RootId,
    worktree: &WorktreeId,
    path: &Path,
    op: Option<&GitOpId>,
) -> GitCtx {
    let until = Instant::now() + COMMAND_DEADLINE;
    let cancel = inner.ws.cleanup_token();
    context(root, Some(worktree), path, op, until, cancel)
}

/// A failed read, or a failed step of a command, as the command's answer.
pub(crate) fn git_failure(inner: &Inner, error: GitError) -> Failure {
    let code = match &error {
        GitError::Deadline | GitError::Timeout { .. } => return deadline(),
        GitError::Cancelled { .. } => return blocks::stopping(),
        GitError::Invalid(_) => ErrorCode::Invalid,
        GitError::VersionTooOld(_)
        | GitError::NotARepository
        | GitError::NotMainWorktree
        | GitError::Precondition(_)
        | GitError::Changed(_)
        | GitError::HeadMoved => ErrorCode::Precondition,
        GitError::Record(_) => {
            if matches!(
                inner.store.storage_status(),
                atrium_core::StorageStatus::ReadOnly { .. }
            ) {
                return failure(ErrorCode::StorageReadOnly, "Storage is full");
            }
            if inner.phase() != Phase::Running {
                return blocks::stopping();
            }
            if blocks::can_spawn(inner).is_err() {
                return blocks::blocked();
            }
            ErrorCode::Internal
        }
        _ => ErrorCode::GitFailed,
    };
    failure(code, error.to_string())
}

/// `Commit`, `PreparePush`, `Push`, `CreatePullRequest`, `PrepareMerge`,
/// `Merge`, `CancelGitOperation`.
pub(crate) async fn command(inner: &Arc<Inner>, command: DaemonCommand) -> Result<Value, Failure> {
    use DaemonCommand::*;
    if let CancelGitOperation { op_id } = command {
        // Not through `run_command`: a draining daemon waits for the running
        // operations, so cancelling them has to work then too.
        return cancel(inner, op_id).await;
    }
    run_decided(inner, move |inner, decision| async move {
        let (until, decision) = (decision.until, &decision);
        match command {
            Commit {
                worktree_id,
                request,
            } => commit(&inner, worktree_id, request, decision).await,
            PreparePush {
                worktree_id,
                remote,
            } => prepare_push(&inner, worktree_id, remote, until).await,
            CreatePullRequest {
                worktree_id,
                request,
            } => pull_request(&inner, worktree_id, request, decision).await,
            PrepareMerge {
                worktree_id,
                into,
                mode,
            } => prepare_merge(&inner, worktree_id, into, mode, until).await,
            Push { preview_id } => run_preview(&inner, preview_id, GitOpKind::Push, decision).await,
            Merge { preview_id } => {
                run_preview(&inner, preview_id, GitOpKind::Merge, decision).await
            }
            _ => unreachable!("git dispatch"),
        }
    })
    .await
}

async fn cancel(inner: &Arc<Inner>, id: GitOpId) -> Result<Value, Failure> {
    validate_id(&id.0, "op_")?;
    {
        let running = locked(&inner.ws.git_ops.running);
        if let Some((_, token)) = running.all.values().find(|(known, _)| *known == id.0) {
            token.cancel();
            return Ok(Value::Null);
        }
    }
    let ops = inner.ws.store.git_ops();
    let ops = tokio::time::timeout(COMMAND_DEADLINE, ops)
        .await
        .map_err(|_| deadline())?
        .map_err(store_failure)?;
    if ops.iter().any(|op| op.op_id == id) {
        return Err(failure(
            ErrorCode::Precondition,
            "The operation has already ended",
        ));
    }
    Err(unknown())
}

pub(crate) fn check_ref(name: &str) -> Result<(), Failure> {
    if name.is_empty()
        || !fits(name, MAX_REF_BYTES)
        || name.starts_with('-')
        || name.bytes().any(|b| b.is_ascii_control())
    {
        return Err(invalid("Invalid ref name"));
    }
    Ok(())
}

/// A name that git gave and an answer would show. Without it the answer
/// would say something else, such as that there is no branch.
pub(crate) fn shown_ref(name: &str) -> Result<(), Failure> {
    if !fits(name, MAX_REF_BYTES) {
        let why = "The name of the branch is too long for Atrium";
        return Err(failure(ErrorCode::Precondition, why));
    }
    Ok(())
}

/// Only what S14 bounds. `atrium-git` decodes the path and checks it.
pub(crate) fn check_file(file: &FileId) -> Result<(), Failure> {
    let id = file.0.as_bytes();
    if id.is_empty()
        || id.len() > 2 * MAX_PATH_BYTES
        || !id.len().is_multiple_of(2)
        || !id.iter().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
    {
        return Err(invalid("Invalid file id"));
    }
    Ok(())
}

// ---- Running an operation ----

struct Op {
    summary: GitOpSummary,
    tree: WorktreeSummary,
    root: RootRecord,
    tracked: Tracked,
}

/// What an operation ended as, and what has to be stored with it.
struct Ended {
    /// Held until everything is stored.
    guard: Option<RootWrite>,
    outcome: GitOpOutcome,
    /// S6: what the merge left is on the main worktree.
    residue: Option<String>,
}

impl From<GitOpOutcome> for Ended {
    fn from(outcome: GitOpOutcome) -> Self {
        Self {
            guard: None,
            outcome,
            residue: None,
        }
    }
}

impl Op {
    fn path(&self) -> &Path {
        Path::new(&self.tree.path)
    }
    fn context(&self, limit: Duration) -> GitCtx {
        // Each command has its own limit in atrium-git. This one covers the
        // reads around it too.
        context(
            &self.tree.root_id,
            Some(&self.tree.worktree_id),
            self.path(),
            Some(&self.summary.op_id),
            Instant::now() + limit + COMMAND_DEADLINE,
            &self.tracked.cancel,
        )
    }
    fn late_context(&self, inner: &Inner) -> GitCtx {
        let (root, worktree) = (&self.tree.root_id, &self.tree.worktree_id);
        let op = Some(&self.summary.op_id);
        late_context(inner, root, worktree, self.path(), op)
    }

    /// The root's lock, and then everything again that can have changed
    /// while waiting for it. A cancel is never late here: nothing was run.
    async fn lock(&self, inner: &Arc<Inner>, limit: Duration) -> Result<RootWrite, GitOpOutcome> {
        let guard = tokio::select! {
            biased;
            () = self.tracked.cancel.cancelled() => return Err(self.cancelled(inner, true)),
            guard = RootWrite::acquire(
                inner,
                &self.tree.root_id,
                Some(&self.tree.worktree_id),
                Instant::now() + limit,
            ) => guard.map_err(|(code, message)| {
                if code == ErrorCode::DeadlineExceeded {
                    self.not_run(inner, ErrorCode::Busy, "Another operation is using the repository")
                } else {
                    self.not_run(inner, code, &message)
                }
            })?,
        };
        self.still_there(inner).await?;
        Ok(guard)
    }

    async fn still_there(&self, inner: &Inner) -> Result<(), GitOpOutcome> {
        let look = async {
            ready(inner, &self.tree.worktree_id)?;
            let ctx = self.context(Duration::ZERO);
            check_checkout(&ctx, &self.root, self.path()).await
        };
        look.await
            .map_err(|(code, message)| self.not_run(inner, code, &message))
    }

    /// Why it ended before git ran. A stop ends the waits by the daemon's
    /// token or by the operation's own, whichever is seen first, and the
    /// outcome is the same.
    fn not_run(&self, inner: &Inner, code: ErrorCode, message: &str) -> GitOpOutcome {
        if self.tracked.cancel.is_cancelled() || inner.phase() == Phase::Stopping {
            self.cancelled(inner, true)
        } else {
            refused(code, message)
        }
    }

    fn cancelled(&self, inner: &Inner, cleaned: bool) -> GitOpOutcome {
        if inner.phase() == Phase::Stopping {
            GitOpOutcome::Interrupted { cleaned }
        } else {
            GitOpOutcome::Cancelled { cleaned }
        }
    }
}

/// A refused command has no history. Only an accepted operation can be
/// recovered as interrupted.
async fn begin(
    edit: &Edit<'_>,
    inner: &Arc<Inner>,
    worktree: &WorktreeId,
    kind: GitOpKind,
    decision: &Decision,
) -> Result<Op, Failure> {
    let tree = ready(inner, worktree)?;
    let action = match kind {
        GitOpKind::PullRequest => Action::Read,
        _ => Action::Write(&tree.root_id, Some(worktree)),
    };
    blocks::check(inner, action)?;
    let root = root_record(edit.store(), &tree.root_id).await?;
    available(inner, decision.until)?;
    let op_id = GitOpId(new_id("op_").map_err(internal)?);
    let tracked = track(inner, &op_id.0)?;
    let now = now_ms();
    let mut summary = GitOpSummary {
        op_id,
        worktree_id: worktree.clone(),
        kind,
        state: GitOpState::Running,
        started_at_ms: now,
        finished_at_ms: None,
    };
    decision.accept(inner, json!(summary))?;
    if let Err(error) = edit.store().put_git_op(&summary).await {
        let error = store_failure(error);
        if decision.needs_outcome(&error) {
            summary.state = GitOpState::Finished {
                outcome: refused(error.0, &error.1),
            };
            summary.finished_at_ms = Some(now_ms().max(now));
            match edit.store().put_git_op(&summary).await {
                Ok(()) => edit.post(ServerMessage::GitOpUpdated { op: summary }),
                Err(e) => {
                    eprintln!("atriumd: couldn't store the refusal: {e}");
                    inner
                        .hub()
                        .ws
                        .broadcast(&ServerMessage::GitOpUpdated { op: summary });
                }
            }
        }
        return Err(error);
    }
    edit.post(ServerMessage::GitOpUpdated {
        op: summary.clone(),
    });
    Ok(Op {
        summary,
        tree,
        root,
        tracked,
    })
}

/// Runs the operation in a task of its own. The answer is the `Running`
/// summary that [`begin`] stored.
fn launch<F>(inner: &Arc<Inner>, op: Op, run: impl FnOnce(Arc<Inner>, Arc<Op>) -> F) -> Value
where
    F: Future<Output = Ended> + Send + 'static,
{
    let answer = json!(op.summary);
    let op = Arc::new(op);
    let work = tokio::spawn(run(inner.clone(), op.clone()));
    let inner = inner.clone();
    tokio::spawn(async move {
        let ended = work.await.unwrap_or_else(|error| {
            eprintln!("atriumd: a git operation failed: {error}");
            let message = "Atrium failed while the operation ran".to_owned();
            Ended {
                guard: None,
                residue: (op.summary.kind == GitOpKind::Merge).then(|| message.clone()),
                outcome: GitOpOutcome::Unknown { message },
            }
        });
        finish(&inner, &op, ended).await;
    });
    answer
}

async fn finish(inner: &Arc<Inner>, op: &Op, ended: Ended) {
    let head = match (&ended.outcome, &ended.guard) {
        (GitOpOutcome::Committed { .. } | GitOpOutcome::Merged { .. }, Some(guard)) => {
            // Where HEAD is now: a hook may have committed on top. Asked in
            // the checkout that the context names.
            let here = Repo {
                main: op.path().into(),
                common_dir: op.root.common_dir.clone(),
            };
            let ctx = op.late_context(inner);
            guard.git().resolve(&ctx, &here, "HEAD").await.ok()
        }
        _ => None,
    };
    let mut summary = op.summary.clone();
    summary.finished_at_ms = Some(now_ms().max(summary.started_at_ms));
    // Before Edit, and while the guard keeps other writers of ours away. A
    // pull request writes nothing in the repository.
    let left = if summary.kind != GitOpKind::PullRequest
        && may_leave(&ended.outcome, ended.guard.is_some())
    {
        worktrees::find_locks(&op.root, op.path()).await
    } else {
        Vec::new()
    };
    summary.state = GitOpState::Finished {
        outcome: ended.outcome,
    };
    let Some(edit) = patient_edit(inner).await else {
        return;
    };
    let store = async {
        // The blocks first: a crash in between leaves the operation Running,
        // which recovery handles, and never an outcome without its block.
        if let Some(message) = ended.residue {
            add_residue(&edit, &summary, &message).await?;
        }
        worktrees::record_locks(&edit, &op.tree.root_id, &op.tree.worktree_id, &left).await?;
        edit.store()
            .put_git_op(&summary)
            .await
            .map_err(store_failure)
    };
    if let Err((_, error)) = store.await {
        // Nothing is shown that isn't stored. The next start ends it.
        eprintln!("atriumd: the outcome of a git operation wasn't stored: {error}");
        inner.request_stop(true);
        return;
    }
    if head.is_some() {
        // Read and posted under one lock: `ArchiveThread` changes the
        // summary's threads without Edit.
        let mut hub = inner.hub();
        if let Some(mut worktree) = hub.ws.trees.get(&op.tree.worktree_id).cloned() {
            worktree.head = head;
            hub.ws.post(ServerMessage::WorktreeUpdated { worktree });
        }
    }
    edit.post(ServerMessage::GitOpUpdated { op: summary });
}

/// For what must be stored whatever the client does. Edit is never held for
/// long, so a few deadlines in a row mean that the daemon can't go on.
pub(crate) async fn patient_edit(inner: &Arc<Inner>) -> Option<Edit<'_>> {
    for _ in 0..3 {
        if let Ok(edit) = inner.ws.edit(inner).await {
            return Some(edit);
        }
    }
    eprintln!("atriumd: the workspace state is stuck");
    inner.request_stop(true);
    None
}

/// Whether git may have left a lock file (S13). `cleaned` says nothing about
/// them: what is checked for it is the index and the files.
fn may_leave(outcome: &GitOpOutcome, locked: bool) -> bool {
    use GitOpOutcome::*;
    match outcome {
        // Also what is said when nobody knows how far it got.
        Unknown { .. } => true,
        // Where the push is noted may be what failed.
        Pushed { upstream_set, .. } => !upstream_set,
        Committed { .. } | Merged { .. } | PullRequest { .. } | Refused { .. } => false,
        // Without the root's lock nothing was run, and the lock files of
        // whoever has it are in use.
        Conflict { .. }
        | Failed { .. }
        | Cancelled { .. }
        | TimedOut { .. }
        | Interrupted { .. } => locked,
    }
}

async fn add_residue(edit: &Edit<'_>, op: &GitOpSummary, message: &str) -> Result<(), Failure> {
    let known =
        edit.inner.hub().ws.blocks.values().any(
            |b| matches!(&b.kind, BlockKind::MergeResidue { op_id, .. } if *op_id == op.op_id),
        );
    if known {
        return Ok(());
    }
    let block = Block {
        block_id: BlockId(new_id("blk_").map_err(internal)?),
        resource: BlockedResource::Worktree {
            worktree_id: op.worktree_id.clone(),
        },
        kind: BlockKind::MergeResidue {
            op_id: op.op_id.clone(),
            message: cut(message, MAX_TEXT_BYTES),
        },
        since_ms: now_ms(),
    };
    edit.store_then_post(
        edit.store().add_block(&block),
        ServerMessage::BlockUpdated {
            block: block.clone(),
        },
    )
    .await
}

pub(crate) fn repo(root: &RootRecord) -> Repo {
    Repo {
        main: root.path.clone(),
        common_dir: root.common_dir.clone(),
    }
}

// ---- Commit (S5) ----

async fn commit(
    inner: &Arc<Inner>,
    worktree: WorktreeId,
    request: CommitRequest,
    decision: &Decision,
) -> Result<Value, Failure> {
    validate_id(&worktree.0, "wt_")?;
    if request.files.is_empty() || request.files.len() > MAX_COMMIT_FILES {
        return Err(invalid("Invalid number of files"));
    }
    if request.message.trim().is_empty()
        || !fits(&request.message, MAX_COMMIT_MESSAGE_BYTES)
        || request.message.contains('\0')
    {
        return Err(invalid("Invalid commit message"));
    }
    if let Some(head) = &request.expected_head {
        check_ref(head)?;
    }
    request.files.iter().try_for_each(check_file)?;
    let edit = inner.ws.edit_until(inner, decision.until).await?;
    let op = begin(&edit, inner, &worktree, GitOpKind::Commit, decision).await?;
    Ok(launch(inner, op, move |inner, op| async move {
        let guard = match op.lock(&inner, GIT_COMMIT_TIMEOUT).await {
            Ok(guard) => guard,
            Err(outcome) => return outcome.into(),
        };
        let ctx = op.context(GIT_COMMIT_TIMEOUT);
        let outcome = match guard.git().commit(&ctx, op.path(), &request).await {
            Ok(commit) => GitOpOutcome::Committed { commit },
            Err(error) => op.outcome(&inner, error, None),
        };
        Ended {
            guard: Some(guard),
            outcome,
            residue: None,
        }
    }))
}

// ---- Previews (S3) ----

impl State {
    fn add_preview(&self, id: PreviewId, preview: Preview) {
        let mut previews = locked(&self.previews);
        while previews.len() >= MAX_PREVIEWS
            && let Some(last) = previews
                .iter()
                .min_by_key(|(_, p)| (!p.used, p.expires))
                .map(|(id, _)| id.clone())
        {
            previews.remove(&last);
        }
        previews.insert(id, preview);
    }
}

fn new_preview(
    inner: &Inner,
    worktree: WorktreeId,
    spec: Spec,
    blocked: bool,
) -> Result<(PreviewId, u64), Failure> {
    let id = PreviewId(new_id("pv_").map_err(internal)?);
    let ttl = inner.options.preview_ttl;
    inner.ws.git_ops.add_preview(
        id.clone(),
        Preview {
            expires: Instant::now() + ttl,
            used: false,
            blocked,
            worktree,
            spec,
        },
    );
    Ok((id, now_ms() + ttl.as_millis() as u64))
}

/// What a preview reads: a `Ready` worktree and its root, as registered, and
/// the context of the reads in the worktree.
async fn preview_target(
    inner: &Arc<Inner>,
    worktree: &WorktreeId,
    until: Instant,
) -> Result<(WorktreeSummary, RootRecord, GitCtx), Failure> {
    let edit = inner.ws.edit_until(inner, until).await?;
    let tree = ready(inner, worktree)?;
    blocks::check(inner, Action::Read)?;
    let root = root_record(edit.store(), &tree.root_id).await?;
    drop(edit);
    let path = Path::new(&tree.path);
    let stop = inner.ws.stop_token();
    let ctx = context(&tree.root_id, Some(worktree), path, None, until, stop);
    check_checkout(&ctx, &root, path).await?;
    Ok((tree, root, ctx))
}

const READ_REMOTE: &str = "Reading what to push, and where to,";

async fn prepare_push(
    inner: &Arc<Inner>,
    worktree: WorktreeId,
    remote: Option<String>,
    until: Instant,
) -> Result<Value, Failure> {
    if remote
        .as_ref()
        .is_some_and(|r| !fits(r, MAX_REMOTE_NAME_BYTES))
    {
        return Err(invalid("Invalid remote name"));
    }
    let (tree, _, ctx) = preview_target(inner, &worktree, until).await?;
    let spec = git_read(inner)
        .push_spec(&ctx, Path::new(&tree.path), remote.as_deref())
        .await
        .map_err(|e| worktrees::read_failure(inner, &worktree, unprinted(e, READ_REMOTE)))?;
    shown_ref(&spec.branch)?;
    shown_ref(&spec.dest_ref)?;
    if !fits(&spec.remote, MAX_REMOTE_NAME_BYTES) {
        return Err(failure(
            ErrorCode::Precondition,
            "The configured remote name is too long",
        ));
    }
    if !fits(&spec.url, MAX_PATH_BYTES) {
        return Err(failure(ErrorCode::Precondition, "The push URL is too long"));
    }
    available(inner, until)?;
    let held = Spec::Push(spec.clone());
    let (preview_id, expires_at_ms) = new_preview(inner, worktree, held, false)?;
    Ok(json!(PushPreview {
        preview_id,
        url_display: cut(&url_display(&spec.url), MAX_TEXT_BYTES),
        branch: spec.branch,
        commit: spec.commit,
        remote: spec.remote,
        dest_ref: spec.dest_ref,
        remote_tip: spec.remote_tip,
        commits: spec.commits,
        expires_at_ms,
    }))
}

async fn prepare_merge(
    inner: &Arc<Inner>,
    worktree: WorktreeId,
    into: String,
    mode: MergeMode,
    until: Instant,
) -> Result<Value, Failure> {
    check_ref(&into)?;
    let (tree, root, _) = preview_target(inner, &worktree, until).await?;
    let main = worktrees::main_of(inner, &tree.root_id)
        .ok_or_else(|| failure(ErrorCode::Precondition, "The main checkout is missing"))?;
    ready(inner, &main)?;
    let ctx = worktrees::in_main(inner, &root, until);
    let git = git_read(inner);
    // The branch that is checked out now: the user may have switched it.
    let branch = git
        .worktrees(&ctx, &repo(&root))
        .await
        .map_err(|e| git_failure(inner, e))?
        .into_iter()
        .find(|e| e.path == Path::new(&tree.path))
        .and_then(|e| e.branch)
        .ok_or_else(|| failure(ErrorCode::Precondition, "The worktree is on no branch"))?;
    shown_ref(&branch)?;
    let spec = git
        .merge_spec(&ctx, &root.path, &branch, &into, mode)
        .await
        .map_err(|e| match e {
            GitError::Failed { .. } => failure(ErrorCode::Precondition, "Unknown branch"),
            e => worktrees::read_failure(inner, &worktree, e),
        })?;
    let mut blockers: Vec<_> = spec
        .blockers
        .iter()
        .map(|b| cut(b, MAX_TEXT_BYTES))
        .collect();
    let blocked = blocks::check(inner, Action::Write(&tree.root_id, Some(&main))).is_err();
    if blocked {
        blockers.push("a safety block must be resolved first".into());
    }
    let omitted_blockers = blockers.len().saturating_sub(MAX_BLOCKERS) as u32;
    blockers.truncate(MAX_BLOCKERS);
    available(inner, until)?;
    let held = Spec::Merge(spec.clone());
    let (preview_id, expires_at_ms) = new_preview(inner, main.clone(), held, blocked)?;
    Ok(json!(MergePreview {
        preview_id,
        branch: spec.branch,
        branch_commit: spec.branch_commit,
        into: spec.into,
        into_commit: spec.into_commit,
        main_worktree_id: main,
        mode,
        blockers,
        omitted_blockers,
        expires_at_ms,
    }))
}

/// A preview that is used or expired still names its worktree, so it gives
/// an operation that was refused. One the daemon never had is unknown.
async fn run_preview(
    inner: &Arc<Inner>,
    id: PreviewId,
    kind: GitOpKind,
    decision: &Decision,
) -> Result<Value, Failure> {
    validate_id(&id.0, "pv_")?;
    let edit = inner.ws.edit_until(inner, decision.until).await?;
    let (worktree, spec, expires, used, blocked) = {
        let previews = locked(&inner.ws.git_ops.previews);
        let p = previews.get(&id).ok_or_else(unknown)?;
        let same = matches!(
            (&p.spec, kind),
            (Spec::Push(_), GitOpKind::Push) | (Spec::Merge(_), GitOpKind::Merge)
        );
        if !same {
            return Err(unknown());
        }
        let spec = p.spec.clone();
        (p.worktree.clone(), spec, p.expires, p.used, p.blocked)
    };
    let op = begin(&edit, inner, &worktree, kind, decision).await?;
    // Under Edit, like the look above: of two commands with one preview,
    // one finds it used.
    if let Some(preview) = locked(&inner.ws.git_ops.previews).get_mut(&id) {
        preview.used = true;
    }
    drop(edit);
    Ok(launch(inner, op, move |inner, op| async move {
        if used {
            return expired("The preview was already used").into();
        }
        if blocked {
            // It is gone now, or `begin` would have refused. A preview with
            // a blocker never merges, whatever became of the blocker.
            return GitOpOutcome::Refused {
                code: GitRefusal::PreviewChanged,
                message: "The safety block of the preview was resolved since".into(),
            }
            .into();
        }
        match spec {
            Spec::Push(spec) => push(&inner, &op, &spec, expires).await,
            Spec::Merge(spec) => merge(&inner, &op, &spec, expires).await,
        }
    }))
}

fn expired(message: &str) -> GitOpOutcome {
    GitOpOutcome::Refused {
        code: GitRefusal::PreviewExpired,
        message: message.into(),
    }
}

/// The time is asked twice: an expired preview doesn't get in the line for
/// the lock, and one can expire in it.
async fn lock_preview(
    inner: &Arc<Inner>,
    op: &Op,
    limit: Duration,
    expires: Instant,
) -> Result<RootWrite, GitOpOutcome> {
    in_time(expires)?;
    let guard = op.lock(inner, limit).await?;
    in_time(expires)?;
    Ok(guard)
}

/// Asked again after the revalidation, right before git writes: that runs a
/// dozen processes, so a preview can expire in it too.
fn in_time(expires: Instant) -> Result<(), GitOpOutcome> {
    if Instant::now() >= expires {
        return Err(expired("The preview has expired"));
    }
    Ok(())
}

/// S3's revalidation. `None` if the spec is what it was.
fn changed<T: PartialEq>(
    inner: &Inner,
    op: &Op,
    now: Result<T, GitError>,
    was: &T,
) -> Option<GitOpOutcome> {
    let message = match now {
        Ok(now) if now == *was => return None,
        Ok(_) => "The repository changed since the preview".to_owned(),
        // Not about the repository. Nothing was run.
        Err(
            error @ (GitError::Cancelled { .. }
            | GitError::Deadline
            | GitError::Timeout { .. }
            | GitError::Record(_)
            | GitError::Spawn(_)
            | GitError::Unknown(_)),
        ) => return Some(op.untouched(inner, error)),
        Err(error) => error.to_string(),
    };
    Some(GitOpOutcome::Refused {
        code: GitRefusal::PreviewChanged,
        message: cut(&message, MAX_TEXT_BYTES),
    })
}

/// S4.
async fn push(inner: &Arc<Inner>, op: &Op, spec: &PushSpec, expires: Instant) -> Ended {
    let guard = match lock_preview(inner, op, GIT_PUSH_TIMEOUT, expires).await {
        Ok(guard) => guard,
        Err(outcome) => return outcome.into(),
    };
    let ctx = op.context(GIT_PUSH_TIMEOUT);
    let now = guard.git().push_spec(&ctx, op.path(), Some(&spec.remote));
    let now = now.await.map_err(|e| unprinted(e, READ_REMOTE));
    let refused = changed(inner, op, now, spec).or_else(|| in_time(expires).err());
    let outcome = match refused {
        Some(outcome) => outcome,
        None => match guard.git().push(&ctx, op.path(), spec).await {
            Ok(upstream_set) => GitOpOutcome::Pushed {
                commit: spec.commit.clone(),
                upstream_set,
            },
            Err(error) => op.outcome(inner, push_failed(error), None),
        },
    };
    Ended {
        guard: Some(guard),
        outcome,
        residue: None,
    }
}

/// S6. `cleaned` is only what a check found: the one of `atrium-git`, or,
/// for an error that doesn't carry it, the previewed state found again.
async fn merge(inner: &Arc<Inner>, op: &Op, spec: &MergeSpec, expires: Instant) -> Ended {
    let guard = match lock_preview(inner, op, GIT_MERGE_TIMEOUT, expires).await {
        Ok(guard) => guard,
        Err(outcome) => return outcome.into(),
    };
    let git = guard.git();
    let spec_now = async |ctx: GitCtx| {
        git.merge_spec(&ctx, op.path(), &spec.branch, &spec.into, spec.mode)
            .await
    };
    let mut residue = None;
    let now = spec_now(op.context(GIT_MERGE_TIMEOUT)).await;
    let outcome = if let Some(outcome) = changed(inner, op, now, spec) {
        outcome
    } else if !spec.blockers.is_empty() {
        refused(ErrorCode::Precondition, &spec.blockers.join("; "))
    } else if let Err(outcome) = in_time(expires) {
        outcome
    } else {
        let ctx = op.context(GIT_MERGE_TIMEOUT);
        match git.merge(&ctx, op.path(), spec).await {
            Ok(commit) => GitOpOutcome::Merged { commit },
            Err(
                error @ (GitError::Precondition(_)
                | GitError::Invalid(_)
                | GitError::Changed(_)
                | GitError::NotMainWorktree),
            ) => op.outcome(inner, error, None),
            Err(error) => {
                let checked = matches!(
                    error,
                    GitError::Conflict { cleaned: true, .. }
                        | GitError::Failed { cleaned: true, .. }
                        | GitError::Timeout { cleaned: true }
                        | GitError::Cancelled { cleaned: true }
                );
                let clean = checked
                    || spec_now(op.late_context(inner))
                        .await
                        .is_ok_and(|now| now == *spec);
                if !clean {
                    residue = Some(format!(
                        "The merge of {} into {} left changes: {error}",
                        spec.branch, spec.into
                    ));
                }
                op.outcome(inner, error, Some(clean))
            }
        }
    };
    Ended {
        guard: Some(guard),
        outcome,
        residue,
    }
}

// ---- Pull requests ----

/// Not a git write: no lock. The worktree can't be removed meanwhile,
/// because the operation is stored as running.
async fn pull_request(
    inner: &Arc<Inner>,
    worktree: WorktreeId,
    request: PullRequestRequest,
    decision: &Decision,
) -> Result<Value, Failure> {
    validate_id(&worktree.0, "wt_")?;
    check_ref(&request.base)?;
    if request.title.trim().is_empty()
        || !fits(&request.title, MAX_PR_TITLE_BYTES)
        || request.title.chars().any(char::is_control)
        || !fits(&request.body, MAX_PR_BODY_BYTES)
        || request.body.contains('\0')
    {
        return Err(invalid("Invalid pull request title or body"));
    }
    let edit = inner.ws.edit_until(inner, decision.until).await?;
    let op = begin(&edit, inner, &worktree, GitOpKind::PullRequest, decision).await?;
    Ok(launch(inner, op, move |inner, op| async move {
        if let Err(outcome) = op.still_there(&inner).await {
            return outcome.into();
        }
        let ctx = op.context(GH_TIMEOUT);
        let result = git_op_read(&inner, &op.summary.op_id)
            .create_pr(&ctx, op.path(), &request)
            .await;
        match result {
            Ok(url) if fits(&url, MAX_PATH_BYTES) => GitOpOutcome::PullRequest { url },
            Ok(_) => GitOpOutcome::Unknown {
                message: "The pull request may exist, but its URL is too long for Atrium".into(),
            },
            Err(error) => op.outcome(&inner, error, None),
        }
        .into()
    }))
}

// ---- Start ----

/// Requirement 6, after the processes: an operation that a crash ended is
/// never called clean, because looking would read content (S9). Returns how
/// each one is to be stored once its lock files are blocked: until then
/// `Running` is what says that there may be some.
pub(crate) async fn recover(inner: &Arc<Inner>) -> Result<Vec<GitOpSummary>, StartError> {
    let edit = inner.ws.edit(inner).await.map_err(start_error)?;
    let mut interrupted = Vec::new();
    for mut op in edit.store().git_ops().await? {
        if op.state != GitOpState::Running {
            continue;
        }
        let outcome = match op.kind {
            GitOpKind::Commit | GitOpKind::Merge => GitOpOutcome::Interrupted { cleaned: false },
            GitOpKind::Push => GitOpOutcome::Unknown {
                message: "The daemon stopped during the push: the remote may have the commit"
                    .into(),
            },
            GitOpKind::PullRequest => GitOpOutcome::Unknown {
                message: "The daemon stopped: the pull request may have been created".into(),
            },
        };
        if op.kind == GitOpKind::Merge {
            let message = "The daemon stopped during a merge: check the main checkout";
            add_residue(&edit, &op, message)
                .await
                .map_err(start_error)?;
        }
        op.finished_at_ms = Some(now_ms().max(op.started_at_ms));
        op.state = GitOpState::Finished { outcome };
        interrupted.push(op);
    }
    Ok(interrupted)
}

pub(crate) fn start_error((_, message): Failure) -> StartError {
    std::io::Error::other(message).into()
}
