//! These boundaries are below the socket. Exercise them with the real
//! daemon, store and recorder even before B has a command that writes git.
use super::*;
use crate::Daemon;
use atrium_host::lifecycle::Paths;
use atrium_host::supervise::{ProcessOwner, ProcessRecorder};

pub(super) async fn start(dir: &Path) -> Daemon {
    Daemon::start(options(dir)).await.unwrap()
}

fn options(dir: &Path) -> Options {
    let paths = Paths {
        runtime_dir: dir.join("run"),
        data_dir: dir.join("data"),
        socket: dir.join("run/d.sock"),
        lock: dir.join("run/lock"),
        store: dir.join("data/db"),
        snapshots_dir: dir.join("data/snapshots"),
        logs_dir: dir.join("data/logs"),
        app_identity: dir.join("data/app"),
    };
    let mut options = Options::new(paths, dir.into());
    options.unit_paths_runner = None;
    options
}

#[test]
fn cut_budgets_json_quotes_escapes_and_the_ellipsis() {
    for ch in ['a', '界', '🦀', '\n', '"', '\\', '\x01', '\x08', '\x0c'] {
        let exact = ch.to_string().repeat(12);
        let size = serde_json::to_vec(&exact).unwrap().len();
        assert_eq!(cut(&exact, size), exact);
        let shortened = cut(&exact, size - 1);
        assert!(serde_json::to_vec(&shortened).unwrap().len() < size);
        assert!(exact.starts_with(shortened.strip_suffix('…').unwrap()));
        let message = cut(&ch.to_string().repeat(MAX_TEXT_BYTES), MAX_TEXT_BYTES);
        assert!(serde_json::to_vec(&message).unwrap().len() <= MAX_TEXT_BYTES);
    }
}

#[tokio::test]
async fn workspace_rule_uses_the_real_workspace_store_and_holds_edit_through_write() {
    use atrium_core::store::{SqliteStore, StoreOptions};
    use atrium_protocol::{agent::ToolKind, policy::*, wire::ClientRole};
    use std::sync::{Mutex as SyncMutex, OnceLock};
    let temp = tempfile::tempdir_in("/tmp").unwrap();
    let mut opts = options(temp.path());
    let daemon_ref = Arc::new(OnceLock::<Weak<Inner>>::new());
    let writes = Arc::new(SyncMutex::new(Vec::new()));
    let probe = daemon_ref.clone();
    let results = writes.clone();
    // Give the M1 wrapper an empty workspace table. Its writer observes
    // the lock at the actual rule transaction's free-space check.
    let wrapped = Arc::new(
        SqliteStore::open(
            &temp.path().join("wrapped"),
            StoreOptions {
                free_space: Arc::new(move || {
                    if std::thread::current().name() == Some("atrium-store-writer")
                        && let Some(inner) = probe.get().and_then(Weak::upgrade)
                    {
                        results
                            .lock()
                            .unwrap()
                            .push(inner.ws.gate.try_lock().is_err());
                    }
                    u64::MAX
                }),
                ..Default::default()
            },
        )
        .await
        .unwrap(),
    );
    opts.store_wrapper = Some(Arc::new(move |_| wrapped.clone()));
    let daemon = Daemon::start(opts).await.unwrap();
    let inner = &daemon.inner;
    daemon_ref.set(Arc::downgrade(inner)).unwrap();
    let id = WorkspaceId("ws_1111111111111111".into());
    inner
        .ws
        .store
        .create_workspace(WorkspaceRecord {
            workspace_id: id.clone(),
            name: "test".into(),
            settings: Default::default(),
            roots: vec![],
            created_ms: 1,
            updated_ms: 1,
        })
        .await
        .unwrap();
    let conn = Arc::new(Conn::with_limit(1, ClientRole::Dev, 1024));
    let create = || {
        crate::commands::run(
            inner,
            &conn,
            DaemonCommand::CreateRule {
                rule: RuleDraft {
                    scope: RuleScope::Workspace {
                        workspace_id: id.clone(),
                    },
                    tool_kind: ToolKind::Execute,
                    tool_name: None,
                    matcher: RuleMatcher::CommandPrefix {
                        argv: vec!["git".into()],
                    },
                    path_scope: None,
                    decision: RuleDecision::Deny,
                },
            },
        )
    };
    create().await.unwrap();
    assert_eq!(&*writes.lock().unwrap(), &[true]);
    {
        let edit = inner.ws.edit(inner).await.unwrap();
        let pending = create();
        tokio::pin!(pending);
        tokio::select! {
            biased;
            result = &mut pending => panic!("bypassed Edit: {result:?}"),
            result = edit.store().remove_workspace(&id) => { result.unwrap(); }
        }
        drop(edit);
        assert_eq!(pending.await.unwrap_err().0, ErrorCode::Invalid);
    }
    daemon.stop(true);
    timeout(COMMAND_DEADLINE, daemon.stopped()).await.unwrap();
}

#[tokio::test]
async fn root_write_rechecks_blocks_and_excludes_only_its_root() {
    let temp = tempfile::tempdir_in("/tmp").unwrap();
    let daemon = start(temp.path()).await;
    let inner = &daemon.inner;
    let root = |n: u32| RootRecord {
        root_id: RootId(format!("rt_{n:016x}")),
        position: n,
        path: temp.path().join(n.to_string()),
        common_dir: temp.path().join(format!("{n}/.git")),
        trusted_sha256: None,
    };
    let ws = WorkspaceRecord {
        workspace_id: WorkspaceId("ws_1111111111111111".into()),
        name: "example".into(),
        settings: Default::default(),
        roots: vec![root(1), root(2)],
        created_ms: 1,
        updated_ms: 1,
    };
    let a = &ws.roots[0].root_id;
    let b = &ws.roots[1].root_id;
    let edit = inner.ws.edit(inner).await.unwrap();
    edit.store_then_post(
        edit.store().create_workspace(ws.clone()),
        ServerMessage::WorkspaceUpdated {
            workspace: discovery::workspace(&ws),
        },
    )
    .await
    .unwrap();
    drop(edit);
    let until = Instant::now() + COMMAND_DEADLINE;
    let first = RootWrite::acquire(inner, a, None, until).await.unwrap();
    let second = RootWrite::acquire(inner, b, None, until).await.unwrap();
    assert!(inner.ws.root_lock(a).try_lock().is_err());
    assert!(inner.ws.root_lock(b).try_lock().is_err());
    assert_eq!(
        command(
            inner,
            DaemonCommand::RemoveWorkspace {
                workspace_id: ws.workspace_id.clone()
            }
        )
        .await
        .unwrap_err()
        .0,
        ErrorCode::Busy
    );
    let owner = ProcessOwner::Git {
        root: Some(a.clone()),
        worktree: None,
        op: None,
        path: ws.roots[0].path.clone(),
    };
    let recorder = Recorder::new(inner, None);
    let id = recorder.intent(&owner).await.unwrap();
    let pending = inner.ws.store.processes().await.unwrap();
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].owner, owner);
    assert!(pending[0].identity.is_none());
    let identity = atrium_host::supervise::ProcessIdentity {
        pid: 0,
        pgid: 0,
        start_time: 0,
        executable: temp.path().join("fake"),
    };
    recorder.confirm(id, &identity).await.unwrap();
    assert_eq!(
        inner.ws.store.processes().await.unwrap()[0].identity,
        Some(identity)
    );
    recorder.unverified(id, "unverified").await;
    assert!(inner.ws.store.processes().await.unwrap().is_empty());
    let blocks = inner.ws.store.blocks().await.unwrap();
    assert_eq!(blocks.len(), 1);
    assert_eq!(
        inner.hub().ws.blocks.get(&blocks[0].block_id),
        Some(&blocks[0])
    );
    // The lock was already held when the block landed. A git method's
    // very first process must now fail at intent, before exec.
    let ctx = atrium_git::GitCtx {
        owner: owner.clone(),
        deadline: until,
        cancel: Default::default(),
    };
    assert!(matches!(
        first.git().discover(&ctx, temp.path()).await,
        Err(atrium_git::GitError::Record(_))
    ));
    let read = recorder.intent(&owner).await.unwrap();
    recorder.clear(read).await; // abandoned before spawn
    assert!(inner.ws.store.processes().await.unwrap().is_empty());
    drop(first);
    assert!(matches!(
        RootWrite::acquire(inner, a, None, until).await,
        Err((ErrorCode::Blocked, _))
    ));
    drop(second);
    assert!(RootWrite::acquire(inner, b, None, until).await.is_ok());
    daemon.stop(true);
    timeout(COMMAND_DEADLINE, daemon.stopped()).await.unwrap();
}

#[test]
fn directory_swap_invalidates_a_probe() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path().canonicalize().unwrap().join("root");
    std::fs::create_dir_all(dir.join(".git")).unwrap();
    let checkout = config::Checkout::open(&dir).unwrap();
    checkout.verify().unwrap();
    std::fs::rename(&dir, temp.path().join("saved")).unwrap();
    std::fs::create_dir_all(dir.join(".git")).unwrap();
    assert_eq!(checkout.verify().unwrap_err().0, ErrorCode::Precondition);
}

#[tokio::test]
async fn expired_disk_work_is_never_started() {
    let called = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let flag = called.clone();
    let result = disk(Instant::now(), move || {
        flag.store(true, std::sync::atomic::Ordering::SeqCst);
        Ok(())
    })
    .await;
    assert_eq!(result, Err(deadline()));
    assert!(!called.load(std::sync::atomic::Ordering::SeqCst));
}
