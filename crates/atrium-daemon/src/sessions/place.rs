//! Where a session runs, and what its gate is told about it (contract
//! `m2-stage1.md` S1, M2S1-07a requirement 4). Resolved for every
//! incarnation, a resume included, right before its agent starts: the folder
//! and its git directories can have changed since the last one.
use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Instant, SystemTime};

use atrium_core::{RootRecord, WorktreeRecord};
use atrium_host::supervise::CancelToken;
use atrium_protocol::limits::COMMAND_DEADLINE;
use atrium_protocol::thread::Location;
use atrium_protocol::wire::ErrorCode;
use atrium_protocol::workspace::{
    WorkspaceId, WorktreeId, WorktreeKind, WorktreeState, WorktreeSummary,
};

use crate::{Failure, Inner, failure, worktrees};

#[cfg(test)]
mod tests;

#[derive(Debug)]
pub(super) struct Place {
    /// Absolute, symlinks resolved.
    pub(super) cwd: PathBuf,
    pub(super) folder: Option<PathBuf>,
    pub(super) git_dirs: Vec<PathBuf>,
    pub(super) workspace_id: Option<WorkspaceId>,
}

impl Place {
    pub(super) fn home(inner: &Inner) -> Self {
        Self {
            cwd: inner.home.clone(),
            folder: None,
            git_dirs: Vec::new(),
            workspace_id: None,
        }
    }
}

/// Waits for a worktree that is being created. Creation bounds itself; this
/// bound only covers one that never says how it ended.
async fn ready(inner: &Inner, id: &WorktreeId) -> Result<WorktreeSummary, String> {
    let until = Instant::now() + worktrees::CREATED_WITHIN;
    let changes = inner.hub().ws.trees_changed.clone();
    loop {
        // Before the look, so a change right after it isn't missed.
        let changed = changes.notified();
        let tree = inner.hub().ws.trees.get(id).cloned();
        match tree {
            None => return Err("the worktree is gone".into()),
            Some(tree) => match &tree.state {
                WorktreeState::Ready => return Ok(tree),
                WorktreeState::Creating => {}
                WorktreeState::Failed { message } => {
                    return Err(format!("the worktree couldn't be created: {message}"));
                }
                WorktreeState::Missing | WorktreeState::Removing => {
                    return Err("the worktree isn't there any more".into());
                }
            },
        }
        if tokio::time::timeout_at(until.into(), changed)
            .await
            .is_err()
        {
            return Err("the worktree wasn't ready in time".into());
        }
    }
}

fn precondition(message: impl Into<String>) -> Failure {
    failure(ErrorCode::Precondition, message)
}

/// What the store and the hub say about a worktree.
#[derive(Clone)]
pub(crate) struct Registered {
    pub(crate) tree: WorktreeSummary,
    pub(crate) root: RootRecord,
    record: WorktreeRecord,
}

/// A worktree's folder as it was found.
#[derive(Debug, Clone)]
pub(crate) struct Folder {
    id: (u64, u64),
    born: Option<SystemTime>,
    git_dir: PathBuf,
}

impl Folder {
    /// Whether this is the folder that an earlier look found, not only the
    /// same path.
    pub(crate) fn is(&self, before: &Self) -> bool {
        self.id == before.id
            && self.git_dir == before.git_dir
            && !worktrees::born_later(before.born, self.born)
    }
}

impl Registered {
    /// `Precondition`: there is no such worktree any more. Any other error
    /// says nothing about the worktree.
    pub(crate) async fn load(inner: &Inner, id: &WorktreeId) -> Result<Self, Failure> {
        let gone = || precondition("the worktree is gone");
        let known = |error: Failure| match error.0 {
            ErrorCode::UnknownTarget => gone(),
            _ => error,
        };
        let store = inner.ws.store.as_ref();
        let record = worktrees::record(store, id).await.map_err(known)?;
        let root = worktrees::root_record(store, &record.root_id).await;
        let root = root.map_err(known)?;
        let tree = inner.hub().ws.trees.get(id).cloned().ok_or_else(gone)?;
        Ok(Self { tree, root, record })
    }

    /// Shows, from the disk alone, that the worktree's folder is the one that
    /// was registered: no link and no replacement, and the checkout that git
    /// has at this path. Without it, whatever is at the path now would be
    /// used in the worktree's name. Nothing holds the folder afterwards, so
    /// this is asked right before each use.
    fn find(&self) -> Result<Folder, Failure> {
        let path = Path::new(&self.tree.path);
        let git_dir = worktrees::git_dir(&self.root, path)?;
        let replaced = || precondition("The worktree's folder was replaced");
        let found = fs::symlink_metadata(path).map_err(|_| replaced())?;
        // `git_dir` allows a link above the folder, as git does. The gate
        // guards the folder by its name, so here there is none.
        if fs::canonicalize(path).ok().as_deref() != Some(path)
            || worktrees::made_again(&self.record)
        {
            return Err(replaced());
        }
        Ok(Folder {
            id: (found.dev(), found.ino()),
            born: worktrees::born(&found),
            git_dir,
        })
    }

    /// [`find`](Self::find) off the runtime's threads: the folder can be on a
    /// disk that doesn't answer. So never under `Edit`. `Precondition` is an
    /// answer about the folder; any other error isn't.
    pub(crate) async fn look(&self, stop: &CancelToken, until: Instant) -> Result<Folder, Failure> {
        let this = self.clone();
        crate::workspaces::disk(stop, until, move || this.find()).await
    }
}

/// Home at once; a worktree once it is ready and shown to be the recorded
/// folder of the recorded repository. A session in another folder would have
/// a gate that guards the wrong one. The folder is looked at last, and the
/// agent starts with nothing to wait for in between.
pub(super) async fn resolve(
    inner: &Arc<Inner>,
    location: &Location,
    cancel: CancelToken,
) -> Result<Place, String> {
    let Location::Worktree {
        workspace_id,
        worktree_id,
    } = location
    else {
        return Ok(Place::home(inner));
    };
    tokio::select! {
        tree = ready(inner, worktree_id) => tree?,
        () = cancel.cancelled() => return Err("stopped".into()),
    };
    let message = |(_, message): Failure| message;
    let registered = Registered::load(inner, worktree_id)
        .await
        .map_err(message)?;
    let (tree, root) = (&registered.tree, &registered.root);
    if tree.workspace_id != *workspace_id {
        return Err("the worktree isn't in the workspace any more".into());
    }
    let until = Instant::now() + COMMAND_DEADLINE;
    let before = registered.look(&cancel, until).await.map_err(message)?;
    let folder = PathBuf::from(&tree.path);
    // Automatic-safe: it reads no content of the repository (S9).
    let ctx = crate::git_ops::context(
        &root.root_id,
        Some(worktree_id),
        &folder,
        None,
        until,
        &cancel,
    );
    let info = crate::workspaces::git_read(inner)
        .discover(&ctx, &folder)
        .await
        .map_err(|error| format!("the worktree can't be used: {error}"))?;
    let now = registered.look(&cancel, until).await.map_err(message)?;
    if info.repo.common_dir != root.common_dir
        || info.is_main != (tree.kind == WorktreeKind::Main)
        || !now.is(&before)
    {
        return Err("The worktree's folder was replaced".into());
    }
    let mut git_dirs = vec![now.git_dir];
    if git_dirs[0] != root.common_dir {
        git_dirs.push(root.common_dir.clone());
    }
    Ok(Place {
        cwd: folder.clone(),
        folder: Some(folder),
        git_dirs,
        workspace_id: Some(workspace_id.clone()),
    })
}
