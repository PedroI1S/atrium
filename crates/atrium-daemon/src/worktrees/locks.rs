//! Lock files that an interrupted write left (S13). Atrium never deletes
//! one: it blocks what the lock stops until a refresh finds the file gone.
//!
//! What says that a write was interrupted stays stored until the blocks are:
//! an operation is `Running`, and a creation or a removal has its intent. And
//! only an absence that was seen is one. Where Atrium can't look, that is
//! blocked too, until the user says that it is fine.

use super::*;

use atrium_protocol::git::{GitOpKind, GitOpSummary};

/// A block for what a write left, and whether it concerns the whole root.
pub(crate) type Left = (BlockKind, bool);

/// The branch that HEAD names. Git itself lists the one behind an alias.
pub(super) fn checked_out(dir: &Path) -> Option<PathBuf> {
    let head = small_file(&dir.join("HEAD")).ok()?;
    let name = head.strip_prefix(b"ref: refs/heads/")?.trim_ascii_end();
    Some(std::ffi::OsStr::from_bytes(name).into())
}

/// The files in a folder of git's. None if there is no such folder.
fn files(dir: &Path) -> io::Result<Vec<std::fs::DirEntry>> {
    match std::fs::read_dir(dir) {
        Ok(files) => files.collect(),
        Err(error) if absent(&error) => Ok(Vec::new()),
        Err(error) => Err(error),
    }
}

/// Git's own folder for a checkout, as git has noted it: the checkout may be
/// gone, or something else may be in its place. `None` if git has none.
fn own_dir(root: &RootRecord, checkout: &Path) -> io::Result<Option<PathBuf>> {
    if checkout == root.path {
        return Ok(Some(root.common_dir.clone()));
    }
    for entry in files(&root.common_dir.join("worktrees"))? {
        let dir = entry.path();
        let noted = match small_file(&dir.join("gitdir")) {
            // It can be relative.
            Ok(text) => dir.join(std::ffi::OsStr::from_bytes(text.trim_ascii_end())),
            Err(error) if absent(&error) => continue,
            Err(error) => return Err(error),
        };
        // Ends in `.git`.
        let Some(noted) = noted.parent() else {
            continue;
        };
        let real = match std::fs::canonicalize(noted) {
            Ok(real) => real,
            Err(error) if absent(&error) => noted.to_owned(),
            Err(error) => return Err(error),
        };
        if real == checkout {
            return Ok(Some(dir));
        }
    }
    Ok(None)
}

/// The lock files there are now that a write in this checkout can have left,
/// each with whether it stops the whole root. Every ref counts: after a crash
/// nothing says which ones it was about, and hooks write others.
fn lock_files(root: &RootRecord, checkout: &Path) -> io::Result<Vec<(PathBuf, bool)>> {
    let common = &root.common_dir;
    // Of a repository that isn't there, nothing can be told.
    std::fs::metadata(common)?;
    let mut found = Vec::new();
    let own = own_dir(root, checkout)?;
    let own = own.iter().flat_map(|dir| {
        ["index.lock", "HEAD.lock", "ORIG_HEAD.lock"].map(|name| (dir.join(name), false))
    });
    let shared = [
        "packed-refs.lock",
        "config.lock",
        "reftable/tables.list.lock",
    ];
    let shared = shared.map(|name| (common.join(name), true));
    for (path, whole_root) in own.chain(shared) {
        match std::fs::symlink_metadata(&path) {
            Ok(_) => found.push((path, whole_root)),
            Err(error) if absent(&error) => {}
            Err(error) => return Err(error),
        }
    }
    let mut folders = vec![common.join("refs")];
    while let Some(folder) = folders.pop() {
        for entry in files(&folder)? {
            let path = entry.path();
            if entry.file_type()?.is_dir() {
                folders.push(path);
            } else if path.extension().is_some_and(|ending| ending == "lock") {
                // No ref can have such a name.
                found.push((path, true));
            }
        }
    }
    Ok(found)
}

/// Looked for before Edit is taken, while the writer's root lock is held or
/// nothing else runs yet: what another writer of ours has locked isn't left.
/// A stop doesn't end it, because it belongs to the outcome.
pub(crate) async fn find(root: &RootRecord, checkout: &Path) -> Vec<Left> {
    let unsure = |what: String| BlockKind::CleanupUnverified {
        message: cut(&what, MAX_TEXT_BYTES),
    };
    let until = Instant::now() + COMMAND_DEADLINE;
    let (record, checkout) = (root.clone(), checkout.to_owned());
    let never = CancelToken::default();
    let found = disk_at(&root.path, &never, until, move || {
        lock_files(&record, &checkout).map_err(internal)
    });
    match found.await {
        Ok(found) => found
            .into_iter()
            .map(|(path, whole_root)| {
                let kind = match path.into_os_string().into_string() {
                    Ok(path) if fits(&path, MAX_PATH_BYTES) => BlockKind::LockFile { path },
                    Ok(path) => unsure(format!(
                        "An interrupted git command left a lock file whose path is too long: {path}"
                    )),
                    // It can't be shown whole, nor looked for again.
                    Err(path) => unsure(format!(
                        "An interrupted git command left a lock file with an unreadable name: {}",
                        path.display()
                    )),
                };
                (kind, whole_root)
            })
            .collect(),
        Err((_, error)) => vec![(
            unsure(format!(
                "Atrium couldn't look for the lock files of an interrupted git command: {error}"
            )),
            true,
        )],
    }
}

/// Adds a block for each thing that [`find`] found, and none twice.
pub(crate) async fn record(
    edit: &Edit<'_>,
    root: &RootId,
    worktree: &WorktreeId,
    found: &[Left],
) -> Result<(), Failure> {
    for (kind, whole_root) in found {
        let resource = if *whole_root {
            BlockedResource::Root {
                root_id: root.clone(),
            }
        } else {
            BlockedResource::Worktree {
                worktree_id: worktree.clone(),
            }
        };
        let is_known = |b: &Block| b.kind == *kind && b.resource == resource;
        if edit.inner.hub().ws.blocks.values().any(is_known) {
            continue;
        }
        let block = Block {
            block_id: BlockId(new_id("blk_").map_err(internal)?),
            resource,
            kind: kind.clone(),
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
    id: &WorktreeId,
    until: Instant,
) -> Result<(), Failure> {
    let (folder, files) = {
        let hub = inner.hub();
        let t = hub.ws.trees.get(id).ok_or_else(unknown)?;
        let blocks = hub.ws.blocks.values().filter(|b| match &b.resource {
            BlockedResource::Worktree { worktree_id } => *worktree_id == t.worktree_id,
            BlockedResource::Root { root_id } => *root_id == t.root_id,
            _ => false,
        });
        let files: Vec<_> = blocks
            .filter_map(|b| match &b.kind {
                BlockKind::LockFile { path } => Some((b.block_id.clone(), path.clone())),
                _ => None,
            })
            .collect();
        (t.path.clone(), files)
    };
    if files.is_empty() {
        return Ok(());
    }
    let gone = disk_at(
        Path::new(&folder),
        inner.ws.stop_token(),
        until,
        move || {
            let gone = files.into_iter().filter(|(_, path)| {
                std::fs::symlink_metadata(path).is_err_and(|e| e.kind() == io::ErrorKind::NotFound)
            });
            Ok(gone.map(|(id, _)| id).collect::<Vec<_>>())
        },
    )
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

/// Requirement 6, after the worktree intents, which a block of these would
/// keep from being ended. `interrupted` are the operations that a crash
/// ended, each as it is to be stored once what it left is blocked.
pub(crate) async fn recover(
    inner: &Arc<Inner>,
    interrupted: Vec<GitOpSummary>,
) -> Result<(), StartError> {
    let store = &*inner.ws.store;
    let trees = store.worktrees().await?;
    for op in interrupted {
        // Its history goes with a worktree.
        let Some(t) = trees.iter().find(|t| t.worktree_id == op.worktree_id) else {
            continue;
        };
        let root = root_record(store, &t.root_id).await.map_err(start_error)?;
        let found = match op.kind {
            // It writes nothing in the repository.
            GitOpKind::PullRequest => Vec::new(),
            _ => find(&root, &t.path).await,
        };
        let edit = inner.ws.edit(inner).await.map_err(start_error)?;
        record(&edit, &t.root_id, &t.worktree_id, &found)
            .await
            .map_err(start_error)?;
        // Discovery posts every operation once it has read them all.
        edit.store().put_git_op(&op).await?;
    }
    Ok(())
}
