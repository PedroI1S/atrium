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
/// Writes `recorded` once it was asked to `look` and the row of every process
/// names the program that the process runs then: from there on a crash is one
/// that recovery can clean up after.
async fn daemon_to_kill(folder: &std::path::Path) {
    let mut options =
        atrium_daemon::Options::new(common::paths(folder), folder.join("home").to_path_buf());
    options.unit_paths_runner = None;
    options.xdg_config_home = None;
    options.dev_socket = true;
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    options.store_wrapper = Some(std::sync::Arc::new(move |store| {
        tx.send(store.workspaces()).unwrap();
        store
    }));
    let _daemon = atrium_daemon::Daemon::start(options).await.unwrap();
    let store = rx.recv().await.unwrap();
    let recorded = |row: &atrium_core::ProcessRecord| {
        let row = row.identity.as_ref();
        row.is_some_and(|row| {
            let now = atrium_host::supervise::identify(row.pid);
            matches!(now, Ok(Some(now)) if now == *row)
        })
    };
    // As long as its parent has patience for: it is killed.
    for _ in 0..12_000 {
        let rows = store.processes().await.unwrap();
        if folder.join("look").exists() && !rows.is_empty() && rows.iter().all(recorded) {
            std::fs::write(folder.join("recorded"), "").unwrap();
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
}

/// A daemon in a process of its own, which runs `test` again.
async fn daemon_in_a_child(test: &str) -> (Rig, tokio::process::Child) {
    let rig = Rig::in_folder(common::folder());
    let child = tokio::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", test])
        .env(DAEMON_TO_KILL, rig.folder.path())
        // What a killed daemon leaves there goes with the test's folder: the
        // commit has a file of its paths (`atrium-git`, `commit.rs`).
        .env("TMPDIR", rig.folder.path())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    checks::step("the daemon's socket");
    common::listening(&rig.paths.socket).await;
    (rig, child)
}

const DAEMON_TO_KILL: &str = "ATRIUM_TEST_DAEMON_TO_KILL";

/// SIGKILL, once the rows of its processes are complete. `pid` is one of those
/// processes, or a child of one, and outlives the daemon.
async fn kill_daemon(rig: &Rig, mut child: tokio::process::Child, pid: u32) {
    let folder = rig.folder.path();
    std::fs::write(folder.join("look"), "").unwrap();
    checks::wait("the rows of the running processes", || {
        folder.join("recorded").exists()
    })
    .await;
    checks::step("the killed daemon's end");
    soon(child.kill()).await.unwrap();
    assert!(
        atrium_host::supervise::identify(pid).unwrap().is_some(),
        "the process outlived its daemon"
    );
}

/// SIGKILL while a check runs: the check outlives the daemon, and the next
/// start ends it and says so.
async fn killed_during_a_check(test: &str) {
    use atrium_protocol::checks::*;
    use atrium_protocol::thread::Cleanup;
    use checks::*;
    let (rig, child) = daemon_in_a_child(test).await;
    step("a workspace with a trusted configuration");
    let mut p = Project::on(
        rig,
        &format!(
            "[checks]\nslow = 'echo $$ > $HOME/part; mv $HOME/part $HOME/pid; {}'\nlast = 'true'",
            waits("go")
        ),
    )
    .await;
    step("two accepted runs");
    let running = p.run(None).await.run_id;
    let queued = p.run(None).await.run_id;
    wait("the check's pid", || home("pid").exists()).await;
    let pid = std::fs::read_to_string(home("pid")).unwrap();
    let pid = pid.trim().parse().unwrap();
    kill_daemon(&p.rig, child, pid).await;
    step("the next daemon");
    p.reboot().await;
    let gone = || matches!(atrium_host::supervise::identify(pid), Ok(None));
    wait("the orphaned check's end", gone).await;
    step("the runs after the restart");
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

/// SIGKILL while a commit's hook runs. The next start ends git and the hook,
/// never says that the commit is clean, and blocks what git left locked.
async fn killed_during_a_commit(test: &str) {
    use atrium_protocol::git::*;
    use checks::step;
    use m2s1_git_support::*;
    let (mut rig, child) = daemon_in_a_child(test).await;
    let root = repo(&rig, "main").await;
    let before = head(&root).await;
    let mut c = rig.dev().await;
    add(&mut c, &root).await;
    let tree = view(&rig).await.trees.remove(0).worktree_id;
    let gate = Gate::hook(&rig, &root, "pre-commit");
    std::fs::write(root.join("a"), "a\n").unwrap();
    let op = start(&mut c, commit_cmd(&tree, &["a"], Some(&before))).await;
    step("the commit's hook");
    let hook = gate.started().await;
    kill_daemon(&rig, child, hook).await;
    step("the next daemon");
    rig.boot(|_| {}).await;
    let gone = || matches!(atrium_host::supervise::identify(hook), Ok(None));
    checks::wait("the orphaned hook's end", gone).await;
    assert_eq!(head(&root).await, before);
    let snap = view(&rig).await;
    let ended = snap.ops.iter().find(|known| known.op_id == op.op_id);
    assert_eq!(
        ended.unwrap().state,
        GitOpState::Finished {
            outcome: GitOpOutcome::Interrupted { cleaned: false }
        }
    );
    // Its cleanup is verified: all that is left is what git had locked.
    for block in &snap.blocks {
        let BlockKind::LockFile { path } = &block.kind else {
            panic!("{block:?}");
        };
        std::fs::remove_file(path).unwrap();
    }
    let mut c = rig.dev().await;
    c.ok(Cmd::RefreshWorktree {
        worktree_id: tree.clone(),
    })
    .await;
    gate.go();
    let mut w = Watch::new(&rig).await;
    assert!(w.blocks.is_empty());
    let outcome = run(&mut c, &mut w, commit_cmd(&tree, &["a"], Some(&before))).await;
    assert!(
        matches!(outcome, GitOpOutcome::Committed { .. }),
        "{outcome:?}"
    );
    rig.stop(true).await;
    assert!(db(&rig).await.processes().await.unwrap().is_empty());
}

/// S13, the part of `s13_killed_during_check_commit_and_terminal` that needs
/// only checks.
#[tokio::test]
async fn s13_killed_during_a_check() {
    const TEST: &str = "s13_killed_during_a_check";
    if let Some(folder) = std::env::var_os(DAEMON_TO_KILL) {
        return daemon_to_kill(folder.as_ref()).await;
    }
    if checks::isolated(TEST).await {
        killed_during_a_check(TEST).await;
    }
}

/// S13. No daemon opens a terminal before M2S1-07b, so that part has the row
/// that one leaves, with a real session behind it.
#[tokio::test]
async fn s13_killed_during_check_commit_and_terminal() {
    const TEST: &str = "s13_killed_during_check_commit_and_terminal";
    if let Some(folder) = std::env::var_os(DAEMON_TO_KILL) {
        return daemon_to_kill(folder.as_ref()).await;
    }
    if std::env::var_os(TERMINAL_READY).is_some() {
        return terminal_recovery(TEST).await;
    }
    if checks::isolated(TEST).await {
        killed_during_a_check(TEST).await;
        killed_during_a_commit(TEST).await;
        terminal_recovery(TEST).await;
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

/// Requirement 6: the process, then the run that takes its cleanup from it,
/// then the logs, whose row that end pruned, and last discovery, which the
/// runs' worktree comes out of. With `tools`, whose git says at each call
/// whether those logs are still there, also what stage B recovers in between.
async fn recovery_order(tools: Option<&m2s1_git_support::Tools>) {
    use atrium_core::{WorktreeOp, WorktreeRecord};
    use atrium_protocol::checks::*;
    use atrium_protocol::git::*;
    use atrium_protocol::limits::CHECK_RUNS_KEPT_PER_WORKTREE;
    use atrium_protocol::thread::Cleanup;
    let mut rig = Rig::in_folder(m2s1_git_support::private_folder());
    rig.boot(|_| {}).await;
    let other = repo(&rig, "other").await;
    let other = add(&mut rig.dev().await, &other).await;
    let root = repo(&rig, "main").await;
    let linked = root.parent().unwrap().join("linked");
    let path = linked.to_str().unwrap();
    git(&root, &["worktree", "add", "-b", "agent", path]).await;
    let mut p = checks::Project::on(rig, "[checks]\nok = 'true'").await;
    let trees = view(&p.rig).await.trees;
    let id = |kind| {
        let mut trees = trees.iter();
        let tree = trees.find(|tree| tree.kind == kind && tree.workspace_id == p.ws.workspace_id);
        tree.unwrap().worktree_id.clone()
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
    let op_id = GitOpId("op_0000000000000001".into());
    let lock = root.join(".git/index.lock");
    if tools.is_some() {
        // An operation that a crash ended, and the lock file of its git.
        let op = GitOpSummary {
            op_id: op_id.clone(),
            worktree_id: main.clone(),
            kind: GitOpKind::Commit,
            state: GitOpState::Running,
            started_at_ms: 1,
            finished_at_ms: None,
        };
        store.put_git_op(&op).await.unwrap();
        let owner = ProcessOwner::Git {
            op: Some(op_id.clone()),
            root: Some(p.ws.roots[0].root_id.clone()),
            worktree: Some(main.clone()),
            path: root.clone(),
        };
        store.process_intent(&owner).await.unwrap();
        std::fs::write(&lock, "").unwrap();
        // A creation that a crash ended in each repository, before git ran.
        let records = store.worktrees().await.unwrap();
        for (n, ws) in [&p.ws, &other].into_iter().enumerate() {
            let root = &ws.roots[0];
            let mut records = records.iter();
            let of = records.find(|t| t.root_id == root.root_id).unwrap();
            let base_commit = git(&of.path, &["rev-parse", "HEAD"]).await;
            let creating = WorktreeRecord {
                worktree_id: WorktreeId(format!("wt_{n:016x}")),
                path: std::path::Path::new(&root.path).with_file_name(format!("new-{n}")),
                kind: WorktreeKind::Owned,
                branch: Some("atrium/new".into()),
                leaf: None,
                state: WorktreeState::Creating,
                op: Some(WorktreeOp::Create {
                    branch: "atrium/new".into(),
                    branch_created: false,
                    base_commit,
                }),
                ..of.clone()
            };
            store.put_worktree(&creating).await.unwrap();
        }
    }
    drop(store);
    for n in [1, 2, 99] {
        std::fs::create_dir_all(folder(n)).unwrap();
    }
    std::fs::remove_dir_all(&linked).unwrap();
    if let Some(tools) = tools {
        std::fs::write(tools.path("watch"), folder(1).to_str().unwrap()).unwrap();
    }
    p.reboot().await;
    if let Some(tools) = tools {
        let seen = std::fs::read_to_string(tools.path("seen")).unwrap();
        std::fs::remove_file(tools.path("watch")).unwrap();
        // The creation in `other` was taken back before the logs went, and
        // discovery, which is all that runs git later, came after it.
        let seen: Vec<&str> = seen.lines().collect();
        let swept = seen.iter().position(|seen| *seen == "gone").unwrap();
        assert!(swept > 0, "{seen:?}");
        assert!(seen[swept..].iter().all(|seen| *seen == "gone"));
        assert!(seen[..swept].iter().all(|seen| *seen == "left"));
    }
    // Runs before logs: ending run 1 pruned it, and the same start swept it.
    assert!(!folder(1).exists());
    assert!(folder(2).exists() && folder(99).exists());
    // Processes before runs.
    let run = checks::runs(&mut p.wire, &gone).await.remove(0);
    assert_eq!(checks::outcome(&run), Some(&RunOutcome::Interrupted));
    assert_eq!(run.cleanup, Some(Cleanup::Unverified));
    // Discovery, and each worktree's newest run on top of it.
    let snap = view(&p.rig).await;
    let trees = &snap.trees;
    let tree = |id| trees.iter().find(|tree| tree.worktree_id == id).unwrap();
    let missing = tree(gone);
    assert_eq!(missing.state, WorktreeState::Missing);
    assert_eq!(missing.checks.as_ref().unwrap().run_id, run.run_id);
    let newest = tree(main.clone()).checks.as_ref().unwrap();
    assert_eq!(newest.outcome, Some(RunOutcome::Passed));
    if tools.is_some() {
        let op = snap.ops.iter().find(|op| op.op_id == op_id).unwrap();
        let outcome = GitOpOutcome::Interrupted { cleaned: false };
        assert_eq!(op.state, GitOpState::Finished { outcome });
        let failed = |n: usize| {
            let tree = tree(WorktreeId(format!("wt_{n:016x}")));
            let WorktreeState::Failed { message } = &tree.state else {
                panic!("{tree:?}");
            };
            message.clone()
        };
        // Processes before intents: nobody knows what the operation's git
        // still does in `main`, so nothing is cleaned up there.
        assert!(failed(0).contains("not cleaned up"), "{}", failed(0));
        assert!(!failed(1).contains("not cleaned up"), "{}", failed(1));
        // Operations before lock files: one of no operation blocks nothing.
        let locked = |block: &Block| {
            matches!(&block.kind, BlockKind::LockFile { path } if *path == lock.display().to_string())
                && block.resource
                    == BlockedResource::Worktree {
                        worktree_id: main.clone(),
                    }
        };
        assert!(snap.blocks.iter().any(locked), "{:?}", snap.blocks);
        assert!(lock.exists());
    }
    p.rig.stop(true).await;
}

/// The part of `req6_recovery_order` that needs no worktree or git operation.
#[tokio::test]
async fn req6_processes_then_runs_then_logs_then_discovery() {
    recovery_order(None).await;
}

/// Requirement 6: processes, operations, worktree intents, lock files, orphan logs, discovery.
#[tokio::test]
async fn req6_recovery_order() {
    const SAY: &str = "dir=\"${0%/bin/git}\"\n\
        if test -e \"$dir/watch\"; then\n\
        if test -e \"$(cat \"$dir/watch\")\"; then echo left; else echo gone; fi >> \"$dir/seen\"\n\
        fi";
    let tools = m2s1_git_support::isolated("req6_recovery_order", SAY, "exit 1").await;
    if let Some(tools) = &tools {
        recovery_order(Some(tools)).await;
    }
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

const TERMINAL_READY: &str = "ATRIUM_TEST_TERMINAL_READY";

#[tokio::test]
async fn terminal_recovery_ends_the_other_process_group_too() {
    terminal_recovery("terminal_recovery_ends_the_other_process_group_too").await;
}

/// `test` calls this first when [`TERMINAL_READY`] is set: it is the terminal.
async fn terminal_recovery(test: &str) {
    use atrium_host::supervise::identify;
    use atrium_protocol::terminal::TerminalId;
    use std::process::Stdio;
    use tokio::io::AsyncWriteExt;
    if let Some(ready) = std::env::var_os(TERMINAL_READY) {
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
        .args(["--exact", test])
        .env_clear()
        .env("HOME", &rig.home)
        .env(TERMINAL_READY, &ready)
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

#[tokio::test]
async fn acknowledging_a_failed_lock_scan_closes_the_recovered_intent() {
    use std::sync::atomic::Ordering;
    let mut rig = Rig::start().await;
    let root = repo(&rig, "main").await;
    add(&mut rig.dev().await, &root).await;
    rig.stop(true).await;
    let store = db(&rig).await;
    let mut tree = store.worktrees().await.unwrap().remove(0);
    tree.kind = WorktreeKind::Owned;
    tree.worktree_id = WorktreeId("wt_3333333333333333".into());
    tree.path = rig.home.join("missing");
    tree.state = WorktreeState::Creating;
    tree.branch = Some("topic".into());
    tree.op = Some(atrium_core::WorktreeOp::Create {
        branch: "topic".into(),
        branch_created: false,
        base_commit: "a".repeat(40),
    });
    store.put_worktree(&tree).await.unwrap();
    drop(store);
    std::fs::rename(&root, rig.home.join("away")).unwrap();
    rig.free_bytes.store(0, Ordering::Relaxed);
    rig.boot(|_| {}).await;
    let blocks = view(&rig).await.blocks;
    assert_eq!(blocks.len(), 1);
    assert!(matches!(
        blocks[0].kind,
        BlockKind::CleanupUnverified { .. }
    ));
    rig.free_bytes.store(u64::MAX, Ordering::Relaxed);
    rig.dev().await.ok(ack(&blocks[0])).await;
    rig.stop(true).await;
    rig.boot(|_| {}).await;
    let after = view(&rig).await;
    assert!(after.blocks.is_empty(), "{:?}", after.blocks);
    assert!(
        after.trees.iter().any(|t| t.worktree_id == tree.worktree_id
            && matches!(t.state, WorktreeState::Failed { .. }))
    );
    rig.stop(true).await;

    // A removal that got as far as deleting the folder also keeps its
    // record if the scan finds a lock, but no longer has an open intent.
    std::fs::rename(rig.home.join("away"), &root).unwrap();
    std::fs::write(root.join(".git/refs/heads/topic.lock"), "").unwrap();
    tree.state = WorktreeState::Removing;
    tree.op = Some(atrium_core::WorktreeOp::Remove {
        discard_changes: true,
        branch: BranchDeletion::Keep,
        branch_tip: None,
    });
    db(&rig).await.put_worktree(&tree).await.unwrap();
    rig.boot(|_| {}).await;
    let after = view(&rig).await;
    assert_eq!(after.blocks.len(), 1);
    assert!(after.trees.iter().any(|t| t.worktree_id == tree.worktree_id
        && matches!(&t.state, WorktreeState::Failed {message} if message.contains("safety block"))));
    rig.stop(true).await;
    assert!(
        db(&rig)
            .await
            .worktrees()
            .await
            .unwrap()
            .iter()
            .all(|t| t.op.is_none())
    );
}

#[tokio::test]
async fn refresh_lifts_missing_locks_before_refusing_a_busy_tree() {
    let mut rig = Rig::start().await;
    let root = repo(&rig, "main").await;
    let ws = add(&mut rig.dev().await, &root).await;
    let worktree_id = view(&rig).await.trees.remove(0).worktree_id;
    rig.stop(true).await;
    let store = db(&rig).await;
    for (i, resource) in [
        BlockedResource::Root {
            root_id: ws.roots[0].root_id.clone(),
        },
        BlockedResource::Worktree {
            worktree_id: worktree_id.clone(),
        },
    ]
    .into_iter()
    .enumerate()
    {
        store
            .add_block(&Block {
                block_id: BlockId(format!("blk_{i:016x}")),
                resource,
                kind: BlockKind::LockFile {
                    path: root.join(".git/index.lock").display().to_string(),
                },
                since_ms: 1,
            })
            .await
            .unwrap();
    }
    drop(store);
    let store = boot_with_store(&mut rig).await;
    let mut t = store.worktrees().await.unwrap().remove(0);
    let op = atrium_core::WorktreeOp::Remove {
        discard_changes: false,
        branch: BranchDeletion::Keep,
        branch_tip: None,
    };
    t.op = Some(op);
    store.put_worktree(&t).await.unwrap();
    std::fs::remove_dir_all(&root).unwrap();
    let mut c = rig.dev().await;
    assert_eq!(
        c.refused(Cmd::RefreshWorktree { worktree_id }).await,
        Code::Busy
    );
    assert!(view(&rig).await.blocks.is_empty());
    t.op = None;
    store.put_worktree(&t).await.unwrap();
    c.ok(Cmd::RemoveWorkspace {
        workspace_id: ws.workspace_id,
    })
    .await;
    drop(store);
    rig.stop(true).await;
}
