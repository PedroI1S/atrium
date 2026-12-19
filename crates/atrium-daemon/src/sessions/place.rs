//! Where a session runs, and what its gate is told about it (contract
//! `m2-stage1.md` S1, M2S1-07a requirement 4). Resolved for every
//! incarnation, a resume included, right before its agent starts: the folder
//! and its git directories can have changed since the last one.
use std::fs::{self, OpenOptions};
use std::io::Read;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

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

/// The worktree's own git directory, from its `.git` entry: the folder
/// itself, or the one a linked worktree's file names.
fn git_dir(folder: &Path) -> Result<PathBuf, String> {
    let entry = folder.join(".git");
    let error = |error: std::io::Error| format!("{}: {error}", entry.display());
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(&entry)
        .map_err(error)?;
    let found = file.metadata().map_err(error)?;
    if found.is_dir() {
        return fs::canonicalize(&entry).map_err(error);
    }
    let unusable = || format!("{} doesn't name a git directory", entry.display());
    if !found.is_file() {
        return Err(unusable());
    }
    let limit = MAX_PATH_BYTES + "gitdir: \n".len();
    let mut text = Vec::new();
    file.take(limit as u64 + 1)
        .read_to_end(&mut text)
        .map_err(error)?;
    if text.len() > limit {
        return Err(unusable());
    }
    let text = String::from_utf8(text).map_err(|_| unusable())?;
    let named = text
        .strip_prefix("gitdir: ")
        .map(|path| path.trim_end_matches(['\n', '\r']))
        .filter(|path| !path.is_empty())
        .ok_or_else(unusable)?;
    fs::canonicalize(folder.join(named)).map_err(error)
}

/// Home at once; a worktree once it is ready and shown to be the recorded
/// folder of the recorded repository. A session in another folder would have
/// a gate that guards the wrong one.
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
    let tree = tokio::select! {
        tree = ready(inner, worktree_id) => tree?,
        () = cancel.cancelled() => return Err("stopped".into()),
    };
    let store = &inner.ws.store;
    let root = store
        .workspaces()
        .await
        .map_err(|error| error.to_string())?
        .into_iter()
        .filter(|workspace| workspace.workspace_id == *workspace_id)
        .flat_map(|workspace| workspace.roots)
        .find(|root| root.root_id == tree.root_id)
        .ok_or("the worktree's repository isn't in the workspace any more")?;
    let leaf = store
        .worktrees()
        .await
        .map_err(|error| error.to_string())?
        .into_iter()
        .find(|record| record.worktree_id == *worktree_id)
        .ok_or("the worktree is gone")?
        .leaf;
    let folder = PathBuf::from(&tree.path);
    let found = fs::symlink_metadata(&folder).map_err(|error| format!("{}: {error}", tree.path))?;
    if !found.is_dir()
        || fs::canonicalize(&folder).ok().as_ref() != Some(&folder)
        || leaf.is_some_and(|leaf| (leaf.dev, leaf.ino) != (found.dev(), found.ino()))
    {
        return Err("the worktree's folder was replaced".into());
    }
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
    let git_dir = git_dir(&folder)?;
    // A main checkout's git directory is the common one; a linked one's is
    // inside it. Anything else isn't the worktree that was registered.
    let own = if tree.kind == WorktreeKind::Main {
        info.is_main && git_dir == root.common_dir
    } else {
        !info.is_main && git_dir.starts_with(root.common_dir.join("worktrees"))
    };
    if info.repo.common_dir != root.common_dir || !own {
        return Err("the folder belongs to another repository now".into());
    }
    let mut git_dirs = vec![git_dir];
    if git_dirs[0] != root.common_dir {
        git_dirs.push(root.common_dir);
    }
    Ok(Place {
        cwd: folder.clone(),
        folder: Some(folder),
        git_dirs,
        workspace_id: Some(workspace_id.clone()),
    })
}
