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

/// A daemon in a process of its own, for a test to kill: it opens `folder` as
/// [`Rig`] would, and runs until then.
async fn daemon_to_kill(folder: &std::path::Path) {
    let mut options =
        atrium_daemon::Options::new(common::paths(folder), folder.join("home").to_path_buf());
    options.unit_paths_runner = None;
    options.xdg_config_home = None;
    options.dev_socket = true;
    let _daemon = atrium_daemon::Daemon::start(options).await.unwrap();
    soon(std::future::pending::<()>()).await;
}

/// SIGKILL while a check runs: the check outlives the daemon, and the next
/// start ends it and says so.
async fn killed_during_a_check(test: &str) {
    use atrium_protocol::checks::*;
    use atrium_protocol::thread::Cleanup;
    use checks::*;
    const FOLDER: &str = "ATRIUM_TEST_DAEMON_TO_KILL";
    if let Some(folder) = std::env::var_os(FOLDER) {
        return daemon_to_kill(std::path::Path::new(&folder)).await;
    }
    let rig = Rig::in_folder(common::folder());
    let mut child = tokio::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", test, "--include-ignored"])
        .env(FOLDER, rig.folder.path())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    common::listening(&rig.paths.socket).await;
    let mut p = Project::on(
        rig,
        &format!(
            "[checks]\nslow = 'echo $$ > $HOME/part; mv $HOME/part $HOME/pid; {}'\nlast = 'true'",
            waits("go")
        ),
    )
    .await;
    let running = p.run(None).await.run_id;
    let queued = p.run(None).await.run_id;
    common::until(|| home("pid").exists()).await;
    let pid = std::fs::read_to_string(home("pid")).unwrap();
    let pid = pid.trim().parse().unwrap();
    soon(child.kill()).await.unwrap();
    assert!(
        atrium_host::supervise::identify(pid).unwrap().is_some(),
        "the check outlived its daemon"
    );
    p.reboot().await;
    common::until(|| atrium_host::supervise::identify(pid).unwrap().is_none()).await;
    let runs = p.runs().await;
    assert_eq!([&runs[0].run_id, &runs[1].run_id], [&queued, &running]);
    for run in &runs {
        assert_eq!(outcome(run), Some(&RunOutcome::Interrupted));
        assert!(run.finished_at_ms.is_some());
    }
    let statuses = |run: &CheckRunSummary| -> Vec<_> {
        run.results.iter().map(|r| r.status.clone()).collect()
    };
    assert_eq!(
        statuses(&runs[0]),
        [CheckStatus::Skipped, CheckStatus::Skipped]
    );
    assert_eq!(
        statuses(&runs[1]),
        [CheckStatus::Cancelled, CheckStatus::Skipped]
    );
    assert_eq!(runs[0].cleanup, None);
    assert_eq!(runs[1].cleanup, Some(Cleanup::Verified));
    let snap = view(&p.rig).await;
    assert!(snap.blocks.is_empty());
    let shown = snap.trees[0].checks.as_ref().unwrap();
    assert_eq!(shown.run_id, queued);
    assert_eq!(shown.outcome, Some(RunOutcome::Interrupted));
    // Nothing holds the worktree or the slot.
    open("go");
    let run = p.run(None).await.run_id;
    let done = p.finished(&run).await;
    assert_eq!(outcome(&done), Some(&RunOutcome::Passed));
    p.rig.stop(true).await;
    assert!(db(&p.rig).await.processes().await.unwrap().is_empty());
}

/// S13, the part of `s13_killed_during_check_commit_and_terminal` that needs
/// only checks.
#[tokio::test]
async fn s13_killed_during_a_check() {
    if checks::isolated("s13_killed_during_a_check").await {
        killed_during_a_check("s13_killed_during_a_check").await;
    }
}

/// S13.
///
/// Missing: the same kill during a `Commit` (stage B) and with a terminal open
/// (M2S1-07b).
#[tokio::test]
#[ignore = "M2S1-07a"]
async fn s13_killed_during_check_commit_and_terminal() {
    const TEST: &str = "s13_killed_during_check_commit_and_terminal";
    if checks::isolated(TEST).await {
        killed_during_a_check(TEST).await;
        unimplemented!("M2S1-07a: a commit (stage B) and a terminal (M2S1-07b)")
    }
}

/// S13: a check whose process can't be found again. Its run says so, and what
/// it could touch is blocked until the user says it is fine.
#[tokio::test]
async fn s13_a_check_with_unknown_cleanup_blocks_its_resources() {
    use atrium_protocol::checks::*;
    use atrium_protocol::thread::Cleanup;
    let rig = Rig::start().await;
    let mut p = checks::Project::on(rig, "[checks]\nok = 'true'").await;
    p.rig.stop(true).await;
    let store = db(&p.rig).await;
    let mut unknown = checks::record(&p.ws, &p.tree, 1);
    unknown.summary.state = CheckRunState::Running { position: 0 };
    unknown.summary.results[0].status = CheckStatus::Running;
    // An earlier check of the same run was cleaned up. That says nothing
    // about this one.
    unknown.summary.cleanup = Some(Cleanup::Verified);
    // This one lost its process record too.
    let mut lost = unknown.clone();
    lost.summary.run_id = CheckRunId("run_0000000000000002".into());
    for run in [&unknown, &lost] {
        store.insert_run(run).await.unwrap();
    }
    store
        .process_intent(&ProcessOwner::CheckRun {
            run: unknown.summary.run_id.clone(),
            worktree: p.tree.clone(),
            slot: 0,
        })
        .await
        .unwrap();
    drop(store);
    p.reboot().await;
    let runs = p.runs().await;
    let cleanups: Vec<_> = runs.iter().map(|run| run.cleanup).collect();
    assert_eq!(cleanups, [None, Some(Cleanup::Unverified)]);
    for run in &runs {
        assert_eq!(checks::outcome(run), Some(&RunOutcome::Interrupted));
        assert_eq!(run.results[0].status, CheckStatus::Cancelled);
    }
    let resources: Vec<_> = view(&p.rig)
        .await
        .blocks
        .into_iter()
        .map(|block| block.resource)
        .collect();
    assert_eq!(resources.len(), 3);
    for resource in [
        BlockedResource::Worktree {
            worktree_id: p.tree.clone(),
        },
        BlockedResource::Root {
            root_id: p.ws.roots[0].root_id.clone(),
        },
        BlockedResource::Slot {
            workspace_id: p.ws.workspace_id.clone(),
            slot: 0,
        },
    ] {
        assert!(resources.contains(&resource), "{resource:?}");
    }
    p.rig.stop(true).await;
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
#[tokio::test]
async fn s15_crash_between_row_delete_and_unlink_is_swept() {
    use atrium_protocol::limits::CHECK_RUNS_KEPT_PER_WORKTREE;
    let rig = Rig::start().await;
    let mut p = checks::Project::on(rig, "[checks]\nok = 'true'").await;
    p.rig.stop(true).await;
    let logs = p.rig.paths.data_dir.join("checks");
    let folder = |n: u64| logs.join(format!("run_{n:016x}"));
    let store = db(&p.rig).await;
    let count = CHECK_RUNS_KEPT_PER_WORKTREE as u64 + 1;
    let mut unlinked = Vec::new();
    for n in 1..=count {
        std::fs::create_dir_all(folder(n)).unwrap();
        std::fs::write(folder(n).join("0.log"), "log").unwrap();
        // The crash: the row's deletion is stored, and the folder it asks
        // to be unlinked is left.
        unlinked.extend(checks::passed(&*store, &checks::record(&p.ws, &p.tree, n)).await);
    }
    assert_eq!(unlinked.len(), 1);
    assert_eq!(unlinked[0].file_name(), folder(1).file_name());
    drop(store);
    // Not Atrium's: it stays.
    std::fs::create_dir(logs.join("notes")).unwrap();
    assert!(folder(1).exists());
    p.reboot().await;
    assert!(!folder(1).exists());
    assert!((2..=count).all(|n| folder(n).join("0.log").exists()));
    assert!(logs.join("notes").exists());
    assert_eq!(p.runs().await.len(), CHECK_RUNS_KEPT_PER_WORKTREE);
    p.rig.stop(true).await;
}

/// Requirement 6, for what stages A and C recover: the process, then the run
/// that takes its cleanup from it, then the logs, whose row that end pruned,
/// and last discovery, which the runs' worktree comes out of.
async fn recovery_order() {
    use atrium_protocol::checks::*;
    use atrium_protocol::limits::CHECK_RUNS_KEPT_PER_WORKTREE;
    use atrium_protocol::thread::Cleanup;
    let rig = Rig::start().await;
    let root = repo(&rig, "main").await;
    let linked = root.parent().unwrap().join("linked");
    let path = linked.to_str().unwrap();
    git(&root, &["worktree", "add", "-b", "agent", path]).await;
    let mut p = checks::Project::on(rig, "[checks]\nok = 'true'").await;
    let trees = view(&p.rig).await.trees;
    let id = |kind| {
        let tree = trees.iter().find(|tree| tree.kind == kind).unwrap();
        tree.worktree_id.clone()
    };
    let (main, gone) = (id(WorktreeKind::Main), id(WorktreeKind::Discovered));
    p.rig.stop(true).await;
    let logs = p.rig.paths.data_dir.join("checks");
    let folder = |n: u64| logs.join(format!("run_{n:016x}"));
    let store = db(&p.rig).await;
    // The oldest run is open, with as many finished ones as are kept.
    let open = |tree: &WorktreeId, n| {
        let mut run = checks::record(&p.ws, tree, n);
        run.summary.state = CheckRunState::Running { position: 0 };
        run.summary.results[0].status = CheckStatus::Running;
        run
    };
    store.insert_run(&open(&main, 1)).await.unwrap();
    for n in 2..2 + CHECK_RUNS_KEPT_PER_WORKTREE as u64 {
        let unlink = checks::passed(&*store, &checks::record(&p.ws, &main, n)).await;
        assert!(unlink.is_empty(), "an open run isn't pruned");
    }
    store.insert_run(&open(&gone, 99)).await.unwrap();
    store
        .process_intent(&ProcessOwner::CheckRun {
            run: CheckRunId("run_0000000000000063".into()),
            worktree: gone.clone(),
            slot: 0,
        })
        .await
        .unwrap();
    drop(store);
    for n in [1, 2, 99] {
        std::fs::create_dir_all(folder(n)).unwrap();
    }
    std::fs::remove_dir_all(&linked).unwrap();
    p.reboot().await;
    // Runs before logs: ending run 1 pruned it, and the same start swept it.
    assert!(!folder(1).exists());
    assert!(folder(2).exists() && folder(99).exists());
    // Processes before runs.
    let run = checks::runs(&mut p.wire, &gone).await.remove(0);
    assert_eq!(checks::outcome(&run), Some(&RunOutcome::Interrupted));
    assert_eq!(run.cleanup, Some(Cleanup::Unverified));
    // Discovery, and each worktree's newest run on top of it.
    let trees = view(&p.rig).await.trees;
    let tree = |id| trees.iter().find(|tree| tree.worktree_id == id).unwrap();
    let missing = tree(gone);
    assert_eq!(missing.state, WorktreeState::Missing);
    assert_eq!(missing.checks.as_ref().unwrap().run_id, run.run_id);
    let newest = tree(main).checks.as_ref().unwrap();
    assert_eq!(newest.outcome, Some(RunOutcome::Passed));
    p.rig.stop(true).await;
}

/// The part of `req6_recovery_order` that needs no worktree or git operation.
#[tokio::test]
async fn req6_processes_then_runs_then_logs_then_discovery() {
    recovery_order().await;
}

/// Requirement 6: processes, operations, worktree intents, lock files, orphan logs, discovery.
///
/// Missing, from stage B: an interrupted operation, whose process row has to be
/// retired before its outcome is decided; a worktree intent of a crashed
/// creation; and the lock file that one of them left.
#[tokio::test]
#[ignore = "M2S1-07a"]
async fn req6_recovery_order() {
    recovery_order().await;
    unimplemented!("M2S1-07a: operations, worktree intents and lock files (stage B)")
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
