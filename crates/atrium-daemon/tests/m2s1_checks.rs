//! M2 stage 1 test stubs (contract `docs/contracts/m2-stage1.md`): Daemon: checks (S2, S12).
//!
//! The orchestrator wrote these stubs; their bodies are M2S1-07a's, which
//! un-ignores each one as it implements it (contract §8).

mod common;
mod m2s1_support;

use std::sync::atomic::Ordering;

use atrium_daemon::NotifyReason;
use atrium_protocol::agent::{AgentEvent, TurnOutcome};
use atrium_protocol::checks::*;
use atrium_protocol::limits::*;
use atrium_protocol::policy::Preset;
use atrium_protocol::thread::{Cleanup, ThreadId};
use atrium_protocol::wire::{DaemonCommand as Cmd, ErrorCode as Code, ServerMessage as Msg};
use atrium_protocol::workspace::*;
use common::{Rig, Script};
use m2s1_support::checks::*;
use m2s1_support::*;

const FAILED: CheckStatus = CheckStatus::Failed {
    exit_code: Some(1),
    signal: None,
};

/// Automatic checks on, with `run_after = "turn"`.
async fn automatic(checks: &str) -> Project {
    let mut p = Project::new(&format!(
        "[checks]\n{checks}\n[checks.policy]\nrun_after = \"turn\""
    ))
    .await;
    p.settings(|s| {
        s.auto_checks = true;
        s.notify_checks_failed = true;
    })
    .await;
    p
}

async fn turn(script: &mut Script, turn: u32) {
    script.turn(turn).await;
    script.turn_done(turn).await;
}

/// The run of a completed turn, once it is listed.
async fn run_of(p: &mut Project, thread: &ThreadId, turn: u32) -> CheckRunSummary {
    common::soon(async {
        loop {
            let found = p.runs().await.into_iter().find(|run| {
                matches!(&run.trigger, CheckTrigger::AfterTurn { thread_id, turn: t, .. }
                    if thread_id == thread && *t == turn)
            });
            if let Some(run) = found {
                return run;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    })
    .await
}

/// S12.
#[tokio::test]
async fn s12_failed_after_turn_reaches_the_inbox_once() {
    if !isolated("s12_failed_after_turn_reaches_the_inbox_once").await {
        return;
    }
    let mut p = automatic("bad = 'exit 1'").await;
    let (thread, mut script) = p.thread().await;
    let id = thread.thread_id;
    let mut inbox = p.rig.dev().await;
    inbox.subscribe_inbox().await;
    turn(&mut script, 1).await;
    let run = run_of(&mut p, &id, 1).await;
    let run = p.finished(&run.run_id).await;
    assert_eq!(outcome(&run), Some(&RunOutcome::Failed));
    assert_eq!(run.thread_id.as_ref(), Some(&id));
    assert!(run.complete);
    let shown = p.wire.thread_when(&id, |t| t.checks_failed.is_some()).await;
    assert_eq!(shown.checks_failed.as_ref(), Some(&run.run_id));
    assert!(shown.attention_detail.unwrap().contains("bad"));
    let note = |rig: &Rig| {
        let notes = rig.notes().into_iter();
        notes
            .filter(|note| note.reason == NotifyReason::ChecksFailed && note.thread_id == id)
            .count()
    };
    // The notification is posted right after the clients hear of it.
    common::until(|| note(&p.rig) == 1).await;
    // The worktree shows its newest run.
    let shown = view(&p.rig).await.trees.remove(0).checks.unwrap();
    assert_eq!(shown.run_id, run.run_id);
    assert_eq!(shown.outcome, Some(RunOutcome::Failed));

    // A later failure, of a run nobody's turn asked for, flags nothing new.
    let manual = p.run(None).await;
    let manual = p.finished(&manual.run_id).await;
    assert_eq!(outcome(&manual), Some(&RunOutcome::Failed));
    let shown = p.wire.thread_when(&id, |t| t.checks_failed.is_none()).await;
    assert_eq!(shown.checks_failed, None);

    // Every subscriber of the inbox saw the flag, and then that it went.
    let mut flags = Vec::new();
    while flags.last() != Some(&None) || flags.len() < 2 {
        if let Msg::ThreadUpdated { summary } = inbox.next().await
            && (flags.last() != Some(&summary.checks_failed))
            && (summary.checks_failed.is_some() || !flags.is_empty())
        {
            flags.push(summary.checks_failed);
        }
    }
    assert_eq!(flags, [Some(run.run_id), None]);
    drop(script);
    p.rig.stop(true).await;
    assert_eq!(note(&p.rig), 1);
}

/// S12: the workspace can turn the notification off; the inbox still says it.
#[tokio::test]
async fn s12_notification_follows_the_workspaces_switch() {
    if !isolated("s12_notification_follows_the_workspaces_switch").await {
        return;
    }
    let mut p = automatic("bad = 'exit 1'").await;
    p.settings(|s| {
        s.auto_checks = true;
        s.notify_checks_failed = false;
    })
    .await;
    let (thread, mut script) = p.thread().await;
    turn(&mut script, 1).await;
    p.wire
        .thread_when(&thread.thread_id, |t| t.checks_failed.is_some())
        .await;
    drop(script);
    p.rig.stop(true).await;
    // Any notification was posted before the daemon stopped.
    assert!(p.rig.notes().is_empty());
}

/// S12.
#[tokio::test]
async fn s12_turn_started_and_mark_read_clear() {
    if !isolated("s12_turn_started_and_mark_read_clear").await {
        return;
    }
    let mut p = automatic("bad = 'exit 1'").await;
    let (thread, mut script) = p.thread().await;
    let id = thread.thread_id;
    turn(&mut script, 1).await;
    let flagged = |t: &atrium_protocol::thread::ThreadSummary| t.checks_failed.is_some();
    p.wire.thread_when(&id, flagged).await;
    script.turn(2).await;
    p.wire.thread_when(&id, |t| !flagged(t)).await;
    script.turn_done(2).await;
    let shown = p.wire.thread_when(&id, flagged).await;
    assert_eq!(
        shown.checks_failed,
        Some(run_of(&mut p, &id, 2).await.run_id)
    );
    p.wire
        .ok(Cmd::MarkRead {
            thread_id: id.clone(),
        })
        .await;
    p.wire.thread_when(&id, |t| !flagged(t)).await;
    drop(script);
    p.rig.stop(true).await;
}

/// S12: a result that comes when the thread is already in its next turn says
/// nothing about that turn.
#[tokio::test]
async fn s12_a_late_result_for_an_old_turn_sets_nothing() {
    if !isolated("s12_a_late_result_for_an_old_turn_sets_nothing").await {
        return;
    }
    let mut p = automatic(&format!("bad = '{}; exit 1'", waits("go"))).await;
    let (thread, mut script) = p.thread().await;
    let id = thread.thread_id;
    turn(&mut script, 1).await;
    let first = run_of(&mut p, &id, 1).await.run_id;
    p.when(&first, |run| run.started_at_ms.is_some()).await;
    turn(&mut script, 2).await;
    let second = run_of(&mut p, &id, 2).await.run_id;
    open("go");
    p.finished(&first).await;
    assert_eq!(
        p.wire
            .thread_when(&id, |t| t.checks_failed.is_some())
            .await
            .checks_failed,
        Some(second)
    );
    drop(script);
    p.rig.stop(true).await;
    // Any notification was posted before the daemon stopped.
    assert_eq!(p.rig.notes().len(), 1);
}

/// §3.7: `checks: None` runs every check; a selection sets `complete` only if it names all.
#[tokio::test]
async fn run_checks_selection_and_complete() {
    if !isolated("run_checks_selection_and_complete").await {
        return;
    }
    let mut p = Project::new(
        "[checks]\nb = 'exit 1'\na = 'echo a'\nc = 'echo c'\n[checks.prepare]\ncommand = 'echo p'\ntimeout = '1m'",
    )
    .await;
    let cases = [
        (None, &["prepare", "b", "a", "c"][..], true),
        (
            Some(&["c", "a", "b"][..]),
            &["prepare", "b", "a", "c"][..],
            true,
        ),
        (Some(&["c", "a"][..]), &["prepare", "a", "c"][..], false),
        (Some(&["b"][..]), &["prepare", "b"][..], false),
    ];
    let mut last = 0;
    for (asked, ran, complete) in cases {
        let run = p.run(asked).await;
        assert_eq!(names(&run), ran, "{asked:?}");
        assert_eq!(run.complete, complete, "{asked:?}");
        assert_eq!(run.state, CheckRunState::Queued);
        assert_eq!(run.trigger, CheckTrigger::Manual);
        assert!(run.seq > last);
        last = run.seq;
        let done = p.finished(&run.run_id).await;
        assert_eq!(names(&done), ran);
        assert_eq!(done.complete, complete);
        assert_eq!(done.queued_at_ms, run.queued_at_ms);
        assert_eq!(done.cleanup, Some(Cleanup::Verified));
        assert_eq!(done.changed_during_run, Some(false));
        for result in &done.results {
            let expected = if result.name == "b" {
                FAILED
            } else {
                CheckStatus::Passed
            };
            assert_eq!(result.status, expected, "{asked:?}");
        }
    }
    // Newest first.
    let seqs: Vec<_> = p.runs().await.iter().map(|run| run.seq).collect();
    assert_eq!(seqs, [last, last - 1, last - 2, last - 3]);
    p.rig.stop(true).await;
    assert!(db(&p.rig).await.processes().await.unwrap().is_empty());
}

/// §3.4 `CancelCheckRun`, `ListCheckRuns`: every error, and both kinds of run
/// that can be cancelled.
#[tokio::test]
async fn cancel_and_list_errors() {
    if !isolated("cancel_and_list_errors").await {
        return;
    }
    let mut p = Project::new(&format!("[checks]\nslow = '{}'", waits("never"))).await;
    let cancel = |id: &str| Cmd::CancelCheckRun {
        run_id: CheckRunId(id.into()),
    };
    let list = |id: &str| Cmd::ListCheckRuns {
        worktree_id: WorktreeId(id.into()),
    };
    assert_eq!(p.wire.refused(cancel("run_x")).await, Code::Invalid);
    assert_eq!(p.wire.refused(list("../x")).await, Code::Invalid);
    assert_eq!(
        p.wire.refused(cancel("run_0000000000000001")).await,
        Code::UnknownTarget
    );
    assert_eq!(
        p.wire.refused(list("wt_0000000000000001")).await,
        Code::UnknownTarget
    );
    let running = p.run(None).await.run_id;
    let queued = p.run(None).await.run_id;
    p.when(&running, |run| {
        run.results[0].status == CheckStatus::Running
    })
    .await;
    p.wire.ok(cancel(&queued.0)).await;
    let done = p.finished(&queued).await;
    assert_eq!(outcome(&done), Some(&RunOutcome::Cancelled));
    assert_eq!(done.results[0].status, CheckStatus::Skipped);
    assert_eq!(done.started_at_ms, None);
    p.wire.ok(cancel(&running.0)).await;
    let done = p.finished(&running).await;
    assert_eq!(outcome(&done), Some(&RunOutcome::Cancelled));
    assert_eq!(done.results[0].status, CheckStatus::Cancelled);
    assert_eq!(done.cleanup, Some(Cleanup::Verified));
    for id in [&running, &queued] {
        assert_eq!(p.wire.refused(cancel(&id.0)).await, Code::Precondition);
    }
    p.rig.stop(true).await;
}

/// A run belongs to the daemon: a client that leaves changes nothing.
#[tokio::test]
async fn a_client_that_leaves_doesnt_stop_its_run() {
    if !isolated("a_client_that_leaves_doesnt_stop_its_run").await {
        return;
    }
    let mut p = Project::new(&format!("[checks]\nslow = '{}'", waits("go"))).await;
    let mut other = p.rig.dev().await;
    let run = other.ok(run_cmd(&p.tree, None)).await;
    let run: CheckRunSummary = serde_json::from_value(run).unwrap();
    drop(other);
    p.when(&run.run_id, |run| {
        run.results[0].status == CheckStatus::Running
    })
    .await;
    open("go");
    let done = p.finished(&run.run_id).await;
    assert_eq!(outcome(&done), Some(&RunOutcome::Passed));
    p.rig.stop(true).await;
}

/// Stores blocks numbered from 0, between two boots.
async fn block(p: &mut Project, resources: &[BlockedResource]) {
    p.rig.stop(true).await;
    let store = db(&p.rig).await;
    for (n, resource) in resources.iter().enumerate() {
        let block = Block {
            block_id: BlockId(format!("blk_{n:016x}")),
            resource: resource.clone(),
            kind: BlockKind::CleanupUnverified {
                message: "unverified".into(),
            },
            since_ms: 1,
        };
        store.add_block(&block).await.unwrap();
    }
    drop(store);
    p.reboot().await;
}

fn acknowledge(n: usize) -> Cmd {
    Cmd::AcknowledgeBlock {
        block_id: BlockId(format!("blk_{n:016x}")),
    }
}

/// S13: root, worktree and slot blocks each stop a real run, and only those
/// runs. A run that was queued later and finishes first shows that the held
/// one had its turn.
#[tokio::test]
async fn s13_root_worktree_and_slot_blocks_stop_real_runs() {
    if !isolated("s13_root_worktree_and_slot_blocks_stop_real_runs").await {
        return;
    }
    let rig = Rig::start().await;
    let root = repo(&rig, "main").await;
    let linked = root.parent().unwrap().join("linked");
    let path = linked.to_str().unwrap();
    git(&root, &["worktree", "add", "-b", "agent", path]).await;
    let toml = "[checks]\nok = 'pwd >> $HOME/ran'";
    let mut p = Project::on(rig, toml).await;
    // A second root of the same workspace, trusted too.
    let second = repo(&p.rig, "second").await;
    std::fs::write(second.join("atrium.toml"), toml).unwrap();
    let added = p
        .wire
        .ok(Cmd::AddRoot {
            workspace_id: p.ws.workspace_id.clone(),
            path: second.to_str().unwrap().into(),
        })
        .await;
    let added: WorkspaceSummary = serde_json::from_value(added).unwrap();
    let second_root = added.roots[1].root_id.clone();
    p.wire
        .ok(Cmd::TrustConfig {
            workspace_id: p.ws.workspace_id.clone(),
            root_id: second_root.clone(),
            sha256: common::sha256_hex(toml),
        })
        .await;
    p.settings(|s| s.runner_slots = 2).await;
    let trees = view(&p.rig).await.trees;
    let tree = |path: &std::path::Path| {
        let path = path.to_str().unwrap();
        let found = trees.iter().find(|tree| tree.path == path).unwrap();
        found.worktree_id.clone()
    };
    let (main, linked, second) = (tree(&root), tree(&linked), tree(&second));
    let start = async |p: &mut Project, tree: &WorktreeId| -> CheckRunSummary {
        serde_json::from_value(p.wire.ok(run_cmd(tree, None)).await).unwrap()
    };
    let passed = async |p: &mut Project, run: &CheckRunSummary| {
        let ended = |run: &CheckRunSummary| outcome(run).is_some();
        let done = run_when(&mut p.wire, &run.worktree_id, &run.run_id, ended).await;
        assert_eq!(outcome(&done), Some(&RunOutcome::Passed));
        done.slot
    };
    let ran = || std::fs::read_to_string(home("ran")).unwrap_or_default();

    // (the block, what it stops, what it doesn't)
    let root_id = p.ws.roots[0].root_id.clone();
    for (resource, held, free) in [
        (
            BlockedResource::Root { root_id },
            vec![&main, &linked],
            &second,
        ),
        (
            BlockedResource::Worktree {
                worktree_id: linked.clone(),
            },
            vec![&linked],
            &main,
        ),
    ] {
        block(&mut p, std::slice::from_ref(&resource)).await;
        let before = ran().lines().count();
        let mut waiting = Vec::new();
        for tree in held {
            waiting.push(start(&mut p, tree).await);
        }
        let later = start(&mut p, free).await;
        passed(&mut p, &later).await;
        for run in &waiting {
            let now = runs(&mut p.wire, &run.worktree_id).await.remove(0);
            assert_eq!(now.state, CheckRunState::Queued, "{resource:?}");
        }
        assert_eq!(ran().lines().count(), before + 1, "{resource:?}");
        p.wire.ok(acknowledge(0)).await;
        for run in &waiting {
            passed(&mut p, run).await;
        }
    }

    // A blocked slot isn't used. With no other, the run waits.
    let slot = BlockedResource::Slot {
        workspace_id: p.ws.workspace_id.clone(),
        slot: 0,
    };
    block(&mut p, &[slot]).await;
    let run = start(&mut p, &main).await;
    assert_eq!(passed(&mut p, &run).await, Some(1));
    p.settings(|s| s.runner_slots = 1).await;
    let before = ran().lines().count();
    let run = start(&mut p, &main).await;
    // Other commands take the same lock as the question whether it may start.
    for _ in 0..3 {
        p.settings(|s| s.runner_slots = 1).await;
    }
    let now = runs(&mut p.wire, &main).await.remove(0);
    assert_eq!(now.state, CheckRunState::Queued);
    assert_eq!(ran().lines().count(), before);
    p.wire.ok(acknowledge(0)).await;
    assert_eq!(passed(&mut p, &run).await, Some(0));
    p.rig.stop(true).await;
}

/// S13: a run held by several blocks starts once the last one is gone.
#[tokio::test]
async fn a_blocked_run_waits_for_every_block_on_it() {
    if !isolated("a_blocked_run_waits_for_every_block_on_it").await {
        return;
    }
    let mut p = Project::new("[checks]\nok = 'true'").await;
    let resources = [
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
    ];
    block(&mut p, &resources).await;
    let run = p.run(None).await;
    for n in 0..resources.len() {
        p.settings(|s| s.runner_slots = 1).await;
        assert_eq!(p.runs().await[0].state, CheckRunState::Queued, "{n}");
        p.wire.ok(acknowledge(n)).await;
    }
    let done = p.finished(&run.run_id).await;
    assert_eq!(outcome(&done), Some(&RunOutcome::Passed));
    p.rig.stop(true).await;
}

/// A drain, with a turn and a run going on and another run queued. Returns the
/// stored runs, newest first.
async fn drain(toml: &str) -> Vec<CheckRunSummary> {
    let mut p = Project::new(toml).await;
    let (thread, mut script) = p.thread().await;
    script.turn(1).await;
    p.wire
        .thread_when(&thread.thread_id, |t| {
            t.state == atrium_protocol::thread::ThreadState::Running
        })
        .await;
    let running = p.run(None).await.run_id;
    p.run(None).await;
    common::until(|| home("started").exists()).await;
    let mut feed = p.rig.dev().await;
    snapshot(&mut feed).await;
    p.rig.daemon.as_ref().unwrap().stop(false);
    assert_eq!(p.refused(None).await, Code::Busy);
    open("go");
    common::soon(async {
        loop {
            if let Msg::CheckRunUpdated { run } = feed.next().await
                && run.run_id == running
                && outcome(&run).is_some()
            {
                return;
            }
        }
    })
    .await;
    // The last turn ends, and the daemon with it.
    script.turn_done(1).await;
    drop(script);
    common::soon(p.rig.daemon.take().unwrap().stopped()).await;
    db(&p.rig).await.runs(&p.tree).await.unwrap()
}

/// While the daemon waits for its turns, a run that has started goes on and a
/// queued one doesn't start.
#[tokio::test]
async fn draining_lets_a_run_finish_and_starts_no_other() {
    if !isolated("draining_lets_a_run_finish_and_starts_no_other").await {
        return;
    }
    let one = format!("[checks]\none = 'echo >> $HOME/started; {}'", waits("go"));
    let runs = drain(&one).await;
    assert_eq!(outcome(&runs[1]), Some(&RunOutcome::Passed));
    assert_eq!(outcome(&runs[0]), Some(&RunOutcome::Interrupted));
    assert_eq!(runs[0].started_at_ms, None);
    assert_eq!(std::fs::read(home("started")).unwrap(), b"\n");
}

/// The same with a second check, whose process the recorder has to admit
/// while draining, and that of the last fingerprint.
#[tokio::test]
async fn draining_lets_a_run_start_its_next_check() {
    if !isolated("draining_lets_a_run_start_its_next_check").await {
        return;
    }
    let two = format!(
        "[checks]\none = 'echo >> $HOME/started; {}'\ntwo = 'true'",
        waits("go")
    );
    let runs = drain(&two).await;
    assert_eq!(outcome(&runs[1]), Some(&RunOutcome::Passed));
    assert_eq!(runs[1].changed_during_run, Some(false));
    assert_eq!(outcome(&runs[0]), Some(&RunOutcome::Interrupted));
}

/// S2, S13: while the store can't be written nothing starts, the end of a
/// run that was already going is kept, and both go on by themselves.
#[tokio::test]
async fn full_storage_holds_runs_and_keeps_their_ends() {
    if !isolated("full_storage_holds_runs_and_keeps_their_ends").await {
        return;
    }
    let ran = format!("[checks]\nslow = 'echo >> $HOME/ran; {}'", waits("go"));
    let mut p = Project::new(&ran).await;
    let running = p.run(None).await.run_id;
    let queued = p.run(None).await.run_id;
    // Not its status, which is stored before its process starts.
    wait("the check's first line", || home("ran").exists()).await;
    p.rig.free_bytes.store(0, Ordering::Relaxed);
    assert_eq!(p.refused(None).await, Code::StorageReadOnly);
    open("go");
    // The check's own result can't be stored: the run says no more than it
    // knows, and doesn't stay open.
    let done = p.finished(&running).await;
    assert_eq!(outcome(&done), Some(&RunOutcome::Interrupted));
    assert_eq!(done.results[0].status, CheckStatus::Passed);
    let waiting = p.when(&queued, |_| true).await;
    assert_eq!(waiting.state, CheckRunState::Queued);
    assert_eq!(std::fs::read(home("ran")).unwrap(), b"\n");
    p.rig.free_bytes.store(u64::MAX, Ordering::Relaxed);
    let done = p.finished(&queued).await;
    assert_eq!(outcome(&done), Some(&RunOutcome::Passed));
    p.rig.stop(true).await;
}

/// A stop isn't a cancel: nobody cancelled the runs.
#[tokio::test]
async fn a_stop_interrupts_runs_and_leaves_no_process() {
    if !isolated("a_stop_interrupts_runs_and_leaves_no_process").await {
        return;
    }
    let mut p = Project::new(&format!(
        "[checks]\nslow = 'echo $$ > $HOME/pid.part; mv $HOME/pid.part $HOME/pid; {}'",
        waits("never")
    ))
    .await;
    let running = p.run(None).await.run_id;
    let queued = p.run(None).await.run_id;
    common::until(|| home("pid").exists()).await;
    let pid = std::fs::read_to_string(home("pid")).unwrap();
    let pid = pid.trim().parse().unwrap();
    p.rig.stop(true).await;
    assert_eq!(atrium_host::supervise::identify(pid).unwrap(), None);
    let store = db(&p.rig).await;
    assert!(store.open_runs().await.unwrap().is_empty());
    assert!(store.processes().await.unwrap().is_empty());
    assert!(store.blocks().await.unwrap().is_empty());
    let runs = store.runs(&p.tree).await.unwrap();
    assert_eq!(runs.len(), 2);
    for run in &runs {
        assert_eq!(outcome(run), Some(&RunOutcome::Interrupted));
    }
    assert_eq!(runs[0].run_id, queued);
    assert_eq!(runs[0].results[0].status, CheckStatus::Skipped);
    assert_eq!(runs[1].run_id, running);
    assert_eq!(runs[1].results[0].status, CheckStatus::Cancelled);
    assert_eq!(runs[1].cleanup, Some(Cleanup::Verified));
    drop(store);
    // Nothing starts by itself afterwards.
    p.reboot().await;
    assert_eq!(p.runs().await, runs);
    p.rig.stop(true).await;
}

/// S8: one run per slot, in a folder of this daemon and workspace; a slot of
/// somebody else's runs nothing; a resize doesn't touch what is going.
#[tokio::test]
async fn s8_slots_are_the_workspaces_own_and_can_be_resized() {
    if !isolated("s8_slots_are_the_workspaces_own_and_can_be_resized").await {
        return;
    }
    let mut p = Project::new(&format!(
        "[checks]\nslow = 'echo $ATRIUM_SHARED_DIR >> $HOME/slots; {}'",
        waits("go")
    ))
    .await;
    let slots = || -> Vec<std::path::PathBuf> {
        let text = std::fs::read_to_string(home("slots")).unwrap_or_default();
        text.lines().map(Into::into).collect()
    };
    let first = p.run(None).await.run_id;
    let second = p.run(None).await.run_id;
    common::until(|| slots().len() == 1).await;
    assert_eq!(
        p.when(&second, |_| true).await.state,
        CheckRunState::Queued,
        "one run per slot"
    );
    p.settings(|s| s.runner_slots = 2).await;
    common::until(|| slots().len() == 2).await;
    // Back to one while both are going: neither is stopped.
    p.settings(|s| s.runner_slots = 1).await;
    open("go");
    for (run, slot) in [(&first, 0), (&second, 1)] {
        let done = p.finished(run).await;
        assert_eq!(outcome(&done), Some(&RunOutcome::Passed));
        assert_eq!(done.slot, Some(slot));
    }
    let used = slots();
    assert_eq!(used[0].parent(), used[1].parent());
    assert!(used[0].ends_with("0") && used[1].ends_with("1"));
    // It stays on disk, and isn't used again.
    assert!(used[1].is_dir());
    let data = p.rig.paths.data_dir.canonicalize().unwrap();
    let marker = used[0].join(".atrium-slot");
    let text = std::fs::read_to_string(&marker).unwrap();
    assert!(text.contains(data.to_str().unwrap()) && text.contains(&p.ws.workspace_id.0));
    let third = p.run(None).await.run_id;
    assert_eq!(p.finished(&third).await.slot, Some(0));

    std::fs::write(&marker, "somebody else's\n").unwrap();
    let before = slots().len();
    let refused = p.run(None).await.run_id;
    let refused = p.finished(&refused).await;
    assert!(matches!(outcome(&refused), Some(RunOutcome::Error { .. })));
    assert_eq!(refused.results[0].status, CheckStatus::Skipped);
    assert_eq!(slots().len(), before);
    assert_eq!(std::fs::read(&marker).unwrap(), b"somebody else's\n");
    p.rig.stop(true).await;
}

/// S15: rows past the cap go with their folders; an active run never does.
#[tokio::test]
async fn s15_pruning_removes_rows_and_folders_but_no_active_run() {
    if !isolated("s15_pruning_removes_rows_and_folders_but_no_active_run").await {
        return;
    }
    let mut p = Project::new(&format!(
        "[checks]\nquick = 'echo out'\nslow = '{}'",
        waits("go")
    ))
    .await;
    p.settings(|s| s.runner_slots = 2).await;
    let active = p.run(Some(&["slow"])).await.run_id;
    let mut finished = Vec::new();
    for _ in 0..CHECK_RUNS_KEPT_PER_WORKTREE + 2 {
        let run = p.run(Some(&["quick"])).await;
        p.finished(&run.run_id).await;
        finished.push(run.run_id);
    }
    let kept = finished.split_off(2);
    let listed: Vec<_> = p.runs().await.into_iter().map(|run| run.run_id).collect();
    assert_eq!(listed[0], active);
    assert!(listed[1..].iter().eq(kept.iter().rev()));
    let logs = p.rig.paths.data_dir.join("checks");
    common::until(|| finished.iter().all(|id| !logs.join(&id.0).exists())).await;
    assert!(
        kept.iter()
            .all(|id| logs.join(&id.0).join("0.log").exists())
    );
    // Once it ends it is the oldest finished run, and goes as one.
    assert!(logs.join(&active.0).exists());
    open("go");
    common::until(|| !logs.join(&active.0).exists()).await;
    // Nor does it replace the newest run in what the worktree shows.
    let shown = view(&p.rig).await.trees.remove(0).checks.unwrap();
    assert_eq!(Some(&shown.run_id), kept.last());
    let listed: Vec<_> = p.runs().await.into_iter().map(|run| run.run_id).collect();
    assert!(listed.iter().eq(kept.iter().rev()));
    p.rig.stop(true).await;
}

/// S15: the folder of the logs is one of the paths every gate protects.
#[tokio::test]
async fn s15_agents_cant_read_check_logs() {
    use atrium_agents::{GateDecision, ToolCheck};
    use atrium_protocol::agent::ToolKind;
    use atrium_protocol::policy::ToolSubject;
    if !isolated("s15_agents_cant_read_check_logs").await {
        return;
    }
    let mut p = Project::new("[checks]\nquick = 'echo out'").await;
    let run = p.run(None).await.run_id;
    p.finished(&run).await;
    let log = p.rig.paths.data_dir.join("checks").join(&run.0);
    let line = format!("cat {}", log.join("0.log").display());
    let start = in_tree(Preset::FullAccess, &p.tree);
    p.wire.ok(start).await;
    let script = p.rig.script().await;
    let verdict = script
        .config
        .gate
        .check(&ToolCheck {
            call_id: None,
            name: "Bash".into(),
            kind: ToolKind::Execute,
            title: None,
            input: serde_json::json!({ "command": line }),
            subject: ToolSubject::Command { line, cwd: None },
            turn: 1,
        })
        .await;
    assert!(matches!(verdict, GateDecision::Deny { .. }), "{verdict:?}");
    drop(script);
    p.rig.stop(true).await;
}

/// Puts a link to another repository where `tree` was.
async fn replace(tree: &WorktreeSummary) {
    let foreign = format!("{}-foreign", tree.path);
    std::fs::create_dir(&foreign).unwrap();
    git(foreign.as_ref(), &["init", "-b", "dev"]).await;
    std::fs::rename(&tree.path, format!("{}-moved", tree.path)).unwrap();
    std::os::unix::fs::symlink(&foreign, &tree.path).unwrap();
}

/// S1, S13: a check runs in the folder that was registered or not at all,
/// whenever another one takes its place.
#[tokio::test]
async fn a_replaced_worktree_runs_no_check() {
    if !isolated("a_replaced_worktree_runs_no_check").await {
        return;
    }
    let toml = format!(
        "[checks]\none = 'echo >> $HOME/one; {}'\ntwo = 'echo >> $HOME/two'",
        waits("go")
    );
    let names = ["between", "queued", "foreign", "copied"];
    let (mut p, [between, queued, foreign, copied]) = Project::with_trees(&toml, names).await;
    let running = p.run_in(&between).await.run_id;
    let waiting = p.run_in(&queued).await.run_id;
    wait("the first check", || home("one").exists()).await;
    replace(&between).await;
    replace(&queued).await;
    open("go");
    let done = p.finished_in(&between, &running).await;
    assert!(matches!(outcome(&done), Some(RunOutcome::Error { .. })));
    // The other repository isn't what it is compared with.
    assert_eq!(done.changed_during_run, None);
    assert_eq!(done.results[0].status, CheckStatus::Passed);
    assert!(matches!(done.results[1].status, CheckStatus::Error { .. }));
    let done = p.finished_in(&queued, &waiting).await;
    assert!(matches!(outcome(&done), Some(RunOutcome::Error { .. })));
    let skipped = |result: &CheckResult| result.status == CheckStatus::Skipped;
    assert!(done.results.iter().all(skipped));

    // Asked for once it is replaced: by a folder that isn't a worktree, and
    // by one that says it is another worktree of the same repository.
    replace(&foreign).await;
    let git_file = |path: &str| std::path::Path::new(path).join(".git");
    let moved = format!("{}-moved", between.path);
    std::fs::copy(git_file(&moved), git_file(&copied.path)).unwrap();
    for tree in [&foreign, &copied] {
        let refused = p.wire.refused(run_cmd(&tree.worktree_id, None)).await;
        assert_eq!(refused, Code::Precondition);
        assert!(runs(&mut p.wire, &tree.worktree_id).await.is_empty());
    }
    assert_eq!(std::fs::read(home("one")).unwrap(), b"\n");
    assert!(!home("two").exists());
    // The next run of another worktree isn't in its way.
    let main = p.run(None).await.run_id;
    assert_eq!(outcome(&p.finished(&main).await), Some(&RunOutcome::Passed));
    p.rig.stop(true).await;
}

/// The same for a folder that git itself takes for the worktree, between two
/// checks. Only a look at which folder it is tells.
#[tokio::test]
async fn a_worktree_made_again_during_a_run_gets_no_further_check() {
    if !isolated("a_worktree_made_again_during_a_run_gets_no_further_check").await {
        return;
    }
    let toml = format!(
        "[checks]\none = 'echo >> $HOME/one; {}'\ntwo = 'echo >> $HOME/two'",
        waits("go")
    );
    let (mut p, [tree]) = Project::with_trees(&toml, ["again"]).await;
    let run = p.run_in(&tree).await.run_id;
    wait("the first check", || home("one").exists()).await;
    let moved = format!("{}-moved", tree.path);
    std::fs::rename(&tree.path, &moved).unwrap();
    std::fs::create_dir(&tree.path).unwrap();
    let git_file = |path: &str| std::path::Path::new(path).join(".git");
    std::fs::copy(git_file(&moved), git_file(&tree.path)).unwrap();
    open("go");
    let done = p.finished_in(&tree, &run).await;
    assert_eq!(done.results[0].status, CheckStatus::Passed);
    let refused = &done.results[1].status;
    assert!(
        matches!(refused, CheckStatus::Error { message } if message.contains("replaced")),
        "{refused:?}"
    );
    assert!(!home("two").exists());
    assert_eq!(done.changed_during_run, None);
    p.rig.stop(true).await;
}

/// The run in slot 1 can read the new checkout. Its presence doesn't
/// authorize the closing fingerprint of the run in slot 0.
#[tokio::test]
async fn a_fingerprint_belongs_to_one_run_even_in_the_same_worktree() {
    if !isolated("a_fingerprint_belongs_to_one_run_even_in_the_same_worktree").await {
        return;
    }
    let mut p = Project::new(&format!(
        "[checks]\nold = 'touch $HOME/old; {}'\nnew = 'touch $HOME/new; {}'",
        waits("first"),
        waits("second")
    ))
    .await;
    p.settings(|s| s.runner_slots = 2).await;
    let old = p.run(Some(&["old"])).await.run_id;
    wait("old checkout", || home("old").exists()).await;
    let moved = p.path.with_file_name("moved");
    std::fs::rename(&p.path, &moved).unwrap();
    std::fs::create_dir(&p.path).unwrap();
    for file in [".git", "atrium.toml"] {
        std::fs::rename(moved.join(file), p.path.join(file)).unwrap();
    }
    let calls = home("calls");
    let filter = format!("echo >> '{}'; cat", calls.display());
    git(&p.path, &["config", "filter.count.clean", &filter]).await;
    std::fs::write(p.path.join(".git/info/attributes"), "marker filter=count\n").unwrap();
    std::fs::write(p.path.join("marker"), "new").unwrap();
    let new = p.run(Some(&["new"])).await.run_id;
    wait("new checkout", || home("new").exists()).await;
    let before = std::fs::read(&calls).unwrap();
    assert!(!before.is_empty());
    open("first");
    let done = p.finished(&old).await;
    assert_eq!(std::fs::read(&calls).unwrap(), before);
    assert_eq!(done.changed_during_run, None);
    open("second");
    assert_eq!(p.finished(&new).await.changed_during_run, Some(false));
    assert!(std::fs::read(calls).unwrap().len() > before.len());
    p.rig.stop(true).await;
}

/// S8: the same for the build slot, which the runner verifies only before the
/// run's first fingerprint.
#[tokio::test]
async fn a_replaced_slot_runs_no_check() {
    if !isolated("a_replaced_slot_runs_no_check").await {
        return;
    }
    let mut p = Project::new(&format!(
        "[checks]\none = 'echo $ATRIUM_SHARED_DIR > $HOME/part; mv $HOME/part $HOME/slot; {}'\n\
         two = 'touch $ATRIUM_SHARED_DIR/ran'",
        waits("go")
    ))
    .await;
    let run = p.run(None).await.run_id;
    wait("the first check", || home("slot").exists()).await;
    let slot = std::fs::read_to_string(home("slot")).unwrap();
    let slot = std::path::Path::new(slot.trim());
    let (moved, foreign) = (slot.with_file_name("moved"), home("foreign"));
    std::fs::rename(slot, &moved).unwrap();
    std::fs::create_dir(&foreign).unwrap();
    std::fs::copy(moved.join(".atrium-slot"), foreign.join(".atrium-slot")).unwrap();
    std::os::unix::fs::symlink(&foreign, slot).unwrap();
    open("go");
    let done = p.finished(&run).await;
    assert!(matches!(outcome(&done), Some(RunOutcome::Error { .. })));
    assert!(matches!(done.results[1].status, CheckStatus::Error { .. }));
    assert!(!foreign.join("ran").exists());
    std::fs::remove_file(slot).unwrap();
    std::fs::rename(&moved, slot).unwrap();
    let run = p.run(None).await.run_id;
    assert_eq!(outcome(&p.finished(&run).await), Some(&RunOutcome::Passed));
    assert!(slot.join("ran").exists());
    p.rig.stop(true).await;
}

#[tokio::test]
async fn a_linked_or_writable_slots_root_stops_the_next_check() {
    if !isolated("a_linked_or_writable_slots_root_stops_the_next_check").await {
        return;
    }
    use std::os::unix::fs::{PermissionsExt, symlink};
    for link in [true, false] {
        let mut p = Project::new(&format!(
            "[checks]\none = 'echo $ATRIUM_SHARED_DIR > $HOME/part; mv $HOME/part $HOME/slot; {}'\n\
             two = 'touch $ATRIUM_SHARED_DIR/ran'",
            waits("go")
        ))
        .await;
        let run = p.run(None).await.run_id;
        wait("the first check", || home("slot").exists()).await;
        let path = std::fs::read_to_string(home("slot")).unwrap();
        let slot = std::path::Path::new(path.trim());
        let root = slot.ancestors().nth(2).unwrap();
        let moved = root.with_file_name("moved");
        if link {
            std::fs::rename(root, &moved).unwrap();
            symlink(&moved, root).unwrap();
        } else {
            std::fs::set_permissions(root, std::fs::Permissions::from_mode(0o777)).unwrap();
        }
        open("go");
        let done = p.finished(&run).await;
        assert!(
            matches!(done.results[1].status, CheckStatus::Error { .. }),
            "{done:?}"
        );
        assert!(!slot.join("ran").exists());
        p.rig.stop(true).await;
        for file in ["go", "slot"] {
            std::fs::remove_file(home(file)).unwrap();
        }
    }
}

/// S2: the first fingerprint can take a minute. What the user decides while it
/// is taken counts: nothing has started yet.
#[tokio::test]
async fn a_decision_during_the_first_fingerprint_counts() {
    if !isolated("a_decision_during_the_first_fingerprint_counts").await {
        return;
    }
    let mut p = automatic("ran = 'echo >> $HOME/ran'").await;
    // Git gives a changed file to a filter before it hashes it.
    std::fs::write(p.path.join("held"), "one\n").unwrap();
    git(&p.path, &["add", "held"]).await;
    git(&p.path, &["commit", "-m", "held"]).await;
    let (filtering, go) = (home("filtering"), home("filter"));
    let filter = format!(
        "echo \"$GIT_INDEX_FILE\" >> '{}'; while test -d '{}' && ! test -e '{}'; do sleep 0.02; done; cat",
        filtering.display(),
        home("").display(),
        go.display()
    );
    git(&p.path, &["config", "filter.hold.clean", &filter]).await;
    std::fs::write(p.path.join(".git/info/attributes"), "held filter=hold\n").unwrap();
    std::fs::write(p.path.join("held"), "two, and longer\n").unwrap();

    let run = p.run(None).await.run_id;
    wait("the first fingerprint", || filtering.exists()).await;
    let queued = p.when(&run, |_| true).await;
    assert_eq!(queued.state, CheckRunState::Queued);
    p.trust(
        "[checks]\nother = 'echo >> $HOME/other'\nbarrier = 'true'\n\
         [checks.policy]\nrun_after = \"turn\"",
    )
    .await;
    open("filter");
    let done = p.finished(&run).await;
    let Some(RunOutcome::Error { message }) = outcome(&done) else {
        panic!("{done:?}");
    };
    assert!(message.contains("configuration changed"), "{message}");
    assert_eq!(done.results[0].status, CheckStatus::Skipped);

    // A complete run through the same slot puts both its fingerprints
    // after the refused run. Only the latter's opening one was allowed.
    let barrier = p.run(Some(&["barrier"])).await.run_id;
    assert_eq!(
        outcome(&p.finished(&barrier).await),
        Some(&RunOutcome::Passed)
    );
    let fingerprints = || {
        let calls = std::fs::read_to_string(&filtering).unwrap();
        calls
            .lines()
            .collect::<std::collections::HashSet<_>>()
            .len()
    };
    assert_eq!(fingerprints(), 3);
    std::fs::remove_file(&go).unwrap();
    std::fs::remove_file(&filtering).unwrap();
    let (thread, mut script) = p.thread().await;
    turn(&mut script, 1).await;
    let run = run_of(&mut p, &thread.thread_id, 1).await.run_id;
    wait("the second fingerprint", || filtering.exists()).await;
    p.settings(|s| s.auto_checks = false).await;
    open("filter");
    let done = p.finished(&run).await;
    assert_eq!(outcome(&done), Some(&RunOutcome::Cancelled));
    assert_eq!(done.results[0].status, CheckStatus::Skipped);
    assert!(!home("ran").exists() && !home("other").exists());

    let run = p.run(None).await.run_id;
    assert_eq!(outcome(&p.finished(&run).await), Some(&RunOutcome::Passed));
    assert!(home("other").exists());
    assert_eq!(fingerprints(), 3);
    drop(script);
    p.rig.stop(true).await;
}

/// S2, S9: off means off, for the automatic runs that already wait too.
#[tokio::test]
async fn turning_automatic_checks_off_cancels_the_ones_that_wait() {
    if !isolated("turning_automatic_checks_off_cancels_the_ones_that_wait").await {
        return;
    }
    let mut p = automatic(&format!("slow = 'echo >> $HOME/ran; {}'", waits("go"))).await;
    let (thread, mut script) = p.thread().await;
    turn(&mut script, 1).await;
    let running = run_of(&mut p, &thread.thread_id, 1).await.run_id;
    wait("the running check", || home("ran").exists()).await;
    turn(&mut script, 2).await;
    let waiting = run_of(&mut p, &thread.thread_id, 2).await.run_id;
    let manual = p.run(None).await.run_id;
    p.settings(|s| s.auto_checks = false).await;
    // At once: the slot is still taken.
    let done = p.finished(&waiting).await;
    assert_eq!(outcome(&done), Some(&RunOutcome::Cancelled));
    let state = p.when(&manual, |_| true).await.state;
    assert_eq!(state, CheckRunState::Queued);
    open("go");
    // Neither the one that had started nor the user's own is touched.
    for run in [&running, &manual] {
        assert_eq!(outcome(&p.finished(run).await), Some(&RunOutcome::Passed));
    }
    assert_eq!(std::fs::read(home("ran")).unwrap(), b"\n\n");
    drop(script);
    p.rig.stop(true).await;
}

/// S14: over its cap, an input is `Invalid`, whatever else is wrong with it.
#[tokio::test]
async fn what_is_too_long_is_invalid_first() {
    if !isolated("what_is_too_long_is_invalid_first").await {
        return;
    }
    let longest = "a".repeat(MAX_CHECK_NAME_BYTES);
    let longer = "a".repeat(MAX_CHECK_NAME_BYTES + 1);
    let mut p = Project::new(&format!("[checks]\n{longest} = 'true'")).await;
    let missing = WorktreeId("wt_0000000000000000".into());
    assert_eq!(
        p.wire.refused(run_cmd(&missing, None)).await,
        Code::UnknownTarget
    );
    for names in [
        vec![],
        vec![longest.as_str(); MAX_CHECKS_PER_ROOT + 1],
        vec![longer.as_str()],
    ] {
        assert_eq!(
            p.wire.refused(run_cmd(&missing, Some(&names))).await,
            Code::Invalid
        );
        assert_eq!(p.refused(Some(&names)).await, Code::Invalid);
    }
    let too_long = Cmd::RunChecks {
        worktree_id: missing,
        checks: None,
        thread_id: Some(ThreadId("x".repeat(MAX_TEXT_BYTES + 1))),
    };
    assert_eq!(p.wire.refused(too_long).await, Code::Invalid);
    let thread = |p: &Project, length| Cmd::RunChecks {
        worktree_id: p.tree.clone(),
        checks: None,
        thread_id: Some(ThreadId("t".repeat(length))),
    };
    for trusted in [true, false] {
        if !trusted {
            p.write("[checks]\nother = 'true'");
        }
        assert_eq!(p.refused(Some(&[&longer])).await, Code::Invalid);
        let too_long = thread(&p, MAX_TEXT_BYTES + 1);
        assert_eq!(p.wire.refused(too_long).await, Code::Invalid);
        let unknown = thread(&p, MAX_TEXT_BYTES);
        assert_eq!(p.wire.refused(unknown).await, Code::UnknownThread);
        if trusted {
            let run = p.run(Some(&[&longest])).await.run_id;
            assert_eq!(outcome(&p.finished(&run).await), Some(&RunOutcome::Passed));
        } else {
            assert_eq!(p.refused(Some(&[&longest])).await, Code::Untrusted);
        }
    }
    p.rig.stop(true).await;
}

/// S12: two threads share a worktree and runs end in any order. Only the
/// newest verdict counts, also once its row is pruned; what isn't a verdict
/// changes nothing; and a flag outlives a restart, but not its run.
#[tokio::test]
async fn s12_the_newest_verdict_counts_in_any_order() {
    if !isolated("s12_the_newest_verdict_counts_in_any_order").await {
        return;
    }
    // A run that finds `slow` takes it, is slow and fails. The others are
    // quick, and pass unless `bad` is there.
    let mut p = automatic(&format!(
        "all = 'if rm $HOME/slow 2>/dev/null; then {}; exit 1; fi; ! test -e $HOME/bad'\n\
         quick = 'true'\nhold = 'if test -e $HOME/hold; then {}; fi'",
        waits("go"),
        waits("release")
    ))
    .await;
    let settings = async |p: &mut Project, slots| {
        p.settings(|s| {
            s.auto_checks = true;
            s.notify_checks_failed = true;
            s.runner_slots = slots;
        })
        .await;
    };
    settings(&mut p, 2).await;
    let (a, mut script_a) = p.thread().await;
    let (b, mut script_b) = p.thread().await;
    let (a, b) = (a.thread_id, b.thread_id);
    let flag = async |p: &mut Project, id: &ThreadId| p.wire.thread(id).await.checks_failed;

    for (number, pruned) in [(1, false), (2, true)] {
        open("slow");
        turn(&mut script_a, number).await;
        let slow = run_of(&mut p, &a, number).await.run_id;
        wait("the slow run", || !home("slow").exists()).await;
        turn(&mut script_b, number).await;
        let newer = run_of(&mut p, &b, number).await.run_id;
        assert_eq!(
            outcome(&p.finished(&newer).await),
            Some(&RunOutcome::Passed)
        );
        if !pruned {
            open("go");
            let slow = p.finished(&slow).await;
            assert_eq!(outcome(&slow), Some(&RunOutcome::Failed));
            std::fs::remove_file(home("go")).unwrap();
            continue;
        }
        // The newer verdict's row goes before the older run ends.
        for _ in 0..CHECK_RUNS_KEPT_PER_WORKTREE {
            let run = p.run(Some(&["quick"])).await.run_id;
            p.finished(&run).await;
        }
        assert!(p.runs().await.iter().all(|run| run.run_id != newer));
        open("go");
        // It is the oldest, so its end prunes it, and nothing else says it
        // ended.
        let listed = async |p: &mut Project| p.runs().await.iter().any(|run| run.run_id == slow);
        common::soon(async {
            while listed(&mut p).await {
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
        })
        .await;
    }

    // This one is a failure that counts, of the thread whose turn it was.
    open("bad");
    turn(&mut script_b, 3).await;
    let failed = run_of(&mut p, &b, 3).await.run_id;
    let shown = p.wire.thread_when(&b, |t| t.checks_failed.is_some()).await;
    assert_eq!(shown.checks_failed, Some(failed.clone()));
    assert_eq!(flag(&mut p, &a).await, None, "an older run's failure");

    // A superseded run and a cancelled one are no verdicts.
    settings(&mut p, 1).await;
    open("hold");
    let holding = p.run(Some(&["hold"])).await.run_id;
    p.when(&holding, |run| run.started_at_ms.is_some()).await;
    turn(&mut script_a, 3).await;
    let replaced = run_of(&mut p, &a, 3).await.run_id;
    turn(&mut script_a, 4).await;
    let cancelled = run_of(&mut p, &a, 4).await.run_id;
    let by = cancelled.clone();
    assert_eq!(
        outcome(&p.finished(&replaced).await),
        Some(&RunOutcome::Superseded { by })
    );
    let cancel = Cmd::CancelCheckRun {
        run_id: cancelled.clone(),
    };
    p.wire.ok(cancel).await;
    assert_eq!(
        outcome(&p.finished(&cancelled).await),
        Some(&RunOutcome::Cancelled)
    );
    open("release");
    p.finished(&holding).await;
    assert_eq!(flag(&mut p, &a).await, None);
    assert_eq!(flag(&mut p, &b).await, Some(failed.clone()));

    drop((script_a, script_b));
    p.rig.stop(true).await;
    let notes: Vec<_> = p
        .rig
        .notes()
        .into_iter()
        .map(|note| note.thread_id)
        .collect();
    assert!(notes.iter().eq([&b]), "{notes:?}");
    p.reboot().await;
    assert_eq!(flag(&mut p, &a).await, None);
    assert_eq!(flag(&mut p, &b).await, Some(failed.clone()));
    // Runs of one check aren't verdicts, but they push the failed one out.
    while p.runs().await.iter().any(|run| run.run_id == failed) {
        let run = p.run(Some(&["quick"])).await.run_id;
        p.finished(&run).await;
    }
    p.wire.thread_when(&b, |t| t.checks_failed.is_none()).await;
    p.rig.stop(true).await;
}

/// S2: of several turns, only the newest one's run stays queued.
#[tokio::test]
async fn a_newer_turn_supersedes_the_queued_run_of_an_older_one() {
    if !isolated("a_newer_turn_supersedes_the_queued_run_of_an_older_one").await {
        return;
    }
    let mut p = automatic(&format!("slow = '{}'", waits("go"))).await;
    let (thread, mut script) = p.thread().await;
    let id = thread.thread_id;
    let running = p.run(None).await.run_id;
    p.when(&running, |run| run.started_at_ms.is_some()).await;
    turn(&mut script, 1).await;
    let old = run_of(&mut p, &id, 1).await.run_id;
    turn(&mut script, 2).await;
    let new = run_of(&mut p, &id, 2).await.run_id;
    let old = p.finished(&old).await;
    assert_eq!(
        outcome(&old),
        Some(&RunOutcome::Superseded { by: new.clone() })
    );
    // A turn the agent didn't complete asks for nothing.
    script.turn(3).await;
    script
        .emit(AgentEvent::TurnCompleted {
            turn: 3,
            outcome: TurnOutcome::Interrupted,
            usage: None,
        })
        .await;
    open("go");
    assert_eq!(outcome(&p.finished(&new).await), Some(&RunOutcome::Passed));
    assert_eq!(p.runs().await.len(), 3);
    drop(script);
    p.rig.stop(true).await;
}
