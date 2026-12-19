//! M2 stage 1 test stubs (contract `docs/contracts/m2-stage1.md`): Daemon: recovery and blocks (S7, S13, S15).
//!
//! The orchestrator wrote these stubs; their bodies are M2S1-07a's, which
//! un-ignores each one as it implements it (contract §8).

mod common;
mod m2s1_git_support;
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
#[tokio::test]
async fn s7_crash_at_each_create_and_remove_step() {
    use atrium_core::{LeafId, WorktreeOp, WorktreeRecord};
    use m2s1_git_support::{commit_file, contents, created, head, private_rig, remove_cmd};
    use std::os::unix::fs::{DirBuilderExt, MetadataExt};
    use std::path::Path;

    let mut rig = private_rig().await;
    let root = repo(&rig, "main").await;
    let base = commit_file(&root, "tracked", "one\n").await;
    let mut c = rig.dev().await;
    let ws = add(&mut c, &root).await;
    let mut w = m2s1_git_support::Watch::new(&rig).await;
    // A real worktree for each case of a removal, and for the two creations
    // that git had finished.
    let mut made = std::collections::HashMap::new();
    for name in [
        "whole", "swapped", "kept", "done", "moved", "unwanted", "lost", "foreign", "empty",
    ] {
        let tree = created(&mut c, &mut w, &ws, name).await;
        made.insert(name, tree.worktree_id);
    }
    rig.stop(true).await;
    let dir = root.with_file_name("main-wt");
    let leaf = |path: &Path| {
        let meta = std::fs::symlink_metadata(path).unwrap();
        Some(LeafId {
            dev: meta.dev(),
            ino: meta.ino(),
        })
    };
    let mkdir = |path: &Path| {
        std::fs::DirBuilder::new().mode(0o700).create(path).unwrap();
    };
    let store = db(&rig).await;
    let records = store.worktrees().await.unwrap();
    let record = |id: &WorktreeId| {
        let mut records = records.iter();
        records.find(|t| t.worktree_id == *id).unwrap().clone()
    };
    let creating = |name: &str, n: u32, branch_created| WorktreeRecord {
        worktree_id: WorktreeId(format!("wt_{n:016x}")),
        path: dir.join(name),
        branch: Some(format!("atrium/{name}")),
        leaf: None,
        state: WorktreeState::Creating,
        op: Some(WorktreeOp::Create {
            branch: format!("atrium/{name}"),
            branch_created,
            base_commit: base.clone(),
        }),
        ..record(&made["whole"])
    };
    let branch = async |name: &str| {
        git(&root, &["branch", &format!("atrium/{name}"), &base]).await;
    };
    let mut crashed = Vec::new();

    // ---- Creation ----
    // 1. The intent alone. The folder and the branch are somebody else's.
    crashed.push(creating("intent", 1, false));
    mkdir(&dir.join("intent"));
    std::fs::write(dir.join("intent/theirs"), "theirs").unwrap();
    branch("intent").await;
    // 2. The folder was made, and that isn't stored.
    crashed.push(creating("unstored", 2, false));
    mkdir(&dir.join("unstored"));
    // 3. The folder is stored. The branch isn't: it isn't known to be ours.
    let mut t = creating("folder", 3, false);
    mkdir(&t.path);
    t.leaf = leaf(&t.path);
    crashed.push(t);
    branch("folder").await;
    // 4. Both are, and git was not started.
    let mut t = creating("branch", 4, true);
    mkdir(&t.path);
    t.leaf = leaf(&t.path);
    crashed.push(t);
    branch("branch").await;
    // 5. As 4, but the branch has the user's commits.
    let mut t = creating("used", 5, true);
    mkdir(&t.path);
    t.leaf = leaf(&t.path);
    crashed.push(t);
    let tree = format!("{base}^{{tree}}");
    let used = git(&root, &["commit-tree", "-p", &base, "-m", "used", &tree]).await;
    git(&root, &["branch", "atrium/used", &used]).await;
    // 6. Git had begun to write files.
    let mut t = creating("half", 6, true);
    mkdir(&t.path);
    std::fs::write(t.path.join("tracked"), "on").unwrap();
    t.leaf = leaf(&t.path);
    crashed.push(t);
    branch("half").await;
    // 7. Git was done, and that isn't stored.
    let create = |name: &str| {
        let mut t = record(&made[name]);
        t.state = WorktreeState::Creating;
        t.op = Some(WorktreeOp::Create {
            branch: format!("atrium/{name}"),
            branch_created: true,
            base_commit: base.clone(),
        });
        t
    };
    crashed.push(create("whole"));
    // 8. As 7, but the folder was replaced by a copy since.
    crashed.push(create("swapped"));
    let swapped = dir.join("swapped");
    std::fs::rename(&swapped, dir.join("original")).unwrap();
    mkdir(&swapped);
    std::fs::copy(dir.join("original/.git"), swapped.join(".git")).unwrap();

    // ---- Removal ----
    let remove = |name: &str, deletion| {
        let mut t = record(&made[name]);
        t.state = WorktreeState::Removing;
        t.op = Some(WorktreeOp::Remove {
            discard_changes: true,
            branch: deletion,
            branch_tip: Some(base.clone()),
        });
        t
    };
    let gone = async |name: &str| {
        let path = dir.join(name);
        let path = path.to_str().unwrap();
        git(&root, &["worktree", "remove", "--force", path]).await;
    };
    // 1. Git was not started: nothing is deleted without the user.
    crashed.push(remove("kept", BranchDeletion::Force));
    std::fs::write(dir.join("kept/work"), "work").unwrap();
    // 2. Git was done.
    crashed.push(remove("done", BranchDeletion::IfMerged));
    gone("done").await;
    // 3. As 2, and the branch moved since.
    crashed.push(remove("moved", BranchDeletion::Force));
    gone("moved").await;
    git(&root, &["branch", "-f", "atrium/moved", &used]).await;
    // 4. As 2, and the branch was deleted too.
    crashed.push(remove("unwanted", BranchDeletion::Force));
    gone("unwanted").await;
    git(&root, &["branch", "-D", "atrium/unwanted"]).await;
    // 5. The folder is gone, and git still has the worktree.
    crashed.push(remove("lost", BranchDeletion::Force));
    std::fs::remove_dir_all(dir.join("lost")).unwrap();
    // 6. As 2, and somebody made a folder there.
    crashed.push(remove("foreign", BranchDeletion::Force));
    // It was made before the other went: the filesystem may give a new folder
    // the inode that was just freed, and then it would be the same `LeafId`.
    mkdir(&dir.join("theirs"));
    std::fs::write(dir.join("theirs/theirs"), "theirs").unwrap();
    gone("foreign").await;
    std::fs::rename(dir.join("theirs"), dir.join("foreign")).unwrap();
    // 7. Git forgot it, and the empty folder is still the one Atrium made.
    crashed.push(remove("empty", BranchDeletion::Force));
    std::fs::rename(dir.join("empty"), dir.join("aside")).unwrap();
    git(&root, &["worktree", "prune", "--expire", "now"]).await;
    std::fs::rename(dir.join("aside"), dir.join("empty")).unwrap();
    for entry in std::fs::read_dir(dir.join("empty")).unwrap() {
        std::fs::remove_file(entry.unwrap().path()).unwrap();
    }
    // `prune` took the registrations of 5 and, for the folder that was
    // replaced, nothing: give 5 its own back.
    let lost = root.join(".git/worktrees/lost");
    std::fs::create_dir_all(&lost).unwrap();
    let back = format!("{}/.git\n", dir.join("lost").display());
    std::fs::write(lost.join("gitdir"), back).unwrap();
    std::fs::write(lost.join("commondir"), "../..\n").unwrap();
    std::fs::write(lost.join("HEAD"), "ref: refs/heads/atrium/lost\n").unwrap();

    for t in &crashed {
        store.put_worktree(t).await.unwrap();
    }
    drop(store);
    let foreign = ["intent", "unstored", "half", "swapped", "kept", "foreign"];
    let before = foreign.map(|name| contents(&dir.join(name)));

    // Twice: a second start finds nothing to do.
    for _ in 0..2 {
        rig.boot(|_| {}).await;
        let snap = view(&rig).await;
        assert!(snap.blocks.is_empty(), "{:?}", snap.blocks);
        assert_eq!(foreign.map(|name| contents(&dir.join(name))), before);
        let mut kept = git(&root, &["branch", "--format=%(refname:short)"]).await;
        kept.push('\n');
        let state = |name: &str| {
            let path = dir.join(name);
            let mut trees = snap.trees.iter();
            let tree = trees.find(|t| Path::new(&t.path) == path)?;
            let branch = tree.branch.is_some();
            assert_eq!(tree.kind, WorktreeKind::Owned);
            Some((tree.state.clone(), branch))
        };
        // Each case: whether the record claims a branch, whether there is
        // one of that name, and what the message says.
        for (name, claimed, exists, says) in [
            ("intent", false, true, "interrupted"),
            ("unstored", false, false, "interrupted"),
            ("folder", false, true, "interrupted"),
            ("branch", false, false, "interrupted"),
            ("used", true, true, "kept"),
            ("half", false, false, "left in place"),
            ("swapped", true, true, "interrupted"),
            ("kept", true, true, "still there"),
            ("moved", true, true, "kept"),
            ("lost", true, true, "git worktree prune"),
            ("foreign", true, true, "replaced"),
        ] {
            let (state, branch) = state(name).expect(name);
            let WorktreeState::Failed { message } = state else {
                panic!("{name}: {state:?}");
            };
            assert!(message.contains(says), "{name}: {message}");
            assert_eq!(branch, claimed, "{name}");
            assert_eq!(kept.contains(&format!("atrium/{name}\n")), exists, "{name}");
        }
        assert_eq!(state("whole"), Some((WorktreeState::Ready, true)));
        for name in ["done", "unwanted", "empty"] {
            assert_eq!(state(name), None, "{name}");
            assert!(!kept.contains(&format!("atrium/{name}\n")), "{name}");
            assert!(!dir.join(name).exists(), "{name}");
        }
        for name in ["folder", "branch", "used"] {
            assert!(!dir.join(name).exists(), "{name}");
        }
        rig.stop(true).await;
        let store = db(&rig).await;
        assert!(store.processes().await.unwrap().is_empty());
        let trees = store.worktrees().await.unwrap();
        assert!(trees.iter().all(|t| t.op.is_none()));
    }
    assert_eq!(git(&root, &["rev-parse", "atrium/used"]).await, used);
    assert_eq!(git(&root, &["rev-parse", "atrium/moved"]).await, used);
    assert_eq!(head(&dir.join("whole")).await, base);

    // What was adopted is a worktree like any other.
    rig.boot(|_| {}).await;
    let mut c = rig.dev().await;
    let mut w = m2s1_git_support::Watch::new(&rig).await;
    let whole = &made["whole"];
    c.ok(remove_cmd(whole, false, BranchDeletion::Force)).await;
    w.removed(whole).await.unwrap();
    assert!(!dir.join("whole").exists());
    rig.stop(true).await;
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
