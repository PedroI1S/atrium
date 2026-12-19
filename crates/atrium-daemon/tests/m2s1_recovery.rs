//! M2 stage 1 test stubs (contract `docs/contracts/m2-stage1.md`): Daemon: recovery and blocks (S7, S13, S15).
//!
//! The orchestrator wrote these stubs; their bodies are M2S1-07a's, which
//! un-ignores each one as it implements it (contract §8).

mod common;
mod m2s1_support;

use atrium_host::supervise::ProcessOwner;
use atrium_protocol::limits::BLOCKS_STOP_ALL;
use atrium_protocol::wire::{DaemonCommand as Cmd, ErrorCode as Code, ServerMessage as Msg};
use atrium_protocol::workspace::*;
use common::{Rig, soon};
use m2s1_support::*;

fn probe(path: &std::path::Path) -> ProcessOwner {
    ProcessOwner::Git {
        op: None,
        root: None,
        worktree: None,
        path: path.into(),
    }
}

fn ack(b: &Block) -> Cmd {
    Cmd::AcknowledgeBlock {
        block_id: b.block_id.clone(),
    }
}

async fn crashed_probes(count: usize) -> (Rig, std::path::PathBuf) {
    let mut rig = Rig::start().await;
    let path = repo(&rig, "main").await;
    rig.stop(true).await;
    let store = db(&rig).await;
    for _ in 0..count {
        store.process_intent(&probe(&path)).await.unwrap();
    }
    drop(store);
    rig.boot(|_| {}).await;
    (rig, path)
}

/// S13.
#[tokio::test]
async fn s13_killed_between_intent_and_confirm() {
    // Re-exec the test so SIGKILL really loses the writer and all memory.
    // Stage the durable boundary directly, before anything can spawn.
    const CHILD: &str = "ATRIUM_TEST_CRASH_PROBE";
    if let Some(path) = std::env::var_os(CHILD) {
        let path = std::path::PathBuf::from(path);
        let paths = common::paths(&path);
        let home = path.join("home");
        let mut opts = atrium_daemon::Options::new(paths.clone(), home.clone());
        opts.unit_paths_runner = None;
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        opts.store_wrapper = Some(std::sync::Arc::new(move |s| {
            tx.send(s.clone()).unwrap();
            s
        }));
        let _daemon = atrium_daemon::Daemon::start(opts).await.unwrap();
        let store = soon(rx.recv()).await.unwrap();
        store
            .workspaces()
            .process_intent(&probe(&home.join("main").canonicalize().unwrap()))
            .await
            .unwrap();
        std::fs::write(path.join("intent"), "").unwrap();
        soon(std::future::pending::<()>()).await;
        return;
    }
    let mut rig = Rig::in_folder(common::folder());
    let root = repo(&rig, "main").await;
    let mut child = tokio::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "s13_killed_between_intent_and_confirm"])
        .env_clear()
        .env("HOME", &rig.home)
        .env(CHILD, rig.folder.path())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    common::until(|| rig.folder.path().join("intent").exists()).await;
    soon(child.kill()).await.unwrap();
    let rows = db(&rig).await.processes().await.unwrap();
    assert_eq!(rows.len(), 1);
    assert!(rows[0].identity.is_none());
    rig.boot(|_| {}).await;
    let snap = view(&rig).await;
    assert_eq!(snap.blocks.len(), 1);
    assert_eq!(
        snap.blocks[0].resource,
        BlockedResource::Path {
            path: root.display().to_string()
        }
    );
    assert_eq!(rig.dev().await.refused(add_cmd(&root)).await, Code::Blocked);
    rig.stop(true).await;
    assert!(db(&rig).await.processes().await.unwrap().is_empty());
}

/// S13.
#[test]
#[ignore = "M2S1-07a"]
fn s13_killed_during_check_commit_and_terminal() {
    unimplemented!("M2S1-07a")
}

/// S13.
#[tokio::test]
async fn s13_each_block_stops_exactly_its_resources() {
    let (mut rig, path) = crashed_probes(1).await;
    let mut c = rig.dev().await;
    let other = repo(&rig, "other").await;
    let ws = add(&mut c, &other).await;
    assert_eq!(c.refused(add_cmd(&path)).await, Code::Blocked);
    let cmd = || Cmd::AddRoot {
        workspace_id: ws.workspace_id.clone(),
        path: path.display().to_string(),
    };
    assert_eq!(c.refused(cmd()).await, Code::Blocked);
    let s = view(&rig).await;
    c.ok(ack(&s.blocks[0])).await;
    c.ok(cmd()).await;
    let wt = view(&rig)
        .await
        .trees
        .into_iter()
        .find(|wt| wt.path == other.display().to_string())
        .unwrap();
    rig.stop(true).await;
    let store = db(&rig).await;
    store
        .process_intent(&ProcessOwner::CheckRun {
            run: atrium_protocol::checks::CheckRunId("run_0000000000000001".into()),
            worktree: wt.worktree_id.clone(),
            slot: 0,
        })
        .await
        .unwrap();
    store
        .process_intent(&ProcessOwner::Terminal {
            terminal: atrium_protocol::terminal::TerminalId("term_0000000000000001".into()),
            worktree: wt.worktree_id.clone(),
        })
        .await
        .unwrap();
    drop(store);
    rig.boot(|_| {}).await;
    let blocks = view(&rig).await.blocks;
    assert_eq!(blocks.len(), 4);
    let count = |r| blocks.iter().filter(|b| b.resource == r).count();
    assert_eq!(
        count(BlockedResource::Worktree {
            worktree_id: wt.worktree_id
        }),
        2
    );
    assert_eq!(
        count(BlockedResource::Root {
            root_id: wt.root_id.clone()
        }),
        1
    );
    assert_eq!(
        count(BlockedResource::Slot {
            workspace_id: ws.workspace_id.clone(),
            slot: 0
        }),
        1
    );
    let mut c = rig.dev().await;
    for b in &blocks {
        if !matches!(b.resource, BlockedResource::Slot { .. }) {
            c.ok(ack(b)).await;
        }
    }
    assert_eq!(
        c.refused(Cmd::RemoveWorkspace {
            workspace_id: ws.workspace_id
        })
        .await,
        Code::Blocked
    );
    rig.stop(true).await;
}

/// S13.
#[tokio::test]
async fn s13_acknowledging_one_block_leaves_the_others() {
    let (mut rig, path) = crashed_probes(2).await;
    let mut c = rig.dev().await;
    let blocks = snapshot(&mut c).await.blocks;
    assert_eq!(blocks.len(), 2);
    c.ok(ack(&blocks[0])).await;
    assert!(matches!(c.next().await,Msg::BlockRemoved{block_id} if block_id==blocks[0].block_id));
    assert_eq!(c.refused(ack(&blocks[0])).await, Code::UnknownTarget);
    assert_eq!(view(&rig).await.blocks, blocks[1..]);
    assert_eq!(c.refused(add_cmd(&path)).await, Code::Blocked);
    rig.stop(true).await;
}

/// S13.
#[tokio::test]
async fn s13_acknowledge_then_restart_doesnt_recreate() {
    let (mut rig, path) = crashed_probes(1).await;
    rig.dev().await.ok(ack(&view(&rig).await.blocks[0])).await;
    rig.stop(true).await;
    rig.boot(|_| {}).await;
    assert!(view(&rig).await.blocks.is_empty());
    add(&mut rig.dev().await, &path).await;
    rig.stop(true).await;
}

/// S13.
#[tokio::test]
async fn s13_two_unverified_processes_give_two_root_blocks() {
    let mut rig = Rig::start().await;
    let path = repo(&rig, "main").await;
    let ws = add(&mut rig.dev().await, &path).await;
    let root = ws.roots[0].root_id.clone();
    rig.stop(true).await;
    let store = db(&rig).await;
    for _ in 0..2 {
        store
            .process_intent(&ProcessOwner::Git {
                op: None,
                path: path.clone(),
                root: Some(root.clone()),
                worktree: None,
            })
            .await
            .unwrap();
    }
    drop(store);
    rig.boot(|_| {}).await;
    let blocks = view(&rig).await.blocks;
    assert_eq!(blocks.len(), 2);
    assert!(blocks.iter().all(|b| b.resource
        == BlockedResource::Root {
            root_id: root.clone()
        }));
    let mut c = rig.dev().await;
    c.ok(ack(&blocks[0])).await;
    assert_eq!(
        c.refused(Cmd::RemoveRoot {
            workspace_id: ws.workspace_id,
            root_id: root
        })
        .await,
        Code::Blocked
    );
    assert_eq!(view(&rig).await.blocks, blocks[1..]);
    rig.stop(true).await;
}

/// S13.
#[tokio::test]
async fn s13_blocks_past_stop_all_are_all_recorded() {
    let (mut rig, _) = crashed_probes(BLOCKS_STOP_ALL + 2).await;
    let other = repo(&rig, "other").await;
    let blocks = view(&rig).await.blocks;
    assert_eq!(blocks.len(), BLOCKS_STOP_ALL + 2);
    let mut c = rig.dev().await;
    assert_eq!(
        c.refused(Cmd::StartThread {
            agent: common::native(),
            message: None,
            location: Default::default()
        })
        .await,
        Code::Blocked
    );
    assert_eq!(
        c.refused(Cmd::ProbeProviders {
            preset: atrium_protocol::policy::Preset::Normal
        })
        .await,
        Code::Blocked
    );
    for b in blocks.iter().take(3) {
        assert_eq!(c.refused(add_cmd(&other)).await, Code::Blocked);
        c.ok(ack(b)).await;
    }
    add(&mut c, &other).await;
    rig.stop(true).await;
    let store = db(&rig).await;
    assert!(store.processes().await.unwrap().is_empty());
    assert_eq!(store.blocks().await.unwrap().len(), BLOCKS_STOP_ALL - 1);
}

/// S7: no foreign folder or branch touched.
#[test]
#[ignore = "M2S1-07a"]
fn s7_crash_at_each_create_and_remove_step() {
    unimplemented!("M2S1-07a")
}

/// S15: a crash after the run's rows are deleted and before its log folder is unlinked; the next start sweeps the orphan folder.
#[test]
#[ignore = "M2S1-07a"]
fn s15_crash_between_row_delete_and_unlink_is_swept() {
    unimplemented!("M2S1-07a")
}

/// Requirement 6: processes, operations, worktree intents, lock files, orphan logs, discovery.
#[test]
#[ignore = "M2S1-07a"]
fn req6_recovery_order() {
    unimplemented!("M2S1-07a")
}

#[tokio::test]
async fn lock_files_are_never_acknowledged_or_unlinked() {
    let mut rig = Rig::start().await;
    let path = repo(&rig, "main").await;
    let ws = add(&mut rig.dev().await, &path).await;
    rig.stop(true).await;
    let lock = path.join(".git/index.lock");
    std::fs::write(&lock, "foreign").unwrap();
    let block = Block {
        block_id: BlockId("blk_abcdefabcdef0001".into()),
        resource: BlockedResource::Root {
            root_id: ws.roots[0].root_id.clone(),
        },
        kind: BlockKind::LockFile {
            path: lock.display().to_string(),
        },
        since_ms: 1,
    };
    db(&rig).await.add_block(&block).await.unwrap();
    rig.boot(|_| {}).await;
    assert_eq!(
        rig.dev().await.refused(ack(&block)).await,
        Code::Precondition
    );
    assert_eq!(view(&rig).await.blocks, [block]);
    assert_eq!(std::fs::read_to_string(lock).unwrap(), "foreign");
    rig.stop(true).await;
}

#[tokio::test]
async fn recovery_verifies_identity_before_signalling_or_clearing() {
    use atrium_host::supervise;
    let mut rig = Rig::start().await;
    rig.stop(true).await;
    let store = db(&rig).await;
    let spawn = || {
        let mut cmd = tokio::process::Command::new("/bin/sleep");
        cmd.arg("60")
            .env_clear()
            .env("HOME", &rig.home)
            .kill_on_drop(true);
        supervise::spawn_recorded(cmd).map_err(|e| e.error).unwrap()
    };
    let mut owned = spawn();
    let mut foreign = spawn();
    let mut mismatch = foreign.identity.clone();
    mismatch.start_time += 1;
    for (path, identity) in [("owned", &owned.identity), ("foreign", &mismatch)] {
        let id = store
            .process_intent(&probe(&rig.home.join(path)))
            .await
            .unwrap();
        store.process_confirm(id, identity).await.unwrap();
    }
    drop(store);
    // Reap the owned child concurrently so the supervisor can see the
    // group disappear. The mismatched leader must survive recovery.
    let (_, status) = tokio::join!(rig.boot(|_| {}), soon(owned.child.wait()));
    assert!(!status.unwrap().success());
    assert!(foreign.child.try_wait().unwrap().is_none());
    soon(foreign.child.kill()).await.unwrap();
    let snap = view(&rig).await;
    assert_eq!(snap.blocks.len(), 1);
    assert_eq!(
        snap.blocks[0].resource,
        BlockedResource::Path {
            path: rig.home.join("foreign").display().to_string()
        }
    );
    rig.stop(true).await;
    assert!(db(&rig).await.processes().await.unwrap().is_empty());
}

#[tokio::test]
async fn terminal_recovery_ends_the_other_process_group_too() {
    use atrium_host::supervise::identify;
    use atrium_protocol::terminal::TerminalId;
    use std::process::Stdio;
    use tokio::io::AsyncWriteExt;
    const READY: &str = "ATRIUM_TEST_TERMINAL_READY";
    if let Some(ready) = std::env::var_os(READY) {
        rustix::process::setsid().unwrap();
        // The parent holds the only writer. Even if recovery misses this
        // group, closing that pipe releases the child.
        let mut job = tokio::process::Command::new("/bin/cat")
            .stdin(Stdio::inherit())
            .stdout(Stdio::null())
            .process_group(0)
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        std::fs::write(ready, b"").unwrap();
        soon(job.wait()).await.unwrap();
        return;
    }
    let mut rig = Rig::start().await;
    add(&mut rig.dev().await, &repo(&rig, "main").await).await;
    let worktree = view(&rig).await.trees.remove(0).worktree_id;
    rig.stop(true).await;
    let ready = rig.home.join("ready");
    let mut leader = tokio::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "terminal_recovery_ends_the_other_process_group_too",
        ])
        .env_clear()
        .env("HOME", &rig.home)
        .env(READY, &ready)
        .stdin(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let mut pipe = leader.stdin.take().unwrap();
    common::until(|| ready.exists()).await;
    let identity = identify(leader.id().unwrap()).unwrap().unwrap();
    let store = db(&rig).await;
    let id = store
        .process_intent(&ProcessOwner::Terminal {
            terminal: TerminalId("term_1111111111111111".into()),
            worktree,
        })
        .await
        .unwrap();
    store.process_confirm(id, &identity).await.unwrap();
    drop(store);
    #[cfg(target_os = "macos")]
    {
        // S10 requires refusal on systems without versioned process signals.
        let os = soon(
            tokio::process::Command::new("/usr/bin/sw_vers")
                .arg("-productVersion")
                .env_clear()
                .env("HOME", &rig.home)
                .kill_on_drop(true)
                .output(),
        )
        .await
        .unwrap();
        assert!(os.status.success());
        let version = String::from_utf8(os.stdout).unwrap();
        let mut parts = version.trim().split('.').map(|n| n.parse::<u32>().unwrap());
        if (parts.next().unwrap(), parts.next().unwrap_or(0)) < (14, 2) {
            rig.boot(|_| {}).await;
            assert_eq!(view(&rig).await.blocks.len(), 1);
            assert!(leader.try_wait().unwrap().is_none());
            drop(pipe);
            assert!(soon(leader.wait()).await.unwrap().success());
            rig.stop(true).await;
            return;
        }
    }
    let (_, status) = tokio::join!(rig.boot(|_| {}), soon(leader.wait()));
    assert!(!status.unwrap().success());
    let result = soon(pipe.write_all(b"still there?")).await;
    drop(pipe);
    assert_eq!(result.unwrap_err().kind(), std::io::ErrorKind::BrokenPipe);
    assert!(view(&rig).await.blocks.is_empty());
    rig.stop(true).await;
    assert!(db(&rig).await.processes().await.unwrap().is_empty());
}

#[tokio::test]
async fn missing_checkout_on_full_disk_keeps_the_stored_tree() {
    use atrium_protocol::thread::{InboxItem, InboxReason};
    use std::sync::atomic::Ordering;
    let mut rig = Rig::start().await;
    let root = repo(&rig, "main").await;
    add(&mut rig.dev().await, &root).await;
    let tree = view(&rig).await.trees.remove(0);
    rig.stop(true).await;
    std::fs::rename(root, rig.home.join("moved")).unwrap();
    rig.free_bytes.store(0, Ordering::Relaxed);
    rig.boot(|_| {}).await;
    let snap = view(&rig).await;
    assert_eq!(snap.trees[0].worktree_id, tree.worktree_id);
    assert_eq!(snap.trees[0].state, WorktreeState::Ready);
    let mut c = rig.dev().await;
    soon(async {
        loop {
            let items: Vec<InboxItem> = serde_json::from_value(c.ok(Cmd::ListInbox).await).unwrap();
            if items.iter().any(|i| i.reason == InboxReason::StorageFull) {
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await;
    rig.stop(true).await;
    rig.free_bytes.store(u64::MAX, Ordering::Relaxed);
    rig.boot(|_| {}).await;
    assert_eq!(view(&rig).await.trees[0].state, WorktreeState::Missing);
    rig.stop(true).await;
}

#[tokio::test]
async fn subscription_includes_only_latest_finished_op_and_retained_terminals() {
    use atrium_protocol::git::*;
    use atrium_protocol::terminal::*;
    use atrium_protocol::thread::Cleanup;
    let mut rig = Rig::start().await;
    let root = repo(&rig, "main").await;
    add(&mut rig.dev().await, &root).await;
    let wt = view(&rig).await.trees.remove(0).worktree_id;
    rig.stop(true).await;
    let store = db(&rig).await;
    for i in 1..=2 {
        store
            .put_git_op(&GitOpSummary {
                op_id: GitOpId(format!("op_{i:016x}")),
                worktree_id: wt.clone(),
                kind: GitOpKind::Push,
                state: GitOpState::Finished {
                    outcome: GitOpOutcome::Interrupted { cleaned: false },
                },
                started_at_ms: i,
                finished_at_ms: Some(i + 1),
            })
            .await
            .unwrap();
    }
    let terminal_id = TerminalId("term_0000000000000001".into());
    store
        .put_terminal(&atrium_core::TerminalRecord {
            terminal_id: terminal_id.clone(),
            worktree_id: wt,
            thread_id: None,
            state: TerminalState::Exited {
                code: Some(0),
                end: TerminalEnd::Closed,
                cleanup: Cleanup::Verified,
            },
            created_ms: 2,
        })
        .await
        .unwrap();
    drop(store);
    rig.boot(|_| {}).await;
    let snap = view(&rig).await;
    assert_eq!(snap.terminals.len(), 1);
    assert_eq!(snap.terminals[0].terminal_id, terminal_id);
    assert_eq!(snap.ops.len(), 1);
    assert_eq!(snap.ops[0].op_id.0, "op_0000000000000002");
    rig.stop(true).await;
}
