//! S13. Process admission and disposition share the workspace edit lock
//! with block changes and removals. Never acquire a root lock from here.
use std::io;
use std::path::Path;
use std::sync::{Arc, Weak};

use atrium_core::{ProcessRecord, StoreResult};
use atrium_host::BoxFuture;
use atrium_host::supervise::{self, ProcessId, ProcessIdentity, ProcessOwner, ProcessRecorder};
use atrium_protocol::git::GitOpId;
use atrium_protocol::limits::{BLOCKS_STOP_ALL, COMMAND_DEADLINE, MAX_TEXT_BYTES};
use atrium_protocol::thread::Cleanup;
use atrium_protocol::wire::{ErrorCode, ServerMessage};
use atrium_protocol::workspace::*;
use tokio::sync::watch;

use crate::workspaces::{Edit, WriteScope, cut, new_id, unknown, validate_id};
use crate::{Failure, Inner, Phase, StartError, failure, now_ms};

mod follow;

#[derive(Clone, Copy)]
pub(crate) enum Action<'a> {
    Probe(&'a Path),
    Read,
    Write(&'a RootId, Option<&'a WorktreeId>),
    Run(&'a WorkspaceId, &'a RootId, &'a WorktreeId, u32),
    Terminal(&'a WorktreeId),
}

fn covers(resource: &BlockedResource, action: Action<'_>) -> bool {
    use Action::*;
    match (resource, action) {
        (BlockedResource::Path { path }, Probe(p)) => Path::new(path) == p,
        (BlockedResource::Root { root_id }, Write(r, _) | Run(_, r, _, _)) => root_id == r,
        (
            BlockedResource::Worktree { worktree_id },
            Write(_, Some(w)) | Run(_, _, w, _) | Terminal(w),
        ) => worktree_id == w,
        (BlockedResource::Slot { workspace_id, slot }, Run(ws, _, _, s)) => {
            workspace_id == ws && *slot == s
        }
        _ => false,
    }
}

pub(crate) fn blocked() -> Failure {
    failure(
        ErrorCode::Blocked,
        "Resolve the safety block before continuing",
    )
}

pub(crate) fn check(inner: &Inner, action: Action<'_>) -> Result<(), Failure> {
    let hub = inner.hub();
    let blocks = &hub.ws.blocks;
    if blocks.len() >= BLOCKS_STOP_ALL || blocks.values().any(|b| covers(&b.resource, action)) {
        return Err(blocked());
    }
    Ok(())
}

/// Never the text of a safety block, which the user would look for.
pub(crate) fn stopping() -> Failure {
    failure(ErrorCode::Busy, "Daemon stopping")
}

pub(crate) fn can_spawn(inner: &Inner) -> Result<(), Failure> {
    check(inner, Action::Read)
}

pub(crate) fn write_target(
    inner: &Inner,
    r: &RootId,
    tree: Option<&WorktreeId>,
) -> Result<(), Failure> {
    let hub = inner.hub();
    if !hub
        .ws
        .spaces
        .values()
        .any(|ws| ws.roots.iter().any(|root| &root.root_id == r))
        || tree.is_some_and(|w| hub.ws.trees.get(w).is_none_or(|t| &t.root_id != r))
    {
        return Err(unknown());
    }
    Ok(())
}

/// Removal is independent of the global spawn threshold. Any block
/// belonging to a removed resource must keep that resource alive.
pub(crate) fn check_removal(
    inner: &Inner,
    ws: &WorkspaceSummary,
    roots: &[RootId],
    trees: &[WorktreeId],
) -> Result<(), Failure> {
    if inner.hub().ws.blocks.values().any(|b| match &b.resource {
        BlockedResource::Root { root_id } => roots.contains(root_id),
        BlockedResource::Worktree { worktree_id } => trees.contains(worktree_id),
        BlockedResource::Slot { workspace_id, .. } => workspace_id == &ws.workspace_id,
        BlockedResource::Path { path } => ws
            .roots
            .iter()
            .any(|r| roots.contains(&r.root_id) && r.path == *path),
    }) {
        return Err(blocked());
    }
    Ok(())
}

pub(crate) async fn acknowledge(edit: &Edit<'_>, id: BlockId) -> Result<(), Failure> {
    validate_id(&id.0, "blk_")?;
    let block = edit
        .inner
        .hub()
        .ws
        .blocks
        .get(&id)
        .cloned()
        .ok_or_else(unknown)?;
    if matches!(block.kind, BlockKind::LockFile { .. }) {
        return Err(failure(
            ErrorCode::Precondition,
            "Refresh after the lock file is gone",
        ));
    }
    if matches!(block.kind, BlockKind::CleanupUnverified { .. }) {
        edit.close_before_ack(&block.resource).await?;
    }
    edit.store_then_post(
        edit.store().remove_block(&id),
        ServerMessage::BlockRemoved {
            block_id: id.clone(),
        },
    )
    .await?;
    crate::checks::wake(edit.inner);
    Ok(())
}

/// Git reads, checks and terminals. Writes must use RootWrite::git so
/// every subprocess (including preflight and cleanup) checks its lock.
pub(crate) struct Recorder {
    inner: Weak<Inner>,
    write: Option<WriteScope>,
    /// An operation that takes no root lock (a pull request), admitted by
    /// `git_ops::track`. Only its own processes may use this recorder.
    op: Option<GitOpId>,
    /// Its processes that aren't accounted for yet.
    running: watch::Sender<Activity>,
    /// Those whose rows are kept up to date.
    followed: follow::Rows,
}

#[derive(Default)]
struct Activity {
    closed: bool,
    recording: usize,
    rows: Vec<ProcessId>,
}

struct Recording<'a>(&'a watch::Sender<Activity>);

impl Drop for Recording<'_> {
    fn drop(&mut self) {
        self.0.send_modify(|a| a.recording -= 1);
    }
}

impl Recorder {
    pub(crate) fn new(inner: &Arc<Inner>, write: Option<WriteScope>) -> Arc<Self> {
        Arc::new(Self {
            inner: Arc::downgrade(inner),
            write,
            op: None,
            running: Default::default(),
            followed: Default::default(),
        })
    }
    pub(crate) fn for_op(inner: &Arc<Inner>, op: &GitOpId) -> Arc<Self> {
        Arc::new(Self {
            inner: Arc::downgrade(inner),
            write: None,
            op: Some(op.clone()),
            running: Default::default(),
            followed: Default::default(),
        })
    }
    /// Seal this probe's recorder before releasing registration. Git may
    /// have handed off an intent to a task that hasn't been polled yet.
    pub(crate) async fn idle(&self) {
        self.running.send_modify(|a| a.closed = true);
        let _ = self
            .running
            .subscribe()
            .wait_for(|a| a.recording == 0 && a.rows.is_empty())
            .await;
    }
    fn ended(&self, id: ProcessId) {
        self.running
            .send_modify(|all| all.rows.retain(|one| *one != id));
    }
    fn inner(&self) -> Result<Arc<Inner>, String> {
        self.inner
            .upgrade()
            .ok_or_else(|| "daemon stopped".to_owned())
    }

    /// The phase rule, the same before and after the intent is stored.
    /// - `Draining`: git in a root and check runs go on. They were admitted
    ///   before: `available`, `RootWrite::acquire` and `track` refuse new
    ///   ones. Terminals and probes start something new.
    /// - `Stopping`: only who holds a root's lock, for its cleanup. Its
    ///   cancel keeps anything else from starting. Nothing at all once
    ///   `workspaces::stop_all` is over.
    fn may_start(&self, inner: &Inner, owner: &ProcessOwner) -> Result<(), Failure> {
        use ProcessOwner::*;
        let allowed = match inner.phase() {
            Phase::Running => true,
            Phase::Draining => matches!(owner, Git { root: Some(_), .. } | CheckRun { .. }),
            Phase::Stopping => {
                matches!(owner, Git { root: Some(_), .. })
                    && self.write.is_some()
                    && !inner.ws.is_closed()
            }
        };
        if allowed { Ok(()) } else { Err(stopping()) }
    }

    /// Runs for EACH intent, including subsequent processes of a single
    /// git call. Registration/removal cannot race this check and insert.
    fn admit(&self, inner: &Inner, owner: &ProcessOwner) -> Result<(), Failure> {
        use ProcessOwner::*;
        self.may_start(inner, owner)?;
        match owner {
            Git {
                root: None,
                path,
                op: None,
                worktree: None,
            } if self.write.is_none() => check(inner, Action::Probe(path)),
            Git {
                root: Some(r),
                worktree,
                op,
                ..
            } => {
                write_target(inner, r, worktree.as_ref())?;
                match &self.write {
                    Some(scope) if scope.permits(r, worktree.as_ref()) => {
                        check(inner, Action::Write(r, worktree.as_ref()))
                    }
                    None if *op == self.op => {
                        // A read of several processes can be overtaken by a
                        // removal, which saw none of them running.
                        if let Some(id) = worktree {
                            crate::worktrees::not_changing(inner, id)?;
                        }
                        can_spawn(inner)
                    }
                    _ => Err(unknown()),
                }
            }
            Git { .. } => Err(unknown()),
            Terminal { worktree, .. } | CheckRun { worktree, .. } => {
                let tree = inner
                    .hub()
                    .ws
                    .trees
                    .get(worktree)
                    .cloned()
                    .ok_or_else(unknown)?;
                if tree.state != WorktreeState::Ready {
                    return Err(failure(ErrorCode::Precondition, "Worktree is not ready"));
                }
                match owner {
                    CheckRun { slot, .. } => check(
                        inner,
                        Action::Run(&tree.workspace_id, &tree.root_id, worktree, *slot),
                    ),
                    _ => check(inner, Action::Terminal(worktree)),
                }
            }
        }
    }
}

impl ProcessRecorder for Recorder {
    fn intent(&self, owner: &ProcessOwner) -> BoxFuture<'_, Result<ProcessId, String>> {
        let owner = owner.clone();
        Box::pin(async move {
            let inner = self.inner()?;
            if !self.running.send_if_modified(|a| {
                if a.closed {
                    return false;
                }
                a.recording += 1;
                true
            }) {
                return Err("The probe has ended".into());
            }
            let recording = Recording(&self.running);
            // As `may_start` has it: who holds a root cleans up after a stop.
            let stop = match self.write {
                Some(_) => inner.ws.cleanup_token(),
                None => inner.ws.stop_token(),
            };
            let edit = inner.ws.edit_to_start(&inner, stop).await;
            let edit = edit.map_err(|e| e.1)?;
            self.admit(&inner, &owner).map_err(|e| e.1)?;
            let id = edit
                .store()
                .process_intent(&owner)
                .await
                .map_err(|e| e.to_string())?;
            self.running.send_modify(|all| all.rows.push(id));
            self.followed.add(id, &owner);
            drop(recording);
            // The phase can change even while the edit lock excludes
            // new blocks. No spawn is possible until we return the id, and
            // nothing waits between this last look and that. What happens
            // from there to the spawn is `atrium-git`'s.
            if let Err((_, message)) = self.may_start(&inner, &owner) {
                // Stops the daemon if the row can't be deleted: it would
                // read as a process that was never accounted for.
                self.clear(id).await;
                return Err(message);
            }
            Ok(id)
        })
    }
    fn confirm(
        &self,
        id: ProcessId,
        identity: &ProcessIdentity,
    ) -> BoxFuture<'_, Result<(), String>> {
        let identity = identity.clone();
        Box::pin(async move {
            let inner = self.inner()?;
            let (store, stop) = (&inner.ws.store, inner.ws.cleanup_token());
            store
                .process_confirm(id, &identity)
                .await
                .map_err(|e| e.to_string())?;
            self.followed.start(store, stop, id, identity);
            Ok(())
        })
    }
    fn clear(&self, id: ProcessId) -> BoxFuture<'_, ()> {
        self.followed.remove(id);
        Box::pin(async move {
            if let Ok(inner) = self.inner() {
                let clear = inner.ws.store.process_clear(id);
                let result = tokio::time::timeout(COMMAND_DEADLINE, clear).await;
                if !matches!(result, Ok(Ok(()))) {
                    // Restart handles any row still present conservatively.
                    eprintln!("atriumd: could not clear verified process {id:?}: {result:?}");
                    inner.request_stop(true);
                }
            }
            self.ended(id);
        })
    }
    fn unverified(&self, id: ProcessId, message: &str) -> BoxFuture<'_, ()> {
        self.followed.remove(id);
        let message = cut(message, MAX_TEXT_BYTES);
        Box::pin(async move {
            let Ok(inner) = self.inner() else {
                self.ended(id);
                return;
            };
            // Retiring is one transaction. A failed retirement must leave
            // the process row in place and prevent any further starts.
            let worker = inner.clone();
            let result = tokio::spawn(async move {
                let Ok(edit) = worker.ws.edit(&worker).await else {
                    worker.request_stop(true);
                    return;
                };
                if let Err(e) = retire_id(&edit, id, &message).await {
                    // Fail closed before the next admission can take Edit,
                    // even if the caller stopped waiting.
                    eprintln!("atriumd: failed to retire {id:?}: {e}");
                    worker.request_stop(true);
                }
            });
            let result = tokio::time::timeout(COMMAND_DEADLINE, result).await;
            if !matches!(result, Ok(Ok(()))) {
                eprintln!("atriumd: failed to retire {id:?}: {result:?}");
                inner.request_stop(true);
            }
            self.ended(id);
        })
    }
}

async fn retire_id(edit: &Edit<'_>, id: ProcessId, message: &str) -> StoreResult<()> {
    let row = edit
        .store()
        .processes()
        .await?
        .into_iter()
        .find(|p| p.id == id)
        .ok_or_else(|| io::Error::other("missing process intent"))?;
    retire(edit, row, message).await
}

async fn retire(edit: &Edit<'_>, row: ProcessRecord, message: &str) -> StoreResult<()> {
    use BlockedResource::*;
    let mut resources = Vec::new();
    match row.owner {
        ProcessOwner::Git {
            root: None, path, ..
        } => {
            let path = path
                .into_os_string()
                .into_string()
                .map_err(|_| io::Error::other("invalid git probe path"))?;
            resources.push(Path { path });
        }
        ProcessOwner::Git {
            root: Some(root_id),
            worktree,
            ..
        } => {
            resources.push(Root { root_id });
            if let Some(worktree_id) = worktree {
                resources.push(Worktree { worktree_id });
            }
        }
        ProcessOwner::Terminal {
            worktree: worktree_id,
            ..
        } => resources.push(Worktree { worktree_id }),
        ProcessOwner::CheckRun {
            worktree: worktree_id,
            slot,
            ..
        } => {
            let hub = edit.inner.hub();
            let t = hub
                .ws
                .trees
                .get(&worktree_id)
                .ok_or_else(|| io::Error::other("check process without worktree"))?;
            resources.push(Worktree { worktree_id });
            resources.push(Root {
                root_id: t.root_id.clone(),
            });
            resources.push(Slot {
                workspace_id: t.workspace_id.clone(),
                slot,
            });
        }
    }
    let blocks = resources
        .into_iter()
        .map(|resource| {
            Ok(Block {
                block_id: BlockId(new_id("blk_")?),
                resource,
                kind: BlockKind::CleanupUnverified {
                    message: message.into(),
                },
                since_ms: now_ms(),
            })
        })
        .collect::<io::Result<Vec<_>>>()?;
    edit.store()
        .process_retire_unverified(row.id, &blocks)
        .await?;
    let mut hub = edit.inner.hub();
    for block in blocks {
        hub.ws.post(ServerMessage::BlockUpdated { block });
    }
    Ok(())
}

pub(crate) async fn recover(inner: &Arc<Inner>) -> Result<(), StartError> {
    for row in inner.ws.store.processes().await? {
        let terminal = matches!(row.owner, ProcessOwner::Terminal { .. });
        let cleanup = if let Some(identity) = row.identity.clone() {
            let task = tokio::task::spawn_blocking(move || {
                if terminal {
                    atrium_host::pty::kill_recorded_session(&identity)
                } else {
                    supervise::kill_recorded(&identity)
                }
            });
            tokio::time::timeout(COMMAND_DEADLINE, task)
                .await
                .map_err(|_| io::Error::other("process recovery timed out"))?
                .unwrap_or(Cleanup::Unverified)
        } else {
            Cleanup::Unverified
        };
        if let ProcessOwner::CheckRun { run, .. } = &row.owner {
            crate::checks::recovered(inner, run, cleanup);
        }
        match cleanup {
            Cleanup::Verified => inner.ws.store.process_clear(row.id).await?,
            Cleanup::Unverified => {
                let edit = inner
                    .ws
                    .edit(inner)
                    .await
                    .map_err(|e| io::Error::other(e.1))?;
                retire(
                    &edit,
                    row,
                    "Process cleanup could not be verified after restart",
                )
                .await?;
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn admission_matrix() {
        let ws = WorkspaceId("a".into());
        let root = RootId("r".into());
        let tree = WorktreeId("t".into());
        let actions = [
            Action::Read,
            Action::Probe(Path::new("/p")),
            Action::Write(&root, None),
            Action::Write(&root, Some(&tree)),
            Action::Terminal(&tree),
            Action::Run(&ws, &root, &tree, 1),
            Action::Run(&ws, &root, &tree, 0),
        ];
        for (resource, expected) in [
            (
                BlockedResource::Root {
                    root_id: root.clone(),
                },
                [false, false, true, true, false, true, true],
            ),
            (
                BlockedResource::Worktree {
                    worktree_id: tree.clone(),
                },
                [false, false, false, true, true, true, true],
            ),
            (
                BlockedResource::Slot {
                    workspace_id: ws.clone(),
                    slot: 1,
                },
                [false, false, false, false, false, true, false],
            ),
            (
                BlockedResource::Path { path: "/p".into() },
                [false, true, false, false, false, false, false],
            ),
            (
                BlockedResource::Root {
                    root_id: RootId("other".into()),
                },
                [false; 7],
            ),
            (
                BlockedResource::Worktree {
                    worktree_id: WorktreeId("other".into()),
                },
                [false; 7],
            ),
            (
                BlockedResource::Slot {
                    workspace_id: WorkspaceId("other".into()),
                    slot: 1,
                },
                [false; 7],
            ),
        ] {
            assert_eq!(actions.map(|a| covers(&resource, a)), expected);
        }
    }
}
