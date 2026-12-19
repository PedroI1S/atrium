//! Where a session runs, and what its gate is told about it (contract
//! `m2-stage1.md` S1, M2S1-07a requirement 4). Resolved for every
//! incarnation, a resume included, right before its agent starts: the folder
//! and its git directories can have changed since the last one.
use std::ffi::OsStr;
use std::fs::{self, OpenOptions};
use std::io::{self, Read};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

use atrium_core::{LeafId, RootRecord};
use atrium_git::GitCtx;
use atrium_host::supervise::{CancelToken, ProcessOwner};
use atrium_protocol::limits::{COMMAND_DEADLINE, GIT_WORKTREE_TIMEOUT, MAX_PATH_BYTES};
use atrium_protocol::thread::Location;
use atrium_protocol::workspace::{
    WorkspaceId, WorktreeId, WorktreeKind, WorktreeState, WorktreeSummary,
};

use crate::Inner;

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
    let until = Instant::now() + GIT_WORKTREE_TIMEOUT + COMMAND_DEADLINE;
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

/// What the store and the hub say about a worktree.
pub(crate) struct Registered {
    pub(crate) tree: WorktreeSummary,
    pub(crate) root: RootRecord,
    leaf: Option<LeafId>,
}

/// A worktree's folder as it was found. Two that are equal are the same
/// folder with the same git directory, not only the same path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Folder {
    id: (u64, u64),
    git_dir: PathBuf,
}

impl Registered {
    pub(crate) async fn load(inner: &Inner, id: &WorktreeId) -> Result<Self, String> {
        let gone = || "the worktree is gone".to_owned();
        let store = &inner.ws.store;
        let records = store.worktrees().await.map_err(|error| error.to_string())?;
        let workspaces = store
            .workspaces()
            .await
            .map_err(|error| error.to_string())?;
        let tree = inner.hub().ws.trees.get(id).cloned().ok_or_else(gone)?;
        let record = records
            .into_iter()
            .find(|record| record.worktree_id == *id)
            .ok_or_else(gone)?;
        let root = workspaces
            .into_iter()
            .filter(|workspace| workspace.workspace_id == tree.workspace_id)
            .flat_map(|workspace| workspace.roots)
            .find(|root| root.root_id == tree.root_id)
            .ok_or("the worktree's repository isn't in the workspace any more")?;
        Ok(Self {
            tree,
            root,
            leaf: record.leaf,
        })
    }

    /// Shows, from the disk alone, that the worktree's folder is the one that
    /// was registered: no link and no replacement, a checkout of its
    /// repository, and for a linked worktree the one that git has at this
    /// path. Without it, whatever is at the path now would be used in the
    /// worktree's name. Nothing holds the folder afterwards, so this is asked
    /// right before each use.
    pub(crate) fn find(&self) -> Result<Folder, String> {
        let replaced = || "the worktree's folder was replaced".to_owned();
        let path = Path::new(&self.tree.path);
        let found = fs::symlink_metadata(path).map_err(|_| "the worktree's folder is gone")?;
        let id = (found.dev(), found.ino());
        if !found.is_dir()
            || fs::canonicalize(path).ok().as_deref() != Some(path)
            || self.leaf.is_some_and(|leaf| (leaf.dev, leaf.ino) != id)
        {
            return Err(replaced());
        }
        let git_dir = crate::worktrees::git_dir(&self.root, path)
            .map_err(|_| "the folder isn't a worktree of its repository any more")?;
        // A main checkout's git directory is the common one. A linked one's
        // is inside it and names the folder it belongs to: another
        // worktree's, copied here, names another.
        let own = if self.tree.kind == WorktreeKind::Main {
            path == self.root.path && git_dir == self.root.common_dir
        } else {
            git_dir.starts_with(self.root.common_dir.join("worktrees"))
                && owner(&git_dir).is_ok_and(|owner| owner == path.join(".git"))
        };
        if !own {
            return Err("the folder is another worktree of its repository now".into());
        }
        Ok(Folder { id, git_dir })
    }
}

/// The `.git` file that a linked worktree's git directory says is its own.
fn owner(git_dir: &Path) -> io::Result<PathBuf> {
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(git_dir.join("gitdir"))?;
    let limit = MAX_PATH_BYTES + "/.git\n".len();
    let mut text = Vec::new();
    if !file.metadata()?.is_file() || file.take(limit as u64 + 1).read_to_end(&mut text)? > limit {
        return Err(io::Error::other("not a gitdir file"));
    }
    // Relative to the git directory with `worktree.useRelativePaths`.
    git_dir
        .join(OsStr::from_bytes(text.trim_ascii_end()))
        .canonicalize()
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
    let registered = Registered::load(inner, worktree_id).await?;
    let before = registered.find()?;
    let (tree, root) = (&registered.tree, &registered.root);
    if tree.workspace_id != *workspace_id {
        return Err("the worktree isn't in the workspace any more".into());
    }
    let folder = PathBuf::from(&tree.path);
    // Automatic-safe: it reads no content of the repository (S9).
    let ctx = GitCtx {
        owner: ProcessOwner::Git {
            op: None,
            root: Some(root.root_id.clone()),
            worktree: Some(worktree_id.clone()),
            path: folder.clone(),
        },
        deadline: Instant::now() + COMMAND_DEADLINE,
        cancel,
    };
    let info = crate::workspaces::git_read(inner)
        .discover(&ctx, &folder)
        .await
        .map_err(|error| format!("the worktree can't be used: {error}"))?;
    if info.repo.common_dir != root.common_dir
        || info.is_main != (tree.kind == WorktreeKind::Main)
        || registered.find()? != before
    {
        return Err("the folder was replaced, or belongs to another repository now".into());
    }
    let mut git_dirs = vec![before.git_dir];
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
