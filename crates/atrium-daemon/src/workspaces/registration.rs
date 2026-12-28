use super::*;
use crate::now_ms;
use atrium_protocol::wire::ServerMessage::*;

fn root_path(inner: &Inner, raw: &str) -> Result<PathBuf, Failure> {
    let path = Path::new(raw);
    if !fits(raw, MAX_PATH_BYTES)
        || !path.is_absolute()
        || path.parent().is_none()
        || path == inner.home
        || inner
            .protected_paths
            .iter()
            .chain(&inner.data_paths)
            .any(|p| path.starts_with(p))
    {
        return Err(invalid("Invalid workspace root"));
    }
    Ok(path.into())
}

fn validate_disk_path(slots_root: &Path, path: &Path) -> Result<(), Failure> {
    if path.starts_with(crate::resolved(slots_root)) {
        return Err(invalid("Invalid workspace root"));
    }
    if path
        .canonicalize()
        .map_err(|_| invalid("Root unavailable"))?
        .as_os_str()
        != path.as_os_str()
    {
        return Err(invalid("Root must be canonical"));
    }
    Ok(())
}

fn check_add(edit: &Edit<'_>, id: Option<&WorkspaceId>, paths: &[PathBuf]) -> Result<(), Failure> {
    if let Some(id) = id {
        if edit.summary(id)?.roots.len() >= MAX_ROOTS_PER_WORKSPACE {
            return Err(failure(ErrorCode::LimitReached, "Root limit reached"));
        }
    } else if edit.inner.hub().ws.spaces.len() >= MAX_WORKSPACES {
        return Err(failure(ErrorCode::LimitReached, "Workspace limit reached"));
    }
    for path in paths {
        blocks::check(edit.inner, Action::Probe(path))?;
        let hub = edit.inner.hub();
        if hub
            .ws
            .spaces
            .values()
            .flat_map(|ws| &ws.roots)
            .any(|r| Path::new(&r.path) == path)
            || hub.ws.trees.values().any(|t| Path::new(&t.path) == path)
        {
            return Err(failure(ErrorCode::Precondition, "Already registered"));
        }
    }
    Ok(())
}

pub(super) async fn add(
    inner: &Arc<Inner>,
    id: Option<WorkspaceId>,
    name: Option<String>,
    roots: Vec<String>,
    until: Instant,
) -> Result<Value, Failure> {
    if roots.is_empty() || roots.len() > MAX_ROOTS_PER_WORKSPACE {
        return Err(invalid("Invalid number of roots"));
    }
    let mut paths = Vec::new();
    for raw in &roots {
        let path = root_path(inner, raw)?;
        if paths.contains(&path) {
            return Err(invalid("Duplicate root"));
        }
        paths.push(path);
    }
    let name = name.unwrap_or_else(|| {
        paths[0]
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned()
    });
    if id.is_none() {
        validate_name(&name)?;
    }
    let stop = inner.ws.stop_token();
    let slots = inner.ws.slots_root.clone();
    let first = paths[0].clone();
    let paths = disk_at(&first, stop, until, move || {
        for path in &paths {
            validate_disk_path(&slots, path)?;
        }
        Ok(paths)
    })
    .await?;
    // Serialize unregistered probes only. In particular two probes of
    // one path cannot straddle a registration and leave a late Path block.
    let _registration = before(stop, until, async {
        Ok(inner.ws.registration.lock().await)
    })
    .await?;
    {
        let edit = inner.ws.edit_until(inner, until).await?;
        check_add(&edit, id.as_ref(), &paths)?;
    }
    let mut scans = Vec::new();
    for path in &paths {
        scans.push(discovery::scan(inner, path.clone(), None, until).await?);
    }
    let slots = inner.ws.slots_root.clone();
    let (scans, workspace_id) = disk_at(&first, stop, until, move || {
        for s in &scans {
            validate_disk_path(&slots, &s.root.path)?;
            s.checkout.verify()?;
        }
        Ok((scans, WorkspaceId(new_id("ws_").map_err(internal)?)))
    })
    .await?;
    let (edit, mut known, existing) = before(stop, until, async {
        let edit = inner.ws.edit_until(inner, until).await?;
        check_add(&edit, id.as_ref(), &paths)?;
        let known = edit.store().worktrees().await.map_err(store_failure)?;
        let existing = edit.store().workspaces().await.map_err(store_failure)?;
        Ok((edit, known, existing))
    })
    .await?;
    let mut used: std::collections::HashSet<_> = existing
        .iter()
        .flat_map(|w| w.roots.iter().map(|r| &r.common_dir))
        .collect();
    for s in &scans {
        if !used.insert(&s.root.common_dir) {
            return Err(failure(
                ErrorCode::Precondition,
                "Repository already registered",
            ));
        }
    }
    available(inner, until)?;
    let (ws, mut summary) = if let Some(id) = id {
        let current = existing
            .iter()
            .find(|w| w.workspace_id == id)
            .ok_or_else(unknown)?;
        let mut root = scans[0].root.clone();
        root.position = current
            .roots
            .iter()
            .map(|r| r.position)
            .max()
            .map_or(Some(0), |v| v.checked_add(1))
            .ok_or_else(|| invalid("Root position overflow"))?;
        let ws = edit
            .store()
            .add_root(&id, root)
            .await
            .map_err(store_failure)?;
        let mut summary = edit.summary(&id)?;
        summary.updated_at_ms = ws.updated_ms;
        (ws, summary)
    } else {
        let now = now_ms();
        let ws = WorkspaceRecord {
            workspace_id,
            name,
            settings: Default::default(),
            roots: scans
                .iter()
                .enumerate()
                .map(|(i, s)| RootRecord {
                    position: i as u32,
                    ..s.root.clone()
                })
                .collect(),
            created_ms: now,
            updated_ms: now,
        };
        edit.store()
            .create_workspace(ws.clone())
            .await
            .map_err(store_failure)?;
        let mut summary = discovery::workspace(&ws);
        summary.roots.clear();
        (ws, summary)
    };
    let mut updates = Vec::new();
    let mut failed = false;
    for scan in scans {
        // §3.6 exposes registration and discovery as distinct transactions.
        // Once registered never report a failed Add. If a projection fails,
        // stop before admitting more work and rebuild from disk on restart.
        let mut root = scan.summary();
        if !failed
            && let Err(e) = discovery::reconcile(
                edit.store(),
                &ws.workspace_id,
                scan,
                &mut known,
                &mut root,
                &mut updates,
            )
            .await
        {
            eprintln!("atriumd: discovery failed after registration: {e}");
            failed = true;
        }
        summary.roots.push(root);
    }
    {
        let mut hub = inner.hub();
        hub.ws.post(WorkspaceUpdated {
            workspace: summary.clone(),
        });
        for worktree in updates {
            hub.ws.post(WorktreeUpdated { worktree });
        }
    }
    if failed {
        inner.request_stop(true);
    } else {
        crate::checks::settings_changed(inner, &ws);
    }
    Ok(json!(summary))
}

pub(super) async fn remove(
    edit: &Edit<'_>,
    id: WorkspaceId,
    only: Option<RootId>,
    until: Instant,
) -> Result<Value, Failure> {
    let inner = edit.inner;
    let mut ws = edit.summary(&id)?;
    if let Some(r) = &only {
        validate_id(&r.0, "rt_")?;
        if !ws.roots.iter().any(|root| root.root_id == *r) {
            return Err(unknown());
        }
    }
    let roots: Vec<_> = ws
        .roots
        .iter()
        .filter(|r| only.as_ref().is_none_or(|wanted| wanted == &r.root_id))
        .map(|r| r.root_id.clone())
        .collect();
    let busy = || failure(ErrorCode::Busy, "Workspace is in use");
    let _locks = roots
        .iter()
        .map(|r| inner.ws.root_lock(r).try_lock_owned().map_err(|_| busy()))
        .collect::<Result<Vec<_>, _>>()?;
    let (trees, threads) = {
        let hub = inner.hub();
        let trees: Vec<_> = hub
            .ws
            .trees
            .values()
            .filter(|t| roots.contains(&t.root_id))
            .map(|t| t.worktree_id.clone())
            .collect();
        let threads = trees
            .iter()
            .flat_map(|t| hub.members(t))
            .collect::<Vec<_>>();
        (trees, threads)
    };
    blocks::check_removal(inner, &ws, &roots, &trees)?;
    let live_session = inner.sessions().values().any(|live| {
        live.worktree
            .as_ref()
            .is_some_and(|tree| trees.contains(tree))
    });
    if live_session
        || edit
            .store()
            .worktrees()
            .await
            .map_err(store_failure)?
            .iter()
            .any(|t| {
                roots.contains(&t.root_id)
                    && (t.op.is_some()
                        || matches!(t.state, WorktreeState::Creating | WorktreeState::Removing))
            })
    {
        return Err(busy());
    }
    available(inner, until)?;
    // SQLite rechecks runs, ops, sessions, terminals, processes and blocks
    // in the deletion transaction. Never unlink before that succeeds.
    let dirs = match &only {
        Some(r) => edit.store().remove_root(&id, r).await,
        None => edit.store().remove_workspace(&id).await,
    }
    .map_err(store_failure)?;
    let change = if let Some(r) = only {
        ws.roots.retain(|root| root.root_id != r);
        if let Ok(record) = edit.workspace(&id).await {
            ws.updated_at_ms = record.updated_ms;
        }
        WorkspaceUpdated { workspace: ws }
    } else {
        WorkspaceRemoved { workspace_id: id }
    };
    {
        let mut hub = inner.hub();
        for worktree_id in trees {
            hub.ws.post(WorktreeRemoved { worktree_id });
        }
        for t in &threads {
            hub.thread_removed(t);
        }
        hub.ws.post(change);
    }
    crate::checks::unlink_logs(inner, dirs);
    Ok(Value::Null)
}
