//! M2 stage 1 test stubs (contract `docs/contracts/m2-stage1.md`): Daemon: workspaces, roots, config trust, SubscribeWorkspaces.
//!
//! The orchestrator wrote these stubs; their bodies are M2S1-07a's, which
//! un-ignores each one as it implements it (contract §8).

mod common;
mod m2s1_support;

use atrium_protocol::limits::*;
use atrium_protocol::policy::Preset;
use atrium_protocol::thread::{ThreadState, ThreadSummary};
use atrium_protocol::wire::{DaemonCommand as Cmd, ErrorCode as Code, ServerMessage as Msg};
use atrium_protocol::workspace::*;
use common::Rig;
use m2s1_support::*;
use std::fs;
use std::os::unix::fs::{PermissionsExt, symlink};

/// Requirement 1: absolute, canonical, a main worktree, git >= 2.39, not `/`, `~` or Atrium's folders, not already in a live workspace.
#[tokio::test]
async fn req1_root_validation() {
    let mut rig = Rig::start().await;
    let mut c = rig.dev().await;
    let root = repo(&rig, "main").await;
    let alias = rig.home.join("alias");
    symlink(&root, &alias).unwrap();
    let linked = rig.home.join("linked");
    git(
        &root,
        &["worktree", "add", "-b", "feature", linked.to_str().unwrap()],
    )
    .await;
    fs::create_dir(root.join("sub")).unwrap();
    let private = repo(&rig, "../data/private").await;
    let runtime = repo(&rig, "../run/private").await;
    #[cfg(target_os = "macos")]
    let slots = repo(&rig, "Library/Caches/Atrium/atrium/private").await;
    #[cfg(not(target_os = "macos"))]
    let slots = repo(&rig, ".cache/atrium/private").await;
    let home = repo(&rig, "").await;
    for bad in [
        "/".into(),
        ".".into(),
        alias,
        root.join("sub"),
        private,
        runtime,
        slots,
        home,
        linked.canonicalize().unwrap(),
        root.join("sub/.."),
    ] {
        assert_eq!(c.refused(add_cmd(&bad)).await, Code::Invalid, "{bad:?}");
    }
    assert_eq!(
        c.refused(Cmd::AddWorkspace {
            name: None,
            roots: vec![root.display().to_string(); 2]
        })
        .await,
        Code::Invalid
    );
    assert!(view(&rig).await.workspaces.is_empty());
    let ws = add(&mut c, &root).await;
    assert_eq!(ws.name, "main");
    assert_eq!(ws.settings, WorkspaceSettings::default());
    assert_eq!(c.refused(add_cmd(&root)).await, Code::Precondition);
    // A second main checkout with a gitfile pointing at the same
    // separate git directory passes both the path and main-tree checks.
    let first = repo(&rig, "separate").await;
    let admin = rig.home.join("admin");
    fs::rename(first.join(".git"), &admin).unwrap();
    let second = rig.home.join("second");
    fs::create_dir(&second).unwrap();
    for checkout in [&first, &second] {
        fs::write(
            checkout.join(".git"),
            format!("gitdir: {}\n", admin.display()),
        )
        .unwrap();
    }
    add(&mut c, &first).await;
    assert_eq!(
        c.refused(add_cmd(&second.canonicalize().unwrap())).await,
        Code::Precondition
    );
    assert_eq!(
        c.refused(Cmd::AddRoot {
            workspace_id: ws.workspace_id,
            path: root.display().to_string()
        })
        .await,
        Code::Precondition
    );
    rig.stop(true).await;
}

#[tokio::test]
async fn workspace_and_root_caps_refuse_the_next_registration() {
    let mut rig = Rig::start().await;
    let mut c = rig.dev().await;
    let first = add(&mut c, &repo(&rig, "first").await).await;
    for i in 1..MAX_WORKSPACES {
        add(&mut c, &repo(&rig, &format!("ws{i}")).await).await;
    }
    let extra = repo(&rig, "extra").await;
    assert_eq!(c.refused(add_cmd(&extra)).await, Code::LimitReached);
    let root = |path: &std::path::Path| Cmd::AddRoot {
        workspace_id: first.workspace_id.clone(),
        path: path.display().to_string(),
    };
    for i in 1..MAX_ROOTS_PER_WORKSPACE {
        c.ok(root(&repo(&rig, &format!("root{i}")).await)).await;
    }
    assert_eq!(c.refused(root(&extra)).await, Code::LimitReached);
    let snap = view(&rig).await;
    assert_eq!(snap.workspaces.len(), MAX_WORKSPACES);
    assert_eq!(
        snap.trees.len(),
        MAX_WORKSPACES + MAX_ROOTS_PER_WORKSPACE - 1
    );
    rig.stop(true).await;
}

/// A repository with a linked worktree, both known to a new daemon.
async fn linked() -> (checks::Project, std::path::PathBuf, WorktreeId) {
    let rig = Rig::start().await;
    let root = repo(&rig, "main").await;
    let linked = root.parent().unwrap().join("linked");
    let path = linked.to_str().unwrap();
    git(&root, &["worktree", "add", "-b", "agent", path]).await;
    let mut p = checks::Project::on(rig, "[checks]\ngood = 'pwd >> $HOME/ran'").await;
    let tree = |kind| {
        move |trees: &[WorktreeSummary]| {
            let found = trees.iter().find(|t| t.kind == kind).unwrap();
            found.worktree_id.clone()
        }
    };
    let trees = view(&p.rig).await.trees;
    p.tree = tree(WorktreeKind::Main)(&trees);
    let id = tree(WorktreeKind::Discovered)(&trees);
    (p, linked, id)
}

/// S2.
#[tokio::test]
async fn s2_linked_worktree_config_never_runs() {
    use atrium_protocol::checks::*;
    if !checks::isolated("s2_linked_worktree_config_never_runs").await {
        return;
    }
    let (mut p, linked, tree) = linked().await;
    let evil = "[checks]\ngood = 'touch $HOME/evil'\nevil = 'touch $HOME/evil'";
    fs::write(linked.join("atrium.toml"), evil).unwrap();
    // The main checkout's commands run, in the linked worktree.
    let run = p.wire.ok(checks::run_cmd(&tree, None)).await;
    let run: CheckRunSummary = serde_json::from_value(run).unwrap();
    assert_eq!(checks::names(&run), ["good"]);
    let done = checks::run_when(&mut p.wire, &tree, &run.run_id, |run| {
        checks::outcome(run).is_some()
    })
    .await;
    assert_eq!(checks::outcome(&done), Some(&RunOutcome::Passed));
    assert_eq!(
        fs::read_to_string(checks::home("ran")).unwrap().trim_end(),
        linked.to_str().unwrap()
    );
    let only = checks::run_cmd(&tree, Some(&["evil"]));
    assert_eq!(p.wire.refused(only).await, Code::Invalid);
    // With nothing in the main checkout, the linked copy isn't used instead.
    fs::remove_file(p.path.join("atrium.toml")).unwrap();
    assert_eq!(
        p.wire.refused(checks::run_cmd(&tree, None)).await,
        Code::Precondition
    );
    assert!(!checks::home("evil").exists());
    p.rig.stop(true).await;
}

/// S2.
#[tokio::test]
async fn s2_edited_config_runs_nothing_until_trusted() {
    if !checks::isolated("s2_edited_config_runs_nothing_until_trusted").await {
        return;
    }
    let mut p = checks::Project::new("[checks]\nold = 'true'").await;
    let edited = "[checks]\nnew = 'touch $HOME/new'";
    p.write(edited);
    assert_eq!(p.refused(None).await, Code::Untrusted);
    assert_eq!(p.refused(Some(&["new"])).await, Code::Untrusted);
    assert_eq!(p.refused(Some(&["old"])).await, Code::Untrusted);
    assert!(p.runs().await.is_empty());
    assert!(!checks::home("new").exists());
    p.trust(edited).await;
    let run = p.run(None).await;
    p.finished(&run.run_id).await;
    assert!(checks::home("new").exists());
    p.rig.stop(true).await;
}

/// S2: a run executes what was trusted when it was queued, whatever the file
/// says when it starts.
#[tokio::test]
async fn s2_queued_run_executes_its_snapshot() {
    use atrium_protocol::checks::RunOutcome;
    if !checks::isolated("s2_queued_run_executes_its_snapshot").await {
        return;
    }
    let waits = checks::waits("go");
    let toml = format!("[checks]\nslow = '{waits}'\nlast = 'echo old > $HOME/last'");
    let mut p = checks::Project::new(&toml).await;
    p.run(Some(&["slow"])).await;
    let queued = p.run(Some(&["last"])).await;
    // Edited but not trusted: the trusted hash is still the run's.
    p.write("[checks]\nlast = 'echo new > $HOME/last'");
    checks::open("go");
    let done = p.finished(&queued.run_id).await;
    assert_eq!(checks::outcome(&done), Some(&RunOutcome::Passed));
    assert_eq!(fs::read(checks::home("last")).unwrap(), b"old\n");
    p.rig.stop(true).await;
}

/// S2.
#[tokio::test]
async fn s2_retrusted_file_rejects_queued_run() {
    use atrium_protocol::checks::*;
    if !checks::isolated("s2_retrusted_file_rejects_queued_run").await {
        return;
    }
    let waits = checks::waits("go");
    let toml = format!("[checks]\nslow = '{waits}'\nlast = 'touch $HOME/last'");
    let mut p = checks::Project::new(&toml).await;
    let running = p.run(Some(&["slow"])).await;
    p.when(&running.run_id, |run| run.started_at_ms.is_some())
        .await;
    let queued = p.run(Some(&["last"])).await;
    p.trust("[checks]\nother = 'true'").await;
    checks::open("go");
    let done = p.finished(&queued.run_id).await;
    assert_eq!(
        checks::outcome(&done),
        Some(&RunOutcome::Error {
            message: "configuration changed since it was queued".into()
        })
    );
    assert_eq!(done.results[0].status, CheckStatus::Skipped);
    assert!(!checks::home("last").exists());
    // The one that had started wasn't touched.
    let done = p.finished(&running.run_id).await;
    assert_eq!(checks::outcome(&done), Some(&RunOutcome::Passed));
    p.rig.stop(true).await;
}

/// S2.
#[tokio::test]
async fn s2_automatic_runs_need_auto_checks_turn_and_completed_turn() {
    use atrium_protocol::agent::{AgentEvent, TurnOutcome};
    use atrium_protocol::checks::*;
    if !checks::isolated("s2_automatic_runs_need_auto_checks_turn_and_completed_turn").await {
        return;
    }
    let toml =
        |when: &str| format!("[checks]\nok = 'true'\n[checks.policy]\nrun_after = \"{when}\"");
    let mut p = checks::Project::new(&toml("turn")).await;
    let (thread, mut script) = p.thread().await;
    let mut manual = 0;
    for (n, (auto, when, outcome)) in [
        (None, "turn", TurnOutcome::Completed),
        (Some(false), "turn", TurnOutcome::Completed),
        (Some(true), "manual", TurnOutcome::Completed),
        (Some(true), "done", TurnOutcome::Completed),
        (Some(true), "turn", TurnOutcome::Interrupted),
        (Some(true), "turn", TurnOutcome::Failed),
        // Edited after it was trusted.
        (Some(true), "edited", TurnOutcome::Completed),
        (Some(true), "turn", TurnOutcome::Completed),
    ]
    .into_iter()
    .enumerate()
    {
        let turn = n as u32 + 1;
        if let Some(auto) = auto {
            p.settings(|s| s.auto_checks = auto).await;
        }
        if when == "edited" {
            p.write(&format!("{}\n# edited", toml("turn")));
        } else {
            p.trust(&toml(when)).await;
        }
        script.turn(turn).await;
        let running = |t: &ThreadSummary| t.state == ThreadState::Running;
        p.wire.thread_when(&thread.thread_id, running).await;
        let done = AgentEvent::TurnCompleted {
            turn,
            outcome,
            usage: None,
        };
        script.emit(done).await;
        p.wire.thread_when(&thread.thread_id, |t| !running(t)).await;
        if turn == 8 {
            break;
        }
        // A run of its own, start to end: an automatic one that shouldn't
        // be there would be listed before it.
        // The daemon looks at the file shortly after the turn: until then it
        // mustn't become one that does ask for a run.
        p.trust(&toml(if when == "edited" { "manual" } else { when }))
            .await;
        let run = p.run(None).await;
        p.finished(&run.run_id).await;
        manual += 1;
    }
    let runs = common::soon(async {
        loop {
            let runs = p.runs().await;
            if runs.len() > manual {
                return runs;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    })
    .await;
    assert_eq!(runs.len(), manual + 1);
    assert_eq!(
        runs[0].trigger,
        CheckTrigger::AfterTurn {
            thread_id: thread.thread_id.clone(),
            incarnation: 1,
            turn: 8
        }
    );
    assert_eq!(runs[0].thread_id, Some(thread.thread_id));
    assert!(runs[1..].iter().all(|r| r.trigger == CheckTrigger::Manual));
    drop(script);
    p.rig.stop(true).await;
}

/// S2: Precondition, Untrusted, Invalid.
#[tokio::test]
async fn s2_run_checks_errors() {
    if !checks::isolated("s2_run_checks_errors").await {
        return;
    }
    let (mut p, linked, gone) = linked().await;
    for (n, (names, code)) in [
        (Some(&[][..]), Code::Invalid),
        (Some(&["missing"][..]), Code::Invalid),
        (Some(&["good", "missing"][..]), Code::Invalid),
        // The whole selection counts, not what is left of it.
        (Some(&["good"; MAX_CHECKS_PER_ROOT + 1][..]), Code::Invalid),
    ]
    .into_iter()
    .enumerate()
    {
        assert_eq!(p.refused(names).await, code, "{n}");
    }
    let run = |tree: &str, thread: Option<&str>| Cmd::RunChecks {
        worktree_id: WorktreeId(tree.into()),
        checks: None,
        thread_id: thread.map(|id| atrium_protocol::thread::ThreadId(id.into())),
    };
    assert_eq!(p.wire.refused(run("wt_../../x", None)).await, Code::Invalid);
    assert_eq!(
        p.wire.refused(run("wt_0000000000000001", None)).await,
        Code::UnknownTarget
    );
    let tree = p.tree.0.clone();
    assert_eq!(
        p.wire.refused(run(&tree, Some("nobody"))).await,
        Code::UnknownThread
    );
    let home = p.wire.start_thread(common::native(), None).await.thread_id;
    assert_eq!(
        p.wire.refused(run(&tree, Some(&home.0))).await,
        Code::Invalid
    );

    let file = p.path.join("atrium.toml");
    p.write("[checks]\ngood = 1");
    assert_eq!(p.refused(None).await, Code::Precondition);
    fs::write(&file, vec![b'#'; ATRIUM_TOML_MAX_BYTES + 1]).unwrap();
    assert_eq!(p.refused(None).await, Code::Precondition);
    fs::remove_file(&file).unwrap();
    assert_eq!(p.refused(None).await, Code::Precondition);
    symlink(p.rig.home.join("elsewhere"), &file).unwrap();
    assert_eq!(p.refused(None).await, Code::Precondition);
    fs::remove_file(&file).unwrap();
    p.write("[checks]\ngood = 'touch $HOME/edited'");
    assert_eq!(p.refused(None).await, Code::Untrusted);
    p.trust("").await;
    assert_eq!(p.refused(None).await, Code::Precondition);
    assert!(p.runs().await.is_empty());

    // Full: the refused run leaves nothing behind, and cancels nothing.
    p.trust(&format!("[checks]\nslow = '{}'", checks::waits("never")))
        .await;
    let first = p.run(None).await.run_id;
    p.when(&first, |run| run.started_at_ms.is_some()).await;
    for _ in 0..MAX_QUEUED_RUNS_PER_WORKSPACE {
        p.run(None).await;
    }
    assert_eq!(p.refused(None).await, Code::LimitReached);
    assert_eq!(p.runs().await.len(), 1 + MAX_QUEUED_RUNS_PER_WORKSPACE);

    p.rig.stop(true).await;
    fs::remove_dir_all(linked).unwrap();
    p.reboot().await;
    assert_eq!(
        p.wire.refused(checks::run_cmd(&gone, None)).await,
        Code::Precondition
    );
    p.rig.stop(true).await;
}

/// A daemon that waits for its sessions to stop takes no new run.
#[tokio::test]
async fn run_checks_while_draining_is_busy() {
    let mut p = checks::Project::new("[checks]\nok = 'true'").await;
    let (thread, mut script) = p.thread().await;
    script.turn(1).await;
    p.wire
        .thread_when(&thread.thread_id, |t| t.state == ThreadState::Running)
        .await;
    p.rig.daemon.as_ref().unwrap().stop(false);
    assert_eq!(p.refused(None).await, Code::Busy);
    let list = Cmd::ListCheckRuns {
        worktree_id: p.tree.clone(),
    };
    assert_eq!(p.wire.refused(list).await, Code::Busy);
    drop(script);
    p.rig.stop(true).await;
    assert!(db(&p.rig).await.run_ids().await.unwrap().is_empty());
}

/// §3.1 [D-013].
#[tokio::test]
async fn default_preset_refuses_home_and_full_access() {
    let mut rig = Rig::start().await;
    let mut c = rig.dev().await;
    let ws = add(&mut c, &repo(&rig, "main").await).await;
    let update = |default_preset, runner_slots| Cmd::UpdateWorkspace {
        workspace_id: ws.workspace_id.clone(),
        name: Some("changed".into()),
        settings: Some(WorkspaceSettings {
            default_preset,
            runner_slots,
            ..Default::default()
        }),
    };
    for (preset, slots) in [
        (Preset::Home, 1),
        (Preset::FullAccess, 1),
        (Preset::Normal, 0),
        (Preset::Normal, MAX_RUNNER_SLOTS + 1),
    ] {
        assert_eq!(c.refused(update(preset, slots)).await, Code::Invalid);
    }
    assert_eq!(view(&rig).await.workspaces, std::slice::from_ref(&ws));
    for preset in [Preset::Careful, Preset::Normal, Preset::Trusted] {
        let saved: WorkspaceSummary =
            serde_json::from_value(c.ok(update(preset, MAX_RUNNER_SLOTS)).await).unwrap();
        assert_eq!(saved.settings.default_preset, preset);
        assert_eq!(saved.settings.runner_slots, MAX_RUNNER_SLOTS);
    }
    rig.stop(true).await;
}

/// S13.
#[tokio::test]
async fn s13_remove_workspace_refused_while_active_or_blocked() {
    use atrium_protocol::terminal::*;
    use atrium_protocol::thread::Cleanup;
    let mut rig = Rig::start().await;
    let mut c = rig.dev().await;
    let ws = add(&mut c, &repo(&rig, "main").await).await;
    let wt = view(&rig).await.trees.remove(0);
    let rm = || Cmd::RemoveWorkspace {
        workspace_id: ws.workspace_id.clone(),
    };
    let rr = || Cmd::RemoveRoot {
        workspace_id: ws.workspace_id.clone(),
        root_id: wt.root_id.clone(),
    };
    rig.stop(true).await;
    let mut terminal = atrium_core::TerminalRecord {
        terminal_id: TerminalId("term_123456789abcdef0".into()),
        worktree_id: wt.worktree_id.clone(),
        thread_id: None,
        state: TerminalState::Running,
        created_ms: 1,
    };
    boot_with_store(&mut rig)
        .await
        .put_terminal(&terminal)
        .await
        .unwrap();
    let mut c = rig.dev().await;
    assert_eq!(c.refused(rm()).await, Code::Busy);
    assert_eq!(c.refused(rr()).await, Code::Busy);
    rig.stop(true).await;
    terminal.state = TerminalState::Exited {
        code: Some(0),
        end: TerminalEnd::Closed,
        cleanup: Cleanup::Verified,
    };
    let store = db(&rig).await;
    store.put_terminal(&terminal).await.unwrap();
    let block = Block {
        block_id: BlockId("blk_123456789abcdef0".into()),
        kind: BlockKind::CleanupUnverified {
            message: "unverified".into(),
        },
        resource: BlockedResource::Worktree {
            worktree_id: wt.worktree_id.clone(),
        },
        since_ms: 1,
    };
    store.add_block(&block).await.unwrap();
    drop(store);
    rig.boot(|_| {}).await;
    let mut c = rig.dev().await;
    assert_eq!(c.refused(rm()).await, Code::Blocked);
    assert_eq!(c.refused(rr()).await, Code::Blocked);
    c.ok(Cmd::AcknowledgeBlock {
        block_id: block.block_id,
    })
    .await;
    c.ok(rr()).await;
    let snap = view(&rig).await;
    assert!(
        snap.trees.is_empty() && snap.terminals.is_empty() && snap.workspaces[0].roots.is_empty()
    );
    c.ok(rm()).await;
    assert!(view(&rig).await.workspaces.is_empty());
    rig.stop(true).await;
}

/// S14.
#[tokio::test]
async fn s14_get_config_returns_the_complete_file_and_its_hash() {
    let mut rig = Rig::start().await;
    let mut c = rig.dev().await;
    let path = repo(&rig, "main").await;
    let ws = add(&mut c, &path).await;
    assert_eq!(config(&mut c, &ws).await.state, ConfigState::Missing);
    let mut text = String::from("[checks]\nfmt = 'true'\n[checks.policy]\nrun_after = 'turn'\n#");
    text.push_str(&"\\".repeat(ATRIUM_TOML_MAX_BYTES - text.len()));
    let file = path.join("atrium.toml");
    fs::write(&file, &text).unwrap();
    let cfg = config(&mut c, &ws).await;
    let hash = common::sha256_hex(&text);
    assert_eq!(cfg.sha256.as_ref(), Some(&hash));
    assert_eq!(cfg.text, Some(text.clone()));
    assert!(
        matches!(cfg.state,ConfigState::Present{trusted:false,checks,run_after:RunAfter::Turn,..} if checks==["fmt"])
    );
    fs::write(&file, "[checks]\nother='false'").unwrap();
    assert_eq!(
        c.refused(trust_cmd(&ws, hash.clone())).await,
        Code::Precondition
    );
    fs::write(&file, &text).unwrap();
    assert!(matches!(
        config(&mut c, &ws).await.state,
        ConfigState::Present { trusted: false, .. }
    ));
    let trusted = c.ok(trust_cmd(&ws, hash)).await;
    assert_eq!(trusted["trusted"], true);
    rig.stop(true).await;
    rig.boot(|_| {}).await;
    let mut c = rig.dev().await;
    assert!(matches!(
        config(&mut c, &ws).await.state,
        ConfigState::Present { trusted: true, .. }
    ));
    fs::write(&file, "[checks]\nother='false'").unwrap();
    assert!(matches!(
        config(&mut c, &ws).await.state,
        ConfigState::Present { trusted: false, .. }
    ));
    rig.stop(true).await;
}

/// §3.7: `ConfigState::TooLarge` past `ATRIUM_TOML_MAX_BYTES`; non-UTF-8 bytes give a `ConfigError` before `parse`.
#[tokio::test]
async fn config_over_max_bytes_or_non_utf8_is_refused_at_load() {
    let mut rig = Rig::start().await;
    let mut c = rig.dev().await;
    let root = repo(&rig, "main").await;
    let file = root.join("atrium.toml");
    fs::write(&file, vec![b' '; ATRIUM_TOML_MAX_BYTES + 1]).unwrap();
    let ws = add(&mut c, &root).await;
    let large = config(&mut c, &ws).await;
    assert_eq!(
        large,
        ConfigFile {
            text: None,
            sha256: None,
            state: ConfigState::TooLarge {
                bytes: ATRIUM_TOML_MAX_BYTES as u64 + 1
            }
        }
    );
    fs::write(&file, [0xff]).unwrap();
    let bad = config(&mut c, &ws).await;
    assert!(bad.text.is_none() && bad.sha256.is_none());
    assert!(
        matches!(bad.state,ConfigState::Present{errors,trusted:false,..} if !errors.is_empty())
    );
    fs::write(&file, "[bad").unwrap();
    let cfg = config(&mut c, &ws).await;
    assert_eq!(
        c.refused(trust_cmd(&ws, cfg.sha256.unwrap())).await,
        Code::Precondition
    );
    fs::remove_file(&file).unwrap();
    symlink(root.join("other"), &file).unwrap();
    fs::write(root.join("other"), "[checks]\nx='true'").unwrap();
    assert_eq!(
        c.refused(Cmd::GetConfig {
            workspace_id: ws.workspace_id,
            root_id: ws.roots[0].root_id.clone()
        })
        .await,
        Code::Precondition
    );
    rig.stop(true).await;
}

/// §3.4: one item per message, then `WorkspacesSynced`, nothing lost or reordered.
#[tokio::test]
async fn subscribe_workspaces_snapshot_then_synced() {
    let mut rig = Rig::start().await;
    let mut c = rig.dev().await;
    let ws = add(&mut c, &repo(&rig, "main").await).await;
    let mut stream = rig.dev().await;
    let s = snapshot(&mut stream).await;
    assert_eq!(s.workspaces, std::slice::from_ref(&ws));
    assert_eq!(s.trees.len(), 1);
    let path = repo(&rig, "second").await;
    let cmd = || Cmd::AddRoot {
        workspace_id: ws.workspace_id.clone(),
        path: path.display().to_string(),
    };
    let updated: WorkspaceSummary = serde_json::from_value(c.ok(cmd()).await).unwrap();
    assert_eq!(updated.roots.len(), 2);
    assert!(matches!(stream.next().await,Msg::WorkspaceUpdated{workspace} if workspace==updated));
    assert!(
        matches!(stream.next().await,Msg::WorktreeUpdated{worktree} if worktree.root_id==updated.roots[1].root_id)
    );
    c.ok(Cmd::RemoveRoot {
        workspace_id: ws.workspace_id.clone(),
        root_id: updated.roots[0].root_id.clone(),
    })
    .await;
    assert!(
        matches!(stream.next().await,Msg::WorktreeRemoved{worktree_id} if worktree_id==s.trees[0].worktree_id)
    );
    assert!(
        matches!(stream.next().await,Msg::WorkspaceUpdated{workspace} if workspace.roots==updated.roots[1..])
    );
    // The free position is before the remaining root.
    c.ok(Cmd::AddRoot {
        workspace_id: ws.workspace_id.clone(),
        path: ws.roots[0].path.clone(),
    })
    .await;
    assert_eq!(view(&rig).await.trees.len(), 2);
    c.ok(Cmd::RemoveWorkspace {
        workspace_id: ws.workspace_id.clone(),
    })
    .await;
    assert!(view(&rig).await.workspaces.is_empty());
    rig.stop(true).await;
}

#[tokio::test]
async fn discovery_is_automatic_safe_and_preserves_the_original_base() {
    let mut rig = Rig::start().await;
    let root = repo(&rig, "main").await;
    let linked = rig.home.join("linked");
    git(
        &root,
        &["worktree", "add", "-b", "feature", linked.to_str().unwrap()],
    )
    .await;
    fs::write(root.join("tracked"), "old").unwrap();
    git(&root, &["add", "tracked"]).await;
    git(&root, &["commit", "-m", "tracked"]).await;
    let base = git(&root, &["rev-parse", "HEAD"]).await;
    fs::write(root.join(".gitattributes"), "tracked filter=marker\n").unwrap();
    git(
        &root,
        &["config", "filter.marker.clean", "touch filtered && cat"],
    )
    .await;
    fs::write(root.join("tracked"), "new").unwrap();
    let filtered = root.join("filtered");
    let marker = root.join("marker");
    let hook = root.join(".git/hooks/reference-transaction");
    fs::write(&hook, "#!/bin/sh\ntouch marker\n").unwrap();
    fs::set_permissions(&hook, fs::Permissions::from_mode(0o700)).unwrap();
    git(&root, &["config", "core.fsmonitor", hook.to_str().unwrap()]).await;
    let mut c = rig.dev().await;
    add(&mut c, &root).await;
    let snap = view(&rig).await;
    assert_eq!(snap.trees.len(), 2);
    let main = snap
        .trees
        .iter()
        .find(|t| t.kind == WorktreeKind::Main)
        .unwrap();
    assert!(main.base.is_none() && main.git.is_none());
    let other = snap
        .trees
        .iter()
        .find(|t| t.kind == WorktreeKind::Discovered)
        .unwrap();
    assert_eq!(
        other.base,
        Some(BaseRef {
            name: "dev".into(),
            commit: base
        })
    );
    assert!(!marker.exists());
    assert!(!filtered.exists());
    rig.stop(true).await;
    git(&root, &["commit", "--allow-empty", "-m", "next"]).await;
    assert!(marker.exists(), "positive control");
    git(&root, &["status", "--porcelain"]).await;
    assert!(
        filtered.exists(),
        "a content read would run the clean filter"
    );
    fs::remove_file(&filtered).unwrap();
    fs::remove_file(&marker).unwrap();
    rig.boot(|_| {}).await;
    let snap = view(&rig).await;
    let same = snap
        .trees
        .iter()
        .find(|t| t.worktree_id == other.worktree_id)
        .unwrap();
    assert_eq!(same.base, other.base);
    assert!(!marker.exists());
    assert!(!filtered.exists());
    rig.stop(true).await;
}

#[tokio::test]
async fn invalid_inputs_and_missing_targets_change_nothing() {
    let mut rig = Rig::start().await;
    let mut c = rig.dev().await;
    let root = repo(&rig, "main").await;
    for cmd in [
        Cmd::AddWorkspace {
            name: None,
            roots: vec![],
        },
        Cmd::AddWorkspace {
            name: Some("n".repeat(MAX_NAME_CHARS + 1)),
            roots: vec![root.display().to_string()],
        },
        Cmd::AddWorkspace {
            name: None,
            roots: vec!["/".repeat(MAX_PATH_BYTES + 1)],
        },
        Cmd::AddWorkspace {
            name: None,
            roots: vec!["/".into(); MAX_ROOTS_PER_WORKSPACE + 1],
        },
    ] {
        assert_eq!(c.refused(cmd).await, Code::Invalid);
    }
    let ws = add(&mut c, &root).await;
    assert_eq!(
        c.refused(trust_cmd(&ws, "0".repeat(65))).await,
        Code::Invalid
    );
    assert_eq!(
        c.refused(Cmd::RemoveRoot {
            workspace_id: ws.workspace_id.clone(),
            root_id: RootId("rt_0000000000000000".into())
        })
        .await,
        Code::UnknownTarget
    );
    assert_eq!(
        c.refused(Cmd::RemoveWorkspace {
            workspace_id: WorkspaceId("ws_00000000000000000".into())
        })
        .await,
        Code::Invalid
    );
    assert_eq!(view(&rig).await.workspaces, [ws]);
    rig.stop(true).await;
}

#[tokio::test]
async fn failed_writes_never_reach_a_subscriber() {
    use std::sync::atomic::Ordering;
    let mut rig = Rig::start().await;
    let mut c = rig.dev().await;
    let path = repo(&rig, "main").await;
    let ws = add(&mut c, &path).await;
    let mut stream = rig.dev().await;
    snapshot(&mut stream).await;
    rig.free_bytes.store(0, Ordering::Relaxed);
    let change = |name: &str| Cmd::UpdateWorkspace {
        workspace_id: ws.workspace_id.clone(),
        name: Some(name.into()),
        settings: None,
    };
    assert_eq!(c.refused(change("refused")).await, Code::StorageReadOnly);
    assert_eq!(
        c.refused(Cmd::RemoveWorkspace {
            workspace_id: ws.workspace_id.clone()
        })
        .await,
        Code::StorageReadOnly
    );
    assert_eq!(view(&rig).await.workspaces, std::slice::from_ref(&ws));
    rig.free_bytes.store(u64::MAX, Ordering::Relaxed);
    c.ok(change("stored")).await;
    assert!(
        matches!(stream.next().await,Msg::WorkspaceUpdated{workspace} if workspace.name=="stored")
    );
    rig.stop(true).await;
    assert_eq!(db(&rig).await.workspaces().await.unwrap()[0].name, "stored");
}

// Refuse the next write once the reader pool sees the committed prefix.
// No dependency on the number of git intents or other startup writes.
async fn full_after_trees(rig: &mut Rig, limit: usize) {
    full_once(rig, move |trees| trees.len() >= limit).await;
}

async fn full_once(
    rig: &mut Rig,
    full: impl Fn(&[atrium_core::WorktreeRecord]) -> bool + Clone + Send + Sync + 'static,
) {
    use std::sync::{Arc, OnceLock, Weak};
    let runtime = tokio::runtime::Handle::current();
    rig.boot(|opts| {
        let db = Arc::new(OnceLock::<Weak<dyn atrium_core::Store>>::new());
        let read = db.clone();
        let runtime = runtime.clone();
        let full = full.clone();
        opts.store.free_space = Arc::new(move || {
            if std::thread::current().name() == Some("atrium-store-writer")
                && let Some(store) = read.get().and_then(Weak::upgrade)
                && full(
                    &runtime
                        .block_on(common::soon(store.workspaces().worktrees()))
                        .unwrap(),
                )
            {
                return 0;
            }
            u64::MAX
        });
        opts.store_wrapper = Some(Arc::new(move |s| {
            db.set(Arc::downgrade(&s)).unwrap();
            s
        }));
    })
    .await;
}

#[tokio::test]
async fn registration_and_restart_publish_every_committed_tree_on_disk_full() {
    use atrium_protocol::wire::ClientMessage;
    let mut rig = Rig::in_folder(common::folder());
    let main = repo(&rig, "main").await;
    for branch in ["alpha", "beta"] {
        git(
            &main,
            &[
                "worktree",
                "add",
                "-b",
                branch,
                rig.home.join(branch).to_str().unwrap(),
            ],
        )
        .await;
    }
    full_after_trees(&mut rig, 1).await;
    let mut follower = rig.dev().await;
    snapshot(&mut follower).await;
    let mut c = rig.dev().await;
    let request_id = c.request_id();
    c.send(&ClientMessage::Command {
        request_id,
        command: add_cmd(&main),
    })
    .await;
    assert!(matches!(
        follower.next().await,
        Msg::WorkspaceUpdated { workspace } if workspace.roots[0].omitted_worktrees == 2
    ));
    let Msg::WorktreeUpdated { worktree } = follower.next().await else {
        panic!("missing committed tree")
    };
    common::soon(rig.daemon.take().unwrap().stopped()).await;
    let rows = db(&rig).await.worktrees().await.unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].worktree_id, worktree.worktree_id);
    full_after_trees(&mut rig, 2).await;
    let snap = view(&rig).await;
    assert_eq!(snap.trees.len(), 2);
    assert_eq!(snap.workspaces[0].roots[0].omitted_worktrees, 1);
    rig.stop(true).await;
    assert_eq!(db(&rig).await.worktrees().await.unwrap().len(), 2);
}

/// S14: `omitted_worktrees` counts what isn't shown. A stored worktree is,
/// also when a full disk kept its new branch from being stored.
#[tokio::test]
async fn a_stored_tree_whose_update_found_the_disk_full_isnt_omitted() {
    let mut rig = Rig::start().await;
    let main = repo(&rig, "main").await;
    let alpha = rig.home.join("alpha");
    let shown = alpha.to_str().unwrap();
    git(&main, &["worktree", "add", "-b", "alpha", shown]).await;
    add(&mut rig.dev().await, &main).await;
    rig.stop(true).await;
    for tree in [&main, &alpha] {
        let name = tree.file_name().unwrap().to_str().unwrap();
        git(tree, &["checkout", "-b", &format!("{name}-new")]).await;
    }
    // The main checkout is listed first, so the disk is full for the other.
    let main_new = |t: &atrium_core::WorktreeRecord| t.branch.as_deref() == Some("main-new");
    full_once(&mut rig, move |trees| trees.iter().any(main_new)).await;
    let snap = view(&rig).await;
    let branches: Vec<_> = snap.trees.iter().map(|t| t.branch.as_deref()).collect();
    assert_eq!(branches.len(), 2);
    assert!(branches.contains(&Some("main-new")) && branches.contains(&Some("alpha")));
    assert_eq!(snap.workspaces[0].roots[0].omitted_worktrees, 0);
    rig.stop(true).await;
}

#[tokio::test]
async fn simultaneous_registration_has_one_winner() {
    let mut rig = Rig::start().await;
    let path = repo(&rig, "main").await;
    let (mut a, mut b) = (rig.dev().await, rig.dev().await);
    let (a, b) = tokio::join!(a.command(add_cmd(&path)), b.command(add_cmd(&path)));
    assert!(matches!(
        (a, b),
        (Ok(_), Err((Code::Precondition, _))) | (Err((Code::Precondition, _)), Ok(_))
    ));
    let snap = view(&rig).await;
    assert_eq!(snap.workspaces.len(), 1);
    assert_eq!(snap.trees.len(), 1);
    rig.stop(true).await;
}

#[tokio::test]
async fn discovery_counts_overflow_and_oversize_without_truncation() {
    let mut rig = Rig::start().await;
    let root = repo(&rig, "main").await;
    let head = git(&root, &["rev-parse", "HEAD"]).await;
    // Build git's linked-admin metadata directly for a large, deterministic
    // porcelain list. All checkout paths stay in this test's temporary home.
    for i in 0..MAX_WORKTREES_TOTAL + 2 {
        let wt = root.parent().unwrap().join(format!("link{i:04}"));
        let admin = root.join(format!(".git/worktrees/link{i:04}"));
        fs::create_dir_all(&admin).unwrap();
        fs::create_dir(&wt).unwrap();
        fs::write(wt.join(".git"), format!("gitdir: {}\n", admin.display())).unwrap();
        fs::write(admin.join("gitdir"), format!("{}/.git\n", wt.display())).unwrap();
        fs::write(admin.join("commondir"), "../..\n").unwrap();
        let reference = if i == 0 {
            let name = format!(
                "feature/{}",
                "x".repeat(MAX_REF_BYTES + 1 - "feature/".len())
            );
            git(&root, &["branch", &name]).await;
            format!("ref: refs/heads/{name}")
        } else {
            head.clone()
        };
        fs::write(admin.join("HEAD"), format!("{reference}\n")).unwrap();
    }
    let ws = add(&mut rig.dev().await, &root).await;
    assert_eq!(ws.roots[0].omitted_worktrees, 3);
    let snap = view(&rig).await;
    assert_eq!(snap.trees.len(), MAX_WORKTREES_TOTAL);
    assert!(snap.trees.iter().all(|t| !t.path.ends_with("link0000")));
    assert!(
        snap.trees
            .iter()
            .filter(|t| t.kind == WorktreeKind::Discovered)
            .all(|t| t
                .base
                .as_ref()
                .is_some_and(|b| b.name == "dev" && b.commit == head))
    );
    rig.stop(true).await;
    assert_eq!(
        db(&rig).await.worktrees().await.unwrap().len(),
        MAX_WORKTREES_TOTAL
    );
}

#[tokio::test]
async fn nonempty_hooks_directory_refuses_start() {
    let rig = Rig::in_folder(common::folder());
    let dir = rig.paths.data_dir.join("empty-hooks");
    fs::create_dir_all(&dir).unwrap();
    fs::set_permissions(&rig.paths.data_dir, fs::Permissions::from_mode(0o700)).unwrap();
    fs::set_permissions(&dir, fs::Permissions::from_mode(0o700)).unwrap();
    fs::write(dir.join("pre-commit"), "foreign").unwrap();
    assert!(
        matches!(atrium_daemon::Daemon::start(rig.options()).await,Err(atrium_daemon::StartError::Io(e)) if e.to_string().contains("empty-hooks"))
    );
}

#[tokio::test]
async fn config_cannot_follow_a_replaced_checkout() {
    let mut rig = Rig::start().await;
    let mut c = rig.dev().await;
    let path = repo(&rig, "main").await;
    let ws = add(&mut c, &path).await;
    let moved = rig.home.join("moved");
    fs::rename(&path, &moved).unwrap();
    git(
        &moved,
        &["worktree", "add", "-b", "linked", path.to_str().unwrap()],
    )
    .await;
    let text = "[checks]\nlinked='true'";
    fs::write(path.join("atrium.toml"), text).unwrap();
    assert_eq!(
        c.refused(trust_cmd(&ws, common::sha256_hex(text))).await,
        Code::Invalid
    );
    rig.stop(true).await;
    assert_eq!(
        db(&rig).await.workspaces().await.unwrap()[0].roots[0].trusted_sha256,
        None
    );
}

#[tokio::test]
async fn queued_rows_block_both_removals_until_finished() {
    use atrium_protocol::checks::*;
    let mut rig = Rig::in_folder(common::folder());
    let store = boot_with_store(&mut rig).await;
    let mut client = rig.dev().await;
    let ws = add(&mut client, &repo(&rig, "main").await).await;
    let tree = view(&rig).await.trees.remove(0);
    let mut run = atrium_core::RunRecord {
        config: RunConfig {
            sha256: "1".repeat(64),
            checks: vec![],
            prepare: None,
            env: vec![],
            fail_fast: false,
        },
        selected: vec![],
        summary: CheckRunSummary {
            run_id: CheckRunId("run_123456789abcdef0".into()),
            seq: 0,
            workspace_id: ws.workspace_id.clone(),
            worktree_id: tree.worktree_id,
            thread_id: None,
            trigger: CheckTrigger::Manual,
            state: CheckRunState::Queued,
            results: vec![],
            complete: true,
            config_sha256: "1".repeat(64),
            slot: None,
            changed_during_run: None,
            cleanup: None,
            queued_at_ms: 1,
            started_at_ms: None,
            finished_at_ms: None,
        },
    };
    run.summary.seq = store.insert_run(&run).await.unwrap();
    let remove = || Cmd::RemoveRoot {
        workspace_id: ws.workspace_id.clone(),
        root_id: tree.root_id.clone(),
    };
    assert_eq!(client.refused(remove()).await, Code::Busy);
    assert_eq!(
        client
            .refused(Cmd::RemoveWorkspace {
                workspace_id: ws.workspace_id.clone()
            })
            .await,
        Code::Busy
    );
    run.summary.state = CheckRunState::Finished {
        outcome: RunOutcome::Cancelled,
    };
    run.summary.finished_at_ms = Some(2);
    store.finish_run(&run.summary).await.unwrap();
    client.ok(remove()).await;
    assert!(store.run_ids().await.unwrap().is_empty());
    rig.stop(true).await;
}

#[tokio::test]
async fn old_git_is_refused_and_overdue_probes_are_reaped() {
    // Re-exec to give just this daemon a private PATH.
    const CHILD: &str = "ATRIUM_TEST_GIT_PROBE";
    if std::env::var_os(CHILD).is_none() {
        let dir = common::folder();
        let git = dir.path().join("git");
        fs::write(
            &git,
            "#!/bin/sh\nif test -f stall; then exec /bin/sleep 60; fi\necho 'git version 2.38.9'\n",
        )
        .unwrap();
        fs::set_permissions(&git, fs::Permissions::from_mode(0o700)).unwrap();
        let status = common::soon(
            tokio::process::Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "old_git_is_refused_and_overdue_probes_are_reaped",
                ])
                .env_clear()
                .env("PATH", dir.path())
                .env("HOME", dir.path())
                .env(CHILD, "1")
                .kill_on_drop(true)
                .status(),
        )
        .await
        .unwrap();
        assert!(status.success());
        return;
    }
    let mut rig = Rig::in_folder(common::folder());
    let store = boot_with_store(&mut rig).await;
    let root = rig.home.canonicalize().unwrap().join("git-test");
    fs::create_dir_all(root.join(".git")).unwrap();
    let mut client = rig.dev().await;
    let (code, message) = client.command(add_cmd(&root)).await.unwrap_err();
    assert_eq!(code, Code::Precondition);
    assert!(message.contains("2.38.9"));
    fs::write(root.join("stall"), "").unwrap();
    let pending = client.refused(add_cmd(&root));
    let confirmed = async {
        loop {
            if let Some(row) = store
                .processes()
                .await
                .unwrap()
                .into_iter()
                .find(|r| r.identity.is_some())
            {
                return row.identity.unwrap();
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    };
    let (code, identity) = common::soon(async { tokio::join!(pending, confirmed) }).await;
    assert_eq!(code, Code::DeadlineExceeded);
    assert!(view(&rig).await.workspaces.is_empty());
    rig.stop(true).await;
    assert!(store.processes().await.unwrap().is_empty());
    assert!(
        atrium_host::supervise::identify(identity.pid)
            .unwrap()
            .is_none_or(|now| now != identity)
    );
}

#[tokio::test]
async fn shutdown_signals_the_session_while_git_is_still_running() {
    use atrium_protocol::{agent::SessionCommand, wire::ClientMessage};
    use std::io::Write;
    const CHILD: &str = "ATRIUM_TEST_SHUTDOWN_GIT";
    if std::env::var_os(CHILD).is_none() {
        let dir = common::folder();
        let git = dir.path().join("git");
        fs::write(
            &git,
            "#!/bin/sh\ntrap '' TERM\n: > ready\nread line < release\n",
        )
        .unwrap();
        fs::set_permissions(&git, fs::Permissions::from_mode(0o700)).unwrap();
        let status = common::soon(
            tokio::process::Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "shutdown_signals_the_session_while_git_is_still_running",
                ])
                .env_clear()
                .env("PATH", dir.path())
                .env("HOME", dir.path())
                .env("GIT_CONFIG_GLOBAL", "/dev/null")
                .env("GIT_CONFIG_NOSYSTEM", "1")
                .env(CHILD, "1")
                .kill_on_drop(true)
                .status(),
        )
        .await
        .unwrap();
        assert!(status.success());
        return;
    }
    let mut rig = Rig::in_folder(common::folder());
    let store = boot_with_store(&mut rig).await;
    let root = rig.home.canonicalize().unwrap().join("main");
    fs::create_dir_all(root.join(".git")).unwrap();
    let fifo = root.join("release");
    assert!(
        common::soon(
            tokio::process::Command::new("/usr/bin/mkfifo")
                .arg(&fifo)
                .env_clear()
                .env("HOME", &rig.home)
                .kill_on_drop(true)
                .status()
        )
        .await
        .unwrap()
        .success()
    );
    let mut release = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(fifo)
        .unwrap();
    let mut client = rig.dev().await;
    client.start_thread(common::native(), None).await;
    let mut agent = rig.script().await;
    agent.started("test").await;
    let request_id = client.request_id();
    client
        .send(&ClientMessage::Command {
            request_id,
            command: add_cmd(&root),
        })
        .await;
    common::until(|| root.join("ready").exists()).await;
    common::soon(async {
        while !store
            .processes()
            .await
            .unwrap()
            .iter()
            .any(|r| r.identity.is_some())
        {
            tokio::task::yield_now().await;
        }
    })
    .await;
    rig.daemon.as_ref().unwrap().stop(true);
    assert_eq!(agent.command().await, SessionCommand::Shutdown);
    let pending = store.processes().await.unwrap();
    writeln!(release, "done").unwrap();
    agent.ended(Some(0)).await;
    rig.stop(true).await;
    assert_eq!(pending.len(), 1, "git drained before session shutdown");
    assert!(store.processes().await.unwrap().is_empty());
}
