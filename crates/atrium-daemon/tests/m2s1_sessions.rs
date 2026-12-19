//! M2 stage 1 test stubs (contract `docs/contracts/m2-stage1.md`): Daemon: worktree threads.
//!
//! The orchestrator wrote these stubs; their bodies are M2S1-07a's, which
//! un-ignores each one as it implements it (contract §8).

mod common;
mod m2s1_git_support;
mod m2s1_support;

use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;

use atrium_agents::{GateDecision, PermissionPolicy, SessionConfig, ToolCheck};
use atrium_protocol::agent::{Provider, ToolKind};
use atrium_protocol::limits::{BLOCKS_STOP_ALL, MAX_NAME_CHARS};
use atrium_protocol::policy::*;
use atrium_protocol::thread::{Location, ThreadState, ThreadSummary};
use atrium_protocol::wire::{
    AgentLaunch, DaemonCommand as Cmd, ErrorCode as Code, LocationRequest, ServerMessage as Msg,
};
use atrium_protocol::workspace::*;
use common::{Rig, Wire, native};
use m2s1_support::checks::{agent, in_tree};
use m2s1_support::*;

/// What the session's real gate says about writing `path`.
async fn write(config: &SessionConfig, path: impl AsRef<Path>) -> &'static str {
    let path = path.as_ref().to_str().unwrap().to_owned();
    ask(
        config,
        ToolKind::Edit,
        ToolSubject::Paths {
            paths: vec![path],
            glob: None,
            recursive: false,
        },
    )
    .await
}

async fn ask(config: &SessionConfig, kind: ToolKind, subject: ToolSubject) -> &'static str {
    let check = ToolCheck {
        call_id: None,
        name: "Tool".into(),
        kind,
        title: None,
        input: serde_json::json!({}),
        subject,
        turn: 1,
    };
    match config.gate.check(&check).await {
        GateDecision::Allow => "allow",
        GateDecision::Ask { .. } => "ask",
        GateDecision::Deny { .. } => "deny",
    }
}

/// The main checkout and a linked worktree of one repository.
struct Trees {
    rig: Rig,
    wire: Wire,
    ws: WorkspaceSummary,
    main: WorktreeSummary,
    linked: WorktreeSummary,
}

async fn trees() -> Trees {
    trees_of(Rig::start().await).await
}

async fn trees_of(rig: Rig) -> Trees {
    let root = repo(&rig, "main").await;
    let linked = root.parent().unwrap().join("linked");
    let path = linked.to_str().unwrap();
    git(&root, &["worktree", "add", "-b", "agent", path]).await;
    let mut wire = rig.dev().await;
    let ws = add(&mut wire, &root).await;
    let (main, linked): (Vec<_>, Vec<_>) = view(&rig)
        .await
        .trees
        .into_iter()
        .partition(|tree| tree.kind == WorktreeKind::Main);
    Trees {
        rig,
        wire,
        ws,
        main: main.into_iter().next().unwrap(),
        linked: linked.into_iter().next().unwrap(),
    }
}

async fn threads(wire: &mut Wire) -> Vec<ThreadSummary> {
    serde_json::from_value(wire.ok(Cmd::ListThreads).await).unwrap()
}

/// Requirement 4: cwd and `folder`/`git_dirs`/`workspace_id`.
#[tokio::test]
async fn req4_worktree_thread_cwd_and_gate_fields() {
    let mut t = trees().await;
    // Allowed by a rule of this workspace, and of no other.
    let rule = |workspace_id: WorkspaceId, word: &str| Cmd::CreateRule {
        rule: RuleDraft {
            scope: RuleScope::Workspace { workspace_id },
            tool_kind: ToolKind::Execute,
            tool_name: None,
            matcher: RuleMatcher::CommandExact {
                argv: vec!["touch".into(), word.into()],
            },
            path_scope: None,
            decision: RuleDecision::Allow,
        },
    };
    let other = repo(&t.rig, "other").await;
    let other = add(&mut t.wire, &other).await;
    t.wire
        .ok(rule(t.ws.workspace_id.clone(), "/tmp/ours"))
        .await;
    t.wire.ok(rule(other.workspace_id, "/tmp/theirs")).await;
    let home = t.rig.home.canonicalize().unwrap();
    for tree in [&t.main, &t.linked] {
        let started = t.wire.ok(in_tree(Preset::Normal, &tree.worktree_id)).await;
        let started: ThreadSummary = serde_json::from_value(started).unwrap();
        assert_eq!(
            started.location,
            Location::Worktree {
                workspace_id: t.ws.workspace_id.clone(),
                worktree_id: tree.worktree_id.clone(),
            }
        );
        let script = t.rig.script().await;
        let (config, folder) = (&script.config, PathBuf::from(&tree.path));
        assert_eq!(config.cwd, folder);
        // `folder`, and that relative paths start there.
        assert_eq!(write(config, "src/a.rs").await, "allow");
        assert_eq!(write(config, folder.join("a.rs")).await, "allow");
        assert_eq!(write(config, "../a.rs").await, "ask");
        assert_eq!(write(config, home.join("a.rs")).await, "ask");
        assert_eq!(write(config, folder.join(".git")).await, "ask");
        // `workspace_id`.
        for (word, verdict) in [("ours", "allow"), ("theirs", "ask")] {
            let subject = ToolSubject::Command {
                line: format!("touch /tmp/{word}"),
                cwd: None,
            };
            assert_eq!(ask(config, ToolKind::Execute, subject).await, verdict);
        }
    }
    // Each thread is listed under its worktree.
    let listed = view(&t.rig).await.trees;
    for tree in [&t.main, &t.linked] {
        let now = listed.iter().find(|w| w.worktree_id == tree.worktree_id);
        assert_eq!(now.unwrap().threads.len(), 1);
    }
    t.rig.stop(true).await;
}

/// Requirement 4: `git_dirs` when their names don't give them away.
#[tokio::test]
async fn req4_git_dirs_protect_a_separate_git_directory() {
    let mut rig = Rig::start().await;
    let root = repo(&rig, "main").await;
    git(&root, &["init", "--separate-git-dir", "meta"]).await;
    let mut wire = rig.dev().await;
    add(&mut wire, &root).await;
    let tree = view(&rig).await.trees.remove(0).worktree_id;
    wire.ok(in_tree(Preset::Normal, &tree)).await;
    let script = rig.script().await;
    assert_eq!(write(&script.config, root.join("metal")).await, "allow");
    assert_eq!(write(&script.config, root.join("meta/config")).await, "ask");
    drop(script);
    rig.stop(true).await;
}

/// Requirement 4.
#[tokio::test]
async fn req4_permission_policy_ask_for_careful_normal_trusted() {
    let mut t = trees().await;
    for (preset, policy) in [
        (Preset::Careful, PermissionPolicy::Ask),
        (Preset::Normal, PermissionPolicy::Ask),
        (Preset::Trusted, PermissionPolicy::Ask),
        (Preset::FullAccess, PermissionPolicy::FullAccess),
    ] {
        t.wire.ok(in_tree(preset, &t.linked.worktree_id)).await;
        let script = t.rig.script().await;
        assert_eq!(script.config.permissions, policy, "{preset:?}");
        // The preset reaches the gate too.
        let expected = if preset == Preset::Careful {
            "ask"
        } else {
            "allow"
        };
        assert_eq!(write(&script.config, "a.rs").await, expected, "{preset:?}");
    }
    // Home threads stay as they were.
    t.wire.start_thread(native(), None).await;
    let script = t.rig.script().await;
    assert_eq!(script.config.permissions, PermissionPolicy::ReadOnly);
    // The daemon follows the links of its home: `/tmp` is one on macOS.
    assert_eq!(script.config.cwd, t.rig.home.canonicalize().unwrap());
    drop(script);
    t.rig.stop(true).await;
}

/// S1.
#[tokio::test]
async fn workspace_threads_refuse_home_preset() {
    let mut t = trees().await;
    for location in [
        LocationRequest::Existing {
            worktree_id: t.main.worktree_id.clone(),
        },
        // Refused before a worktree is created for it.
        LocationRequest::NewWorktree {
            workspace_id: t.ws.workspace_id.clone(),
            root_id: t.main.root_id.clone(),
            name: "new".into(),
            base: None,
        },
    ] {
        let start = Cmd::StartThread {
            agent: agent(Preset::Home),
            message: None,
            location,
        };
        assert_eq!(t.wire.refused(start).await, Code::Invalid);
    }
    assert!(threads(&mut t.wire).await.is_empty());
    assert_eq!(view(&t.rig).await.trees.len(), 2);
    t.rig.stop(true).await;
}

/// §3.4 `StartThread`: every error of a thread in an existing worktree. None
/// leaves a thread behind.
#[tokio::test]
async fn start_in_an_existing_worktree_errors() {
    let mut t = trees().await;
    let tree = t.linked.worktree_id.clone();
    let normal = |id: &str| in_tree(Preset::Normal, &WorktreeId(id.into()));
    assert_eq!(t.wire.refused(normal("wt_/")).await, Code::Invalid);
    assert_eq!(
        t.wire.refused(normal("wt_0000000000000001")).await,
        Code::UnknownTarget
    );
    let codex = Cmd::StartThread {
        agent: AgentLaunch::Native {
            provider: Provider::Codex,
            model: None,
            effort: None,
            preset: Preset::Normal,
        },
        message: None,
        location: LocationRequest::Existing {
            worktree_id: tree.clone(),
        },
    };
    assert_eq!(t.wire.refused(codex).await, Code::Invalid);

    t.rig.free_bytes.store(0, Ordering::Relaxed);
    // A write notices the full volume; the setting itself doesn't matter.
    let notice = Cmd::UpdateWorkspace {
        workspace_id: t.ws.workspace_id.clone(),
        name: Some("x".repeat(MAX_NAME_CHARS)),
        settings: None,
    };
    assert_eq!(t.wire.refused(notice).await, Code::StorageReadOnly);
    assert_eq!(t.wire.refused(normal(&tree.0)).await, Code::StorageReadOnly);
    t.rig.free_bytes.store(u64::MAX, Ordering::Relaxed);
    assert!(threads(&mut t.wire).await.is_empty());

    // The worktree is gone, and then too many cleanups are unverified.
    t.rig.stop(true).await;
    std::fs::remove_dir_all(&t.linked.path).unwrap();
    t.rig.boot(|_| {}).await;
    t.wire = t.rig.dev().await;
    assert_eq!(t.wire.refused(normal(&tree.0)).await, Code::Precondition);
    t.rig.stop(true).await;
    let store = db(&t.rig).await;
    for n in 0..BLOCKS_STOP_ALL {
        let block = Block {
            block_id: BlockId(format!("blk_{n:016x}")),
            resource: BlockedResource::Path {
                path: format!("/nowhere/{n}"),
            },
            kind: BlockKind::CleanupUnverified {
                message: "unverified".into(),
            },
            since_ms: 1,
        };
        store.add_block(&block).await.unwrap();
    }
    drop(store);
    t.rig.boot(|_| {}).await;
    t.wire = t.rig.dev().await;
    let main = t.main.worktree_id.0.clone();
    assert_eq!(t.wire.refused(normal(&main)).await, Code::Blocked);
    assert!(threads(&mut t.wire).await.is_empty());
    t.rig.stop(true).await;
}

/// A daemon that waits for its sessions to stop starts no other.
#[tokio::test]
async fn start_in_a_worktree_while_draining_is_busy() {
    let mut t = trees().await;
    let start = in_tree(Preset::Normal, &t.main.worktree_id);
    t.wire.ok(start.clone()).await;
    let mut script = t.rig.script().await;
    script.started("native").await;
    script.turn(1).await;
    let id = threads(&mut t.wire).await.remove(0).thread_id;
    t.wire
        .thread_when(&id, |t| t.state == ThreadState::Running)
        .await;
    t.rig.daemon.as_ref().unwrap().stop(false);
    assert_eq!(t.wire.refused(start).await, Code::Busy);
    assert_eq!(threads(&mut t.wire).await.len(), 1);
    drop(script);
    t.rig.stop(true).await;
}

/// A resumed thread goes back to its worktree, also in another daemon, with
/// the same gate.
#[tokio::test]
async fn a_resumed_thread_runs_in_its_worktree() {
    let mut t = trees().await;
    let started = t
        .wire
        .ok(in_tree(Preset::Normal, &t.linked.worktree_id))
        .await;
    let started: ThreadSummary = serde_json::from_value(started).unwrap();
    let mut script = t.rig.script().await;
    script.started("native").await;
    let id = started.thread_id.clone();
    t.wire
        .thread_when(&id, |t| t.native_session_id.is_some())
        .await;
    drop(script);
    t.rig.stop(true).await;
    t.rig.boot(|_| {}).await;
    t.wire = t.rig.dev().await;
    assert_eq!(t.wire.thread(&id).await.location, started.location);
    let resume = Cmd::ResumeThread {
        thread_id: id.clone(),
    };
    t.wire.ok(resume.clone()).await;
    let script = t.rig.script().await;
    assert_eq!(script.config.resume.as_deref(), Some("native"));
    assert_eq!(script.config.cwd, Path::new(&t.linked.path));
    assert_eq!(script.config.permissions, PermissionPolicy::Ask);
    assert_eq!(write(&script.config, "a.rs").await, "allow");
    assert_eq!(write(&script.config, "../a.rs").await, "ask");

    // Gone with the next start: the thread stays, and can't run.
    drop(script);
    t.rig.stop(true).await;
    std::fs::remove_dir_all(&t.linked.path).unwrap();
    t.rig.boot(|_| {}).await;
    t.wire = t.rig.dev().await;
    assert_eq!(t.wire.refused(resume).await, Code::Precondition);
    t.wire.thread(&id).await;
    t.rig.stop(true).await;
}

/// S1: a folder that isn't the registered worktree any more gets no session:
/// its gate would guard another repository.
#[tokio::test]
async fn a_replaced_worktree_starts_no_session() {
    let mut t = trees().await;
    std::fs::remove_dir_all(&t.linked.path).unwrap();
    let replaced = repo(&t.rig, "linked").await;
    assert_eq!(replaced, Path::new(&t.linked.path));
    let started = t
        .wire
        .ok(in_tree(Preset::Normal, &t.linked.worktree_id))
        .await;
    let started: ThreadSummary = serde_json::from_value(started).unwrap();
    let failed = t
        .wire
        .thread_when(&started.thread_id, |t| t.state != ThreadState::Starting)
        .await;
    assert!(
        matches!(&failed.state, ThreadState::Failed { message } if message.contains("repository")),
        "{failed:?}"
    );
    assert!(t.rig.scripts.try_recv().is_err());
    t.rig.stop(true).await;
}

/// S13: a live session keeps its workspace.
#[tokio::test]
async fn a_live_session_refuses_the_removal_of_its_workspace() {
    let mut t = trees().await;
    t.wire
        .ok(in_tree(Preset::Normal, &t.linked.worktree_id))
        .await;
    let mut script = t.rig.script().await;
    let remove = Cmd::RemoveWorkspace {
        workspace_id: t.ws.workspace_id.clone(),
    };
    assert_eq!(t.wire.refused(remove.clone()).await, Code::Busy);
    script.started("native").await;
    script.ended(Some(0)).await;
    let id = threads(&mut t.wire).await.remove(0).thread_id;
    t.wire
        .thread_when(&id, |t| t.state == ThreadState::Ended)
        .await;
    // The thread says so a moment before its session is gone.
    common::soon(async {
        while let Err((code, _)) = t.wire.command(remove.clone()).await {
            assert_eq!(code, Code::Busy);
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    })
    .await;
    let resume = Cmd::ResumeThread { thread_id: id };
    // Its threads went with it.
    assert_eq!(t.wire.refused(resume).await, Code::UnknownThread);
    t.rig.stop(true).await;
}

/// §3.4 `LocationRequest::NewWorktree`.
#[tokio::test]
async fn start_thread_in_new_worktree() {
    let mut t = trees_of(m2s1_git_support::private_rig().await).await;
    let start = |name: &str, base: Option<&str>| Cmd::StartThread {
        agent: agent(Preset::Normal),
        message: Some("go".into()),
        location: LocationRequest::NewWorktree {
            workspace_id: t.ws.workspace_id.clone(),
            root_id: t.main.root_id.clone(),
            name: name.into(),
            base: base.map(str::to_owned),
        },
    };
    let mut feed = t.rig.dev().await;
    snapshot(&mut feed).await;
    let started = t.wire.ok(start("feature", None)).await;
    let started: ThreadSummary = serde_json::from_value(started).unwrap();
    let Location::Worktree {
        workspace_id,
        worktree_id,
    } = started.location
    else {
        panic!("{started:?}");
    };
    assert_eq!(workspace_id, t.ws.workspace_id);
    // The session starts once its worktree is there, not before.
    let script = t.rig.script().await;
    let tree = common::soon(async {
        loop {
            if let Msg::WorktreeUpdated { worktree } = feed.next().await
                && worktree.worktree_id == worktree_id
                && worktree.state == WorktreeState::Ready
            {
                return worktree;
            }
        }
    })
    .await;
    assert_eq!(tree.kind, WorktreeKind::Owned);
    assert_eq!(script.config.cwd, Path::new(&tree.path));
    assert!(Path::new(&tree.path).join(".git").is_file());
    assert_eq!(write(&script.config, "a.rs").await, "allow");
    assert_eq!(write(&script.config, "../a.rs").await, "ask");

    // Refused, or failed later: in both cases no session runs anywhere else.
    let before = threads(&mut t.wire).await.len();
    assert_eq!(t.wire.refused(start("", None)).await, Code::Invalid);
    assert_eq!(threads(&mut t.wire).await.len(), before);
    if let Ok(started) = t.wire.command(start("other", Some("no-such-base"))).await {
        let started: ThreadSummary = serde_json::from_value(started).unwrap();
        let failed = t
            .wire
            .thread_when(&started.thread_id, |t| t.state != ThreadState::Starting)
            .await;
        assert!(matches!(failed.state, ThreadState::Failed { .. }));
    }
    assert!(t.rig.scripts.try_recv().is_err());
    drop(script);
    t.rig.stop(true).await;
}
