//! Lock files that an interrupted write left (S13). Atrium never deletes
//! one: it blocks what the lock stops until a refresh finds the file gone.

use super::*;
use atrium_protocol::git::{GitOpKind, GitOpOutcome, GitOpState};

/// The lock files that a commit, merge or push of this worktree can leave.
/// What is in the common folder stops the whole root. Without a checkout
/// (`dir`) there is no index or HEAD of its own.
fn candidates(dir: Option<&Path>, common: &Path, branch: Option<&str>) -> Vec<(PathBuf, bool)> {
    let mut paths: Vec<_> = dir
        .iter()
        .flat_map(|dir| ["index.lock", "HEAD.lock"].map(|name| (dir.join(name), false)))
        .collect();
    paths.extend(
        ["packed-refs.lock", "config.lock"]
            .iter()
            .map(|name| (common.join(name), true)),
    );
    if let Some(branch) = branch {
        paths.push((common.join(format!("refs/heads/{branch}.lock")), true));
    }
    paths
}

/// Adds a block for each lock file there is, and none twice.
pub(crate) async fn record(
    edit: &Edit<'_>,
    root: &RootRecord,
    worktree: &WorktreeId,
    checkout: &Path,
    branch: Option<&str>,
) -> Result<(), Failure> {
    let dir = git_dir(root, checkout).ok();
    for (path, whole_root) in candidates(dir.as_deref(), &root.common_dir, branch) {
        if std::fs::symlink_metadata(&path).is_err() {
            continue;
        }
        // A path that can't be shown whole can't be found by the user.
        let Some(path) = path.to_str().map(str::to_owned) else {
            continue;
        };
        let known = edit
            .inner
            .hub()
            .ws
            .blocks
            .values()
            .any(|b| matches!(&b.kind, BlockKind::LockFile { path: p } if *p == path));
        if known {
            continue;
        }
        let block = Block {
            block_id: BlockId(new_id("blk_").map_err(internal)?),
            resource: if whole_root {
                BlockedResource::Root {
                    root_id: root.root_id.clone(),
                }
            } else {
                BlockedResource::Worktree {
                    worktree_id: worktree.clone(),
                }
            },
            kind: BlockKind::LockFile { path },
            since_ms: now_ms(),
        };
        edit.store_then_post(
            edit.store().add_block(&block),
            ServerMessage::BlockUpdated {
                block: block.clone(),
            },
        )
        .await?;
    }
    Ok(())
}

/// Lifts the lock blocks of a worktree and its root whose file is gone. Any
/// other answer about the file keeps the block.
pub(super) async fn clear(edit: &Edit<'_>, t: &WorktreeRecord) -> Result<(), Failure> {
    let gone: Vec<_> = {
        let hub = edit.inner.hub();
        let blocks = hub.ws.blocks.values().filter(|b| match &b.resource {
            BlockedResource::Worktree { worktree_id } => *worktree_id == t.worktree_id,
            BlockedResource::Root { root_id } => *root_id == t.root_id,
            _ => false,
        });
        blocks
            .filter(|b| match &b.kind {
                BlockKind::LockFile { path } => std::fs::symlink_metadata(path)
                    .is_err_and(|e| e.kind() == io::ErrorKind::NotFound),
                _ => false,
            })
            .map(|b| b.block_id.clone())
            .collect()
    };
    for block_id in gone {
        edit.store_then_post(
            edit.store().remove_block(&block_id),
            ServerMessage::BlockRemoved {
                block_id: block_id.clone(),
            },
        )
        .await?;
        crate::checks::wake(edit.inner);
    }
    Ok(())
}

/// Requirement 6, after the worktree intents. Which writes were interrupted
/// is read from what is stored, so a crash during recovery loses none: the
/// worktrees whose last operation didn't end cleanly, and the failed ones.
pub(crate) async fn recover(inner: &Arc<Inner>) -> Result<(), StartError> {
    let edit = inner.ws.edit(inner).await.map_err(start_error)?;
    let mut last = std::collections::HashMap::new();
    for op in edit.store().git_ops().await? {
        if op.kind == GitOpKind::PullRequest {
            continue; // It writes nothing in the repository.
        }
        let newest = last.entry(op.worktree_id.clone()).or_insert(op.clone());
        if newest.started_at_ms <= op.started_at_ms {
            *newest = op;
        }
    }
    let trees: Vec<_> = inner.hub().ws.trees.values().cloned().collect();
    for tree in trees {
        let interrupted = last.get(&tree.worktree_id).is_some_and(|op| {
            matches!(
                op.state,
                GitOpState::Finished {
                    outcome: GitOpOutcome::Interrupted { cleaned: false }
                        | GitOpOutcome::Cancelled { cleaned: false }
                        | GitOpOutcome::TimedOut { cleaned: false }
                        | GitOpOutcome::Unknown { .. }
                }
            )
        });
        if interrupted || matches!(tree.state, WorktreeState::Failed { .. }) {
            let root = root_record(edit.store(), &tree.root_id)
                .await
                .map_err(start_error)?;
            let branch = tree.branch.as_deref();
            let checkout = Path::new(&tree.path);
            record(&edit, &root, &tree.worktree_id, checkout, branch)
                .await
                .map_err(start_error)?;
        }
    }
    Ok(())
}
