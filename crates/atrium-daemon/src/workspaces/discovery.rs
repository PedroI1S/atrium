//! Automatic paths use only discover and worktrees. In particular, never
//! refresh status, run a filter or probe an untrusted linked checkout.
use super::*;
use crate::now_ms;
use crate::worktrees::in_main;
use atrium_core::{StoreError, StoreResult, WorktreeRecord};
use atrium_git::{Git, GitCtx, GitError, RepoInfo, WorktreeEntry};
use atrium_host::supervise::ProcessOwner;
use atrium_protocol::terminal::TerminalSummary;
use atrium_protocol::wire::ServerMessage::*;

pub(super) struct Scan {
    pub checkout: config::Checkout,
    pub root: RootRecord,
    pub config: ConfigState,
    entries: Vec<WorktreeEntry>,
    ids: Vec<WorktreeId>,
}

impl Scan {
    // Count an entry until its projection is durable. On a partial
    // failure the caller can still publish the committed prefix.
    pub(super) fn summary(&self) -> RootSummary {
        RootSummary {
            root_id: self.root.root_id.clone(),
            path: self.root.path.display().to_string(),
            config: self.config.clone(),
            omitted_worktrees: self.entries.len() as u32,
        }
    }
}

pub(super) fn git_error(inner: &Inner, error: GitError) -> Failure {
    match error {
        GitError::Deadline | GitError::Timeout { .. } => deadline(),
        GitError::Cancelled { .. } => blocks::stopping(),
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
        // Before the blocks, as the recorder looks at them.
        GitError::Record(_) if inner.phase() != Phase::Running => blocks::stopping(),
        GitError::Record(_) if blocks::can_spawn(inner).is_err() => blocks::blocked(),
        GitError::Record(_) => failure(ErrorCode::Internal, error.to_string()),
        _ => failure(ErrorCode::GitFailed, error.to_string()),
    }
}

/// For a folder that isn't registered.
fn unregistered(inner: &Inner, path: &Path, deadline: Instant) -> GitCtx {
    GitCtx {
        owner: ProcessOwner::Git {
            op: None,
            root: None,
            worktree: None,
            path: path.into(),
        },
        deadline,
        cancel: inner.ws.stop.clone(),
    }
}

/// Both git methods resolve paths between their processes, so they are polled
/// on a thread that isn't the runtime's. `until` and a stop end the wait,
/// but not before the process that is running then, which the same two end,
/// is accounted for. What is left behind after that only looks at the disk:
/// `atrium-git` asks both again before it starts another one.
async fn probe<T, F>(
    inner: &Arc<Inner>,
    until: Instant,
    work: impl FnOnce(Git) -> F + Send + 'static,
) -> Result<T, Failure>
where
    T: Send + 'static,
    F: Future<Output = Result<T, GitError>>,
{
    probe_with(inner, Recorder::new(inner, None), until, work).await
}

pub(super) async fn probe_with<T, F>(
    inner: &Arc<Inner>,
    recorder: Arc<Recorder>,
    until: Instant,
    work: impl FnOnce(Git) -> F + Send + 'static,
) -> Result<T, Failure>
where
    T: Send + 'static,
    F: Future<Output = Result<T, GitError>>,
{
    let git = git(inner, recorder.clone());
    let runtime = tokio::runtime::Handle::current();
    let (done, mut found) = tokio::sync::oneshot::channel();
    std::thread::Builder::new()
        .name("probe".into())
        .spawn(move || {
            let _ = done.send(runtime.block_on(work(git)));
        })
        .map_err(internal)?;
    let stop = inner.ws.stop_token();
    let found = match before(stop, until, async { Ok((&mut found).await) }).await {
        Ok(found) => found,
        Err(late) => tokio::select! {
            biased;
            found = &mut found => found,
            () = recorder.idle() => return Err(late),
        },
    };
    let found = found.map_err(internal)?;
    found.map_err(|e| git_error(inner, e))
}

async fn discover(inner: &Arc<Inner>, ctx: &GitCtx, path: &Path) -> Result<RepoInfo, Failure> {
    let (probed, target) = (ctx.clone(), path.to_owned());
    let info = probe(inner, ctx.deadline, async move |git: Git| {
        git.discover(&probed, &target).await
    })
    .await?;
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
    let ctx = in_main(inner, root, until);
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
    let stop = inner.ws.stop_token();
    let target = path.clone();
    let checkout = disk(stop, until, move || config::Checkout::open(&target)).await?;
    let ctx = match known {
        Some(root) => in_main(inner, root, until),
        None => unregistered(inner, &path, until),
    };
    let info = discover(inner, &ctx, &path).await?;
    let root = if let Some(root) = known {
        if info.repo.common_dir != root.common_dir {
            return Err(failure(ErrorCode::Precondition, "Repository changed"));
        }
        root.clone()
    } else {
        RootRecord {
            root_id: disk(stop, until, || new_id("rt_").map(RootId).map_err(internal)).await?,
            position: 0,
            path,
            common_dir: info.repo.common_dir.clone(),
            trusted_sha256: None,
        }
    };
    let entries = probe(inner, until, async move |git: Git| {
        git.worktrees(&ctx, &info.repo).await
    })
    .await?;
    if entries
        .first()
        .is_none_or(|e| e.bare || e.path != root.path)
    {
        return Err(invalid("Main checkout changed"));
    }
    disk(stop, until, move || {
        let config = config::load(&checkout, &root);
        // IDs read /dev/urandom. Reserve at most one per possible insert
        // before taking Edit, even if other roots claim capacity later.
        let ids = (0..entries.len().min(MAX_WORKTREES_TOTAL))
            .map(|_| new_id("wt_").map(WorktreeId))
            .collect::<io::Result<_>>()
            .map_err(internal)?;
        checkout.verify()?;
        Ok(Scan {
            checkout,
            root,
            config,
            entries,
            ids,
        })
    })
    .await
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
    output: &mut RootSummary,
    trees: &mut Vec<WorktreeSummary>,
) -> StoreResult<()> {
    let root = scan.root;
    let mut ids = scan.ids.into_iter();
    let mut seen = std::collections::HashSet::new();
    let base = scan.entries.first().and_then(|main| {
        let name = main.branch.as_ref()?;
        if !fits(name, MAX_REF_BYTES) {
            return None;
        }
        Some(BaseRef {
            name: name.clone(),
            commit: main.head.clone()?,
        })
    });
    let mut entries = scan.entries;
    entries.retain(|e| {
        !e.bare
            && e.path.is_absolute()
            && e.path.to_str().is_some_and(|p| fits(p, MAX_PATH_BYTES))
            && e.branch.as_ref().is_none_or(|b| fits(b, MAX_REF_BYTES))
            && seen.insert(e.path.clone())
    });
    // What is stored already is shown, even if its update isn't stored.
    output.omitted_worktrees -= known
        .iter()
        .filter(|t| t.root_id == root.root_id && seen.contains(&t.path))
        .count() as u32;
    for e in entries {
        let prior = known.iter().find(|t| t.path == e.path);
        let state = if e.prunable {
            WorktreeState::Missing
        } else {
            WorktreeState::Ready
        };
        let mut t = if let Some(old) = prior {
            if old.root_id != root.root_id {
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
                continue;
            }
            let main = e.path == root.path;
            WorktreeRecord {
                worktree_id: ids.next().expect("one id per possible insert"),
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
            output.omitted_worktrees -= 1;
            known.push(t);
        }
    }
    for old in known.iter_mut().filter(|t| {
        t.root_id == root.root_id
            && !seen.contains(&t.path)
            && t.state == WorktreeState::Ready
            && t.op.is_none()
    }) {
        mark_missing(store, old).await?;
        trees.push(summary(ws, old, None));
    }
    Ok(())
}

async fn mark_missing(store: &dyn WorkspaceStore, old: &mut WorktreeRecord) -> StoreResult<()> {
    let mut next = old.clone();
    next.state = WorktreeState::Missing;
    next.updated_ms = now_ms();
    store.put_worktree(&next).await?;
    *old = next;
    Ok(())
}

fn recovery_write(result: StoreResult<()>) -> StoreResult<bool> {
    match result {
        Err(StoreError::ReadOnly { .. }) => {
            eprintln!("atriumd: discovery write skipped while storage is full");
            Ok(false)
        }
        other => other.map(|()| true),
    }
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
                            if !recovery_write(mark_missing(store.as_ref(), t).await)? {
                                break;
                            }
                            inner.hub().ws.post(WorktreeUpdated {
                                worktree: self::summary(&ws.workspace_id, t, None),
                            });
                        }
                    }
                    continue;
                }
            };
            let mut trees = Vec::new();
            *output = scan.summary();
            recovery_write(
                reconcile(
                    store.as_ref(),
                    &ws.workspace_id,
                    scan,
                    &mut known,
                    output,
                    &mut trees,
                )
                .await,
            )?;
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
