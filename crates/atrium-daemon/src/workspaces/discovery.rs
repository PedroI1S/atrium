//! Automatic paths use only discover and worktrees. In particular, never
//! refresh status, run a filter or probe an untrusted linked checkout.
use super::*;
use crate::now_ms;
use atrium_core::{StoreResult, WorktreeRecord};
use atrium_git::{GitCtx, GitError, RepoInfo, WorktreeEntry};
use atrium_host::supervise::ProcessOwner;
use atrium_protocol::terminal::TerminalSummary;
use atrium_protocol::wire::ServerMessage::*;

pub(super) struct Scan {
    pub checkout: config::Checkout,
    pub root: RootRecord,
    pub config: ConfigState,
    entries: Vec<WorktreeEntry>,
}

fn git_error(inner: &Inner, error: GitError) -> Failure {
    match error {
        GitError::Deadline | GitError::Timeout { .. } => deadline(),
        GitError::NotARepository | GitError::NotMainWorktree | GitError::Invalid(_) => {
            invalid("Expected the main checkout of a git repository")
        }
        GitError::VersionTooOld(_) | GitError::Precondition(_) => {
            failure(ErrorCode::Precondition, error.to_string())
        }
        GitError::Record(_)
            if matches!(
                inner.store.storage_status(),
                atrium_core::StorageStatus::ReadOnly { .. }
            ) =>
        {
            failure(ErrorCode::StorageReadOnly, "Storage is full")
        }
        GitError::Record(_) if blocks::can_spawn(inner).is_err() => blocks::blocked(),
        GitError::Record(_) => failure(ErrorCode::Internal, error.to_string()),
        _ => failure(ErrorCode::GitFailed, error.to_string()),
    }
}

fn context(inner: &Inner, path: &Path, id: Option<RootId>, deadline: Instant) -> GitCtx {
    GitCtx {
        owner: ProcessOwner::Git {
            op: None,
            root: id,
            worktree: None,
            path: path.into(),
        },
        deadline,
        cancel: inner.ws.stop.clone(),
    }
}

async fn discover(inner: &Arc<Inner>, ctx: &GitCtx, path: &Path) -> Result<RepoInfo, Failure> {
    let info = git_read(inner)
        .discover(ctx, path)
        .await
        .map_err(|e| git_error(inner, e))?;
    if !info.is_main || info.repo.main != path {
        return Err(invalid("Expected the main checkout"));
    }
    Ok(info)
}

pub(super) async fn verify(
    inner: &Arc<Inner>,
    root: &RootRecord,
    until: Instant,
) -> Result<(), Failure> {
    blocks::can_spawn(inner)?;
    let ctx = context(inner, &root.path, Some(root.root_id.clone()), until);
    let info = discover(inner, &ctx, &root.path).await?;
    if info.repo.common_dir != root.common_dir {
        return Err(failure(ErrorCode::Precondition, "Repository changed"));
    }
    Ok(())
}

pub(super) async fn scan(
    inner: &Arc<Inner>,
    path: PathBuf,
    known: Option<&RootRecord>,
    until: Instant,
) -> Result<Scan, Failure> {
    blocks::can_spawn(inner)?;
    let checkout = config::Checkout::open(&path)?;
    let ctx = context(inner, &path, known.map(|r| r.root_id.clone()), until);
    let info = discover(inner, &ctx, &path).await?;
    let root = if let Some(root) = known {
        if info.repo.common_dir != root.common_dir {
            return Err(failure(ErrorCode::Precondition, "Repository changed"));
        }
        root.clone()
    } else {
        RootRecord {
            root_id: RootId(new_id("rt_").map_err(internal)?),
            position: 0,
            path,
            common_dir: info.repo.common_dir.clone(),
            trusted_sha256: None,
        }
    };
    let entries = git_read(inner)
        .worktrees(&ctx, &info.repo)
        .await
        .map_err(|e| git_error(inner, e))?;
    if entries
        .first()
        .is_none_or(|e| e.bare || e.path != root.path)
    {
        return Err(invalid("Main checkout changed"));
    }
    let config = config::load(&root, &checkout)
        .await
        .map_or(ConfigState::Missing, |c| c.file.state);
    checkout.verify()?;
    Ok(Scan {
        checkout,
        root,
        config,
        entries,
    })
}

fn summary(ws: &WorkspaceId, t: &WorktreeRecord, head: Option<String>) -> WorktreeSummary {
    WorktreeSummary {
        worktree_id: t.worktree_id.clone(),
        workspace_id: ws.clone(),
        root_id: t.root_id.clone(),
        path: t.path.display().to_string(),
        kind: t.kind,
        branch: t.branch.clone(),
        head,
        base: t.base.clone(),
        state: t.state.clone(),
        git: None,
        checks: None,
        threads: Vec::new(),
        updated_at_ms: t.updated_ms,
    }
}

pub(super) fn workspace(ws: &WorkspaceRecord) -> WorkspaceSummary {
    WorkspaceSummary {
        workspace_id: ws.workspace_id.clone(),
        name: ws.name.clone(),
        settings: ws.settings.clone(),
        roots: ws
            .roots
            .iter()
            .map(|r| RootSummary {
                root_id: r.root_id.clone(),
                path: r.path.display().to_string(),
                config: ConfigState::Missing,
                omitted_worktrees: 0,
            })
            .collect(),
        created_at_ms: ws.created_ms,
        updated_at_ms: ws.updated_ms,
    }
}

/// Reconcile independently durable discovery rows after registration.
/// Never infer ownership, adopt a replacement, or re-resolve an existing base.
pub(super) async fn reconcile(
    store: &dyn WorkspaceStore,
    ws: &WorkspaceId,
    scan: Scan,
    known: &mut Vec<WorktreeRecord>,
) -> StoreResult<(RootSummary, Vec<WorktreeSummary>)> {
    let root = scan.root;
    let mut omitted = 0;
    let mut trees = Vec::new();
    let mut seen = std::collections::HashSet::new();
    let base = scan.entries.first().and_then(|main| {
        let name = main.branch.as_ref()?;
        if name.len() > MAX_REF_BYTES {
            return None;
        }
        Some(BaseRef {
            name: name.clone(),
            commit: main.head.clone()?,
        })
    });
    for e in scan.entries {
        if e.bare
            || !e.path.is_absolute()
            || e.path.to_str().is_none_or(|p| p.len() > MAX_PATH_BYTES)
            || e.branch.as_ref().is_some_and(|b| b.len() > MAX_REF_BYTES)
            || !seen.insert(e.path.clone())
        {
            omitted += 1;
            continue;
        }
        let prior = known.iter().find(|t| t.path == e.path);
        let state = if e.prunable {
            WorktreeState::Missing
        } else {
            WorktreeState::Ready
        };
        let mut t = if let Some(old) = prior {
            if old.root_id != root.root_id {
                omitted += 1;
                continue;
            }
            if old.op.is_some() || matches!(old.state, WorktreeState::Failed { .. }) {
                continue;
            }
            let mut t = old.clone();
            if t.kind != WorktreeKind::Owned {
                t.branch = e.branch;
            }
            t.state = state;
            t
        } else {
            if known.len() >= MAX_WORKTREES_TOTAL {
                omitted += 1;
                continue;
            }
            let main = e.path == root.path;
            WorktreeRecord {
                worktree_id: WorktreeId(new_id("wt_")?),
                root_id: root.root_id.clone(),
                path: e.path,
                kind: if main {
                    WorktreeKind::Main
                } else {
                    WorktreeKind::Discovered
                },
                branch: e.branch,
                base: if main { None } else { base.clone() },
                leaf: None,
                state,
                op: None,
                verdict_seq: 0,
                created_ms: now_ms(),
                updated_ms: now_ms(),
            }
        };
        if prior != Some(&t) {
            t.updated_ms = now_ms();
            store.put_worktree(&t).await?;
        }
        trees.push(summary(ws, &t, e.head));
        if prior.is_none() {
            known.push(t);
        }
    }
    for old in known.iter_mut().filter(|t| {
        t.root_id == root.root_id
            && !seen.contains(&t.path)
            && t.state == WorktreeState::Ready
            && t.op.is_none()
    }) {
        old.state = WorktreeState::Missing;
        old.updated_ms = now_ms();
        store.put_worktree(old).await?;
        trees.push(summary(ws, old, None));
    }
    Ok((
        RootSummary {
            root_id: root.root_id,
            path: root.path.display().to_string(),
            config: scan.config,
            omitted_worktrees: omitted,
        },
        trees,
    ))
}

pub(super) async fn seed(inner: &Inner) -> Result<(), StartError> {
    let store = &inner.ws.store;
    let workspaces = store.workspaces().await?;
    let trees = store.worktrees().await?;
    let blocks = store.blocks().await?;
    let mut hub = inner.hub();
    for ws in &workspaces {
        hub.ws.post(WorkspaceUpdated {
            workspace: workspace(ws),
        });
        for t in trees
            .iter()
            .filter(|t| ws.roots.iter().any(|r| r.root_id == t.root_id))
        {
            hub.ws.post(WorktreeUpdated {
                worktree: summary(&ws.workspace_id, t, None),
            });
        }
    }
    for block in blocks {
        hub.ws.post(BlockUpdated { block });
    }
    Ok(())
}

pub(super) async fn recover(inner: &Arc<Inner>) -> Result<(), StartError> {
    let store = &inner.ws.store;
    let mut known = store.worktrees().await?;
    for ws in store.workspaces().await? {
        let mut summary = workspace(&ws);
        for (r, output) in ws.roots.iter().zip(&mut summary.roots) {
            let scan = match scan(
                inner,
                r.path.clone(),
                Some(r),
                Instant::now() + COMMAND_DEADLINE,
            )
            .await
            {
                Ok(s) => s,
                Err((code, msg)) => {
                    // An unavailable checkout must not prevent access to
                    // the other roots or to the blocks stopping discovery.
                    eprintln!("atriumd: discovery skipped: {msg}");
                    if code == ErrorCode::Invalid || code == ErrorCode::Precondition {
                        for t in known.iter_mut().filter(|t| {
                            t.root_id == r.root_id
                                && t.state == WorktreeState::Ready
                                && t.op.is_none()
                        }) {
                            t.state = WorktreeState::Missing;
                            t.updated_ms = now_ms();
                            store.put_worktree(t).await?;
                            inner.hub().ws.post(WorktreeUpdated {
                                worktree: self::summary(&ws.workspace_id, t, None),
                            });
                        }
                    }
                    continue;
                }
            };
            let (root, trees) =
                reconcile(store.as_ref(), &ws.workspace_id, scan, &mut known).await?;
            *output = root;
            let mut hub = inner.hub();
            for worktree in trees {
                hub.ws.post(WorktreeUpdated { worktree });
            }
        }
        inner.hub().ws.post(WorkspaceUpdated { workspace: summary });
        crate::checks::settings_changed(inner, &ws);
    }
    for op in store.git_ops().await? {
        inner.hub().ws.post(GitOpUpdated { op });
    }
    for t in store.terminals().await? {
        inner.hub().ws.post(TerminalUpdated {
            terminal: TerminalSummary {
                terminal_id: t.terminal_id,
                worktree_id: t.worktree_id,
                thread_id: t.thread_id,
                state: t.state,
                created_at_ms: t.created_ms,
            },
        });
    }
    Ok(())
}
