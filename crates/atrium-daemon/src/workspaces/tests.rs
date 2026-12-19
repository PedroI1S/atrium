//! These boundaries are below the socket. Exercise them with the real
//! daemon, store and recorder even before B has a command that writes git.
use super::*;
use crate::Daemon;
use atrium_host::lifecycle::Paths;
use atrium_host::supervise::{ProcessOwner, ProcessRecorder};

async fn start(dir: &Path) -> Daemon {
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
    Daemon::start(options).await.unwrap()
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
