//! Lock files that an interrupted write left (S13). Atrium never deletes
//! one: it blocks what the lock stops until a refresh finds the file gone.

use super::*;
use atrium_protocol::git::{GitOpKind, GitOpOutcome, GitOpState};

/// The branch that is checked out now. The one in the worktree's summary can
/// be older: the user switches branches without telling Atrium.
fn checked_out(dir: &Path) -> Option<PathBuf> {
    let head = small_file(&dir.join("HEAD")).ok()?;
    let name = head.strip_prefix(b"ref: refs/heads/")?.trim_ascii_end();
    Some(std::ffi::OsStr::from_bytes(name).into())
}

/// The lock files that a write in this checkout can leave. `branches` are
/// those that it named, and `pushed` says that it also set where a remote has
/// them. What is in the common folder stops the whole root. Without a
/// checkout (`dir`) there is no index or HEAD of its own.
fn candidates(
    dir: Option<&Path>,
    common: &Path,
    branches: Vec<String>,
    pushed: bool,
) -> Vec<(PathBuf, bool)> {
    let mut branches: Vec<_> = branches.into_iter().map(PathBuf::from).collect();
    let now = dir.and_then(checked_out);
    branches.extend(now.filter(|now| !branches.contains(now)));
    let mut paths: Vec<_> = dir
        .iter()
        .flat_map(|dir| ["index.lock", "HEAD.lock"].map(|name| (dir.join(name), false)))
        .collect();
    paths.extend(
        ["packed-refs.lock", "config.lock"]
            .iter()
            .map(|name| (common.join(name), true)),
    );
    let mut folders = vec![common.join("refs/heads")];
    if pushed {
        // Every remote: after a crash nothing says which one it was.
        let remotes = std::fs::read_dir(common.join("refs/remotes"));
        folders.extend(remotes.into_iter().flatten().flatten().map(|r| r.path()));
    }
    for folder in folders {
        paths.extend(branches.iter().map(|branch| {
            let mut lock = folder.join(branch).into_os_string();
            lock.push(".lock");
            (lock.into(), true)
        }));
    }
    paths
}

/// The lock files there are, each with whether it concerns the whole root.
/// Looked for before Edit is taken, while the writer's root lock is held or
/// nothing else runs yet. A stop doesn't end it: it belongs to the outcome.
pub(crate) async fn find(
    root: &RootRecord,
    checkout: &Path,
    branches: Vec<String>,
    pushed: bool,
) -> Result<Vec<(String, bool)>, Failure> {
    let (root, checkout) = (root.clone(), checkout.to_owned());
    let until = Instant::now() + COMMAND_DEADLINE;
    disk(&CancelToken::default(), until, move || {
        let dir = git_dir(&root, &checkout).ok();
        Ok(
            candidates(dir.as_deref(), &root.common_dir, branches, pushed)
                .into_iter()
                .filter(|(path, _)| std::fs::symlink_metadata(path).is_ok())
                // A path that can't be shown whole can't be found by the user.
                .filter_map(|(path, whole_root)| Some((path.to_str()?.to_owned(), whole_root)))
                .collect(),
        )
    })
    .await
}

/// Adds a block for each lock file that [`find`] found, and none twice.
pub(crate) async fn record(
    edit: &Edit<'_>,
    root: &RootId,
    worktree: &WorktreeId,
    found: &[(String, bool)],
) -> Result<(), Failure> {
    for (path, whole_root) in found {
        let known = edit
            .inner
            .hub()
            .ws
            .blocks
            .values()
            .any(|b| matches!(&b.kind, BlockKind::LockFile { path: p } if p == path));
        if known {
            continue;
        }
        let block = Block {
            block_id: BlockId(new_id("blk_").map_err(internal)?),
            resource: if *whole_root {
                BlockedResource::Root {
                    root_id: root.clone(),
                }
            } else {
                BlockedResource::Worktree {
                    worktree_id: worktree.clone(),
                }
            },
            kind: BlockKind::LockFile { path: path.clone() },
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
/// other answer about the file keeps the block. The files are looked at
/// under no lock: while a block is there, no writer of ours can put its file
/// back.
pub(super) async fn clear(
    inner: &Arc<Inner>,
    t: &WorktreeRecord,
    until: Instant,
) -> Result<(), Failure> {
    let files: Vec<_> = {
        let hub = inner.hub();
        let blocks = hub.ws.blocks.values().filter(|b| match &b.resource {
            BlockedResource::Worktree { worktree_id } => *worktree_id == t.worktree_id,
            BlockedResource::Root { root_id } => *root_id == t.root_id,
            _ => false,
        });
        blocks
            .filter_map(|b| match &b.kind {
                BlockKind::LockFile { path } => Some((b.block_id.clone(), path.clone())),
                _ => None,
            })
            .collect()
    };
    if files.is_empty() {
        return Ok(());
    }
    let gone = disk(inner.ws.stop_token(), until, move || {
        let gone = files.into_iter().filter(|(_, path)| {
            std::fs::symlink_metadata(path).is_err_and(|e| e.kind() == io::ErrorKind::NotFound)
        });
        Ok(gone.map(|(id, _)| id).collect::<Vec<_>>())
    })
    .await?;
    let edit = inner.ws.edit_until(inner, until).await?;
    available(inner, until)?;
    for block_id in gone {
        // Another refresh may have lifted it.
        if !inner.hub().ws.blocks.contains_key(&block_id) {
            continue;
        }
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
            let pushed = last
                .get(&tree.worktree_id)
                .is_some_and(|op| op.kind == GitOpKind::Push);
            let branches = tree.branch.iter().cloned().collect();
            let found = find(&root, Path::new(&tree.path), branches, pushed)
                .await
                .map_err(start_error)?;
            record(&edit, &tree.root_id, &tree.worktree_id, &found)
                .await
                .map_err(start_error)?;
        }
    }
    Ok(())
}
