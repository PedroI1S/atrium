//! What can't be arranged through the socket.
use atrium_host::supervise::ProcessRecorder;

use super::*;
use crate::blocks::Recorder;
use crate::checks::tests::{Bench, git, isolated, stop};
use crate::workspaces::tests::{at_once, registered, start, with_git};

/// S14: after `DeadlineExceeded` nothing starts, though the store was only
/// slow, and what is stored says so. An operation that was accepted in time
/// is answered in time, however long the rest takes.
#[tokio::test]
async fn deadline_wins_during_initial_store() {
    if !isolated("git_ops::tests::deadline_wins_during_initial_store").await {
        return;
    }
    let late = async |kind| {
        let bench = Bench::new("[checks]\nx = 'true'").await;
        let inner = bench.inner();
        let (main, linked) = (Path::new(&bench.main.path), Path::new(&bench.linked.path));
        git(linked, &["commit", "--allow-empty", "-m", "ahead"]);
        let url = format!("file://{}", main.join(".git").display());
        git(main, &["remote", "add", "origin", &url]);
        let worktree_id = bench.linked.worktree_id.clone();
        let prepared = async |prepare| {
            let preview = command(inner, prepare).await.unwrap();
            serde_json::from_value(preview["preview_id"].clone()).unwrap()
        };
        let long = match kind {
            GitOpKind::Commit => DaemonCommand::Commit {
                worktree_id,
                request: CommitRequest {
                    files: vec![FileId("61".into())],
                    message: "a message".into(),
                    expected_head: None,
                },
            },
            GitOpKind::PullRequest => DaemonCommand::CreatePullRequest {
                worktree_id,
                request: PullRequestRequest {
                    base: "dev".into(),
                    title: "a title".into(),
                    body: String::new(),
                    draft: false,
                },
            },
            GitOpKind::Push => DaemonCommand::Push {
                preview_id: prepared(DaemonCommand::PreparePush {
                    worktree_id,
                    remote: None,
                })
                .await,
            },
            GitOpKind::Merge => DaemonCommand::Merge {
                preview_id: prepared(DaemonCommand::PrepareMerge {
                    worktree_id,
                    into: "dev".into(),
                    mode: MergeMode::NoFf,
                })
                .await,
            },
        };
        let held = bench.gates.after("put_git_op");
        let answer = tokio::join!(command(inner, long), held.reached()).0;
        assert_eq!(answer, Err(deadline()), "{kind:?}");
        bench.gates.clear("put_git_op");
        // What a crash would find now, and what there is at the end: the
        // command has Edit until then.
        let outcome = async || {
            let mut ops = inner.ws.store.git_ops().await.unwrap();
            assert_eq!(ops.len(), 1);
            ops.remove(0).state
        };
        let never = GitOpState::Finished {
            outcome: refused(ErrorCode::Busy, "It was never started"),
        };
        assert_eq!(outcome().await, never, "{kind:?}");
        drop(held);
        drop(inner.ws.edit(inner).await.unwrap());
        assert_eq!(outcome().await, never, "{kind:?}");
        let unused = |p: &Preview| !p.used;
        assert!(locked(&inner.ws.git_ops.previews).values().all(unused));
        assert_eq!(running(inner), 0);
        stop(bench.daemon).await;
    };
    let accepted = async {
        let temp = tempfile::tempdir_in("/tmp").unwrap();
        let daemon = start(temp.path()).await;
        let go = Arc::new(Notify::new());
        let rest = go.clone();
        let answer = run_decided(&daemon.inner, move |inner, decision| async move {
            decision.accept(&inner, json!("accepted"))?;
            rest.notified().await;
            Ok(Value::Null)
        });
        let answer = tokio::time::timeout(2 * COMMAND_DEADLINE, answer).await;
        assert_eq!(answer.unwrap(), Ok(json!("accepted")));
        go.notify_one();
        stop(daemon).await;
    };
    tokio::join!(
        late(GitOpKind::Commit),
        late(GitOpKind::Push),
        late(GitOpKind::Merge),
        late(GitOpKind::PullRequest),
        accepted,
    );
}

/// S13: what asks in the main checkout for a linked worktree is recorded with
/// main, so its blocks are main's, and lifting the root's leaves the other.
#[tokio::test]
async fn merge_probe_blocks_main() {
    if !isolated("git_ops::tests::merge_probe_blocks_main").await {
        return;
    }
    let bench = Bench::new("[checks]\nx = 'true'").await;
    let inner = bench.inner();
    let worktree_id = bench.linked.worktree_id.clone();
    // The checkouts that the command's processes are recorded with.
    let asked = async |cmd| {
        let mut owners = Vec::new();
        let mut held = bench.gates.after("process_intent");
        let answer = async {
            match cmd {
                DaemonCommand::PrepareMerge { .. } => command(inner, cmd).await,
                _ => worktrees::command(inner, cmd).await,
            }
        };
        tokio::pin!(answer);
        loop {
            tokio::select! {
                answer = &mut answer => {
                    answer.unwrap();
                    bench.gates.clear("process_intent");
                    return owners;
                }
                () = held.reached() => {
                    let rows = inner.ws.store.processes().await.unwrap();
                    assert_eq!(rows.len(), 1);
                    owners.push(rows[0].owner.clone());
                    held = bench.gates.after("process_intent");
                }
            }
        }
    };
    let main = &bench.main.worktree_id;
    let with = |owner: &ProcessOwner, id: &WorktreeId| matches!(owner, ProcessOwner::Git { worktree: Some(w), .. } if w == id);
    let merge = asked(DaemonCommand::PrepareMerge {
        worktree_id: worktree_id.clone(),
        into: "dev".into(),
        mode: MergeMode::NoFf,
    })
    .await;
    assert!(merge.len() > 1 && merge.iter().all(|o| with(o, main)));
    let base = asked(DaemonCommand::SetWorktreeBase {
        worktree_id: worktree_id.clone(),
        base: "dev".into(),
    })
    .await;
    assert!(!base.is_empty() && base.iter().all(|o| with(o, main)));
    let refresh = DaemonCommand::RefreshWorktree {
        worktree_id: worktree_id.clone(),
    };
    let refresh = asked(refresh).await;
    assert!(with(&refresh[0], main), "the list of the worktrees");
    let status = &refresh[1..];
    assert!(!status.is_empty() && status.iter().all(|o| with(o, &worktree_id)));

    // What is blocked if nobody knows what became of it.
    let recorder = Recorder::new(inner, None);
    let id = recorder.intent(&merge[0]).await.unwrap();
    recorder.unverified(id, "unverified").await;
    let blocks = inner.ws.store.blocks().await.unwrap();
    let on_root = blocks
        .iter()
        .find(|b| matches!(&b.resource, BlockedResource::Root { .. }));
    let root_id = bench.main.root_id.clone();
    assert_eq!(blocks.len(), 2);
    let on_main = |id: &WorktreeId| blocks::check(inner, Action::Terminal(id));
    let edit = inner.ws.edit(inner).await.unwrap();
    blocks::acknowledge(&edit, on_root.unwrap().block_id.clone())
        .await
        .unwrap();
    drop(edit);
    assert!(blocks::check(inner, Action::Write(&root_id, None)).is_ok());
    assert!(on_main(main).is_err(), "it is lifted on its own");
    assert!(on_main(&worktree_id).is_ok(), "nothing ran there");
    stop(bench.daemon).await;
}

/// S3: the preview is certainly good when it gets in the line, and certainly
/// expired when its turn comes.
#[tokio::test]
async fn a_preview_expires_in_the_line() {
    let Some(dir) = with_git("git_ops::tests::a_preview_expires_in_the_line").await else {
        return;
    };
    let daemon = start(&dir).await;
    let inner = daemon.inner.clone();
    let (root, tree) = registered(&inner, &dir.join("main")).await;
    let until = Instant::now() + COMMAND_DEADLINE;
    let guard = RootWrite::acquire(&inner, &root, None, until).await;
    let op = {
        let edit = inner.ws.edit(&inner).await.unwrap();
        let decision = Decision::new(until);
        let op = begin(&edit, &inner, &tree, GitOpKind::Push, &decision).await;
        op.unwrap()
    };
    let expires = Instant::now() + Duration::from_secs(2);
    let mut turn = Box::pin(lock_preview(&inner, &op, GIT_PUSH_TIMEOUT, expires));
    // One look at it: it has nothing to wait for before the root.
    tokio::select! {
        biased;
        _ = &mut turn => panic!("it doesn't wait"),
        () = std::future::ready(()) => {}
    }
    assert!(
        Instant::now() < expires,
        "it was good until it got in the line"
    );
    tokio::time::sleep_until(expires.into()).await;
    drop(guard);
    let ended = turn.await.map(|_| ());
    assert_eq!(ended, Err(expired("The preview has expired")));
    drop(op);
    drop(inner);
    stop(daemon).await;
}

/// The first wait of each command is within the command's deadline.
#[tokio::test]
async fn an_expired_command_doesnt_wait_for_edit() {
    let temp = tempfile::tempdir_in("/tmp").unwrap();
    let daemon = start(temp.path()).await;
    let inner = &daemon.inner;
    let edit = inner.ws.edit(inner).await.unwrap();
    let tree = || WorktreeId("wt_1111111111111111".into());
    let until = Instant::now();
    let decision = &Decision::new(until);
    let request = CommitRequest {
        files: vec![FileId("61".into())],
        message: "a message".into(),
        expected_head: None,
    };
    let late = Err(deadline());
    let committed = at_once(commit(inner, tree(), request, decision)).await;
    assert_eq!(committed, late);
    let request = PullRequestRequest {
        base: "dev".into(),
        title: "a title".into(),
        body: String::new(),
        draft: false,
    };
    let opened = at_once(pull_request(inner, tree(), request, decision)).await;
    assert_eq!(opened, late);
    assert_eq!(
        at_once(prepare_push(inner, tree(), None, until)).await,
        late
    );
    let preview = PreviewId("pv_1111111111111111".into());
    let pushed = at_once(run_preview(inner, preview, GitOpKind::Push, decision)).await;
    assert_eq!(pushed, late);
    drop(edit);
    daemon.stop(true);
    tokio::time::timeout(COMMAND_DEADLINE, daemon.stopped())
        .await
        .unwrap();
}

/// A stop ends the wait for a root by two tokens. Whichever is seen first,
/// the operation was interrupted, not refused.
#[tokio::test]
async fn a_stop_interrupts_an_operation_that_waits_for_its_root() {
    let name = "git_ops::tests::a_stop_interrupts_an_operation_that_waits_for_its_root";
    let Some(dir) = with_git(name).await else {
        return;
    };
    let daemon = start(&dir).await;
    let inner = daemon.inner.clone();
    let (root, tree) = registered(&inner, &dir.join("main")).await;
    let until = Instant::now() + COMMAND_DEADLINE;
    let guard = RootWrite::acquire(&inner, &root, None, until)
        .await
        .unwrap();
    let mut ops = Vec::new();
    for _ in 0..2 {
        let edit = inner.ws.edit(&inner).await.unwrap();
        let decision = Decision::new(until);
        let op = begin(&edit, &inner, &tree, GitOpKind::Commit, &decision).await;
        ops.push(op.unwrap());
    }
    // One look at each: it has nothing to wait for before the root.
    let mut waits: Vec<_> = ops
        .iter()
        .map(|op| Box::pin(op.lock(&inner, GIT_COMMIT_TIMEOUT)))
        .collect();
    for wait in &mut waits {
        tokio::select! {
            biased;
            _ = wait => panic!("it doesn't wait"),
            () = std::future::ready(()) => {}
        }
    }
    inner.phase.send_replace(Phase::Stopping);
    // One has seen its own token, and the other only the daemon's.
    ops[0].tracked.cancel.cancel();
    let interrupted = Err(GitOpOutcome::Interrupted { cleaned: true });
    let mut waits = waits.into_iter();
    let own = at_once(waits.next().unwrap()).await;
    assert_eq!(own.map(drop), interrupted);
    inner.ws.stop_token().cancel();
    let daemons = at_once(waits.next().unwrap()).await;
    assert_eq!(daemons.map(drop), interrupted);
    drop((guard, waits));
    drop(ops);
    drop(inner);
    daemon.stop(true);
    tokio::time::timeout(COMMAND_DEADLINE, daemon.stopped())
        .await
        .unwrap();
}

/// A worktree's removal can begin while the task that created it still ends.
/// Both have the worktree's id, and the daemon waits for both.
#[tokio::test]
async fn two_operations_with_one_id_are_both_waited_for() {
    let temp = tempfile::tempdir_in("/tmp").unwrap();
    let daemon = start(temp.path()).await;
    let inner = &daemon.inner;
    let first = track(inner, "wt_1111111111111111").unwrap();
    let second = track(inner, "wt_1111111111111111").unwrap();
    let op = track(inner, "op_1111111111111111").unwrap();
    assert_eq!(running(inner), 3);
    drop(first);
    assert_eq!((running(inner), inner.running_turns()), (2, 2));
    // `CancelGitOperation` goes by the id.
    let id = GitOpId("op_1111111111111111".into());
    assert_eq!(cancel(inner, id).await, Ok(Value::Null));
    assert!(op.cancel.is_cancelled() && !second.cancel.is_cancelled());
    drop(op);
    daemon.stop(true);
    assert!(second.cancel.is_cancelled(), "with the phase");
    assert!(inner.ws.stop_token().is_cancelled());
    drop(second);
    tokio::time::timeout(COMMAND_DEADLINE, daemon.stopped())
        .await
        .unwrap();
}

#[test]
fn previews_are_bounded_and_the_used_ones_go_first() {
    let state = State::default();
    let start = Instant::now();
    let id = |n: usize| PreviewId(format!("pv_{n:016x}"));
    let add = |n: usize| {
        let preview = Preview {
            expires: start + Duration::from_secs(n as u64),
            used: n == 5,
            blocked: false,
            worktree: WorktreeId("wt_0000000000000001".into()),
            spec: Spec::Push(PushSpec {
                branch: "b".into(),
                commit: "c".into(),
                remote: "origin".into(),
                url: "u".into(),
                dest_ref: "refs/heads/b".into(),
                remote_tip: None,
                commits: None,
            }),
        };
        state.add_preview(id(n), preview);
    };
    let has = |n: usize| locked(&state.previews).contains_key(&id(n));
    (0..MAX_PREVIEWS).for_each(add);
    assert!(has(0) && has(5));
    add(MAX_PREVIEWS);
    assert!(has(0) && !has(5), "the used one");
    add(MAX_PREVIEWS + 1);
    assert!(!has(0) && has(1), "then the oldest");
    assert_eq!(locked(&state.previews).len(), MAX_PREVIEWS);
}
