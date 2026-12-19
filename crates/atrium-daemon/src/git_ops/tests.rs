//! What can't be arranged through the socket.
use super::*;
use crate::workspaces::tests::{at_once, registered, start, with_git};

/// The first wait of each command is within the command's deadline.
#[tokio::test]
async fn an_expired_command_doesnt_wait_for_edit() {
    let temp = tempfile::tempdir_in("/tmp").unwrap();
    let daemon = start(temp.path()).await;
    let inner = &daemon.inner;
    let edit = inner.ws.edit(inner).await.unwrap();
    let tree = || WorktreeId("wt_1111111111111111".into());
    let until = Instant::now();
    let request = CommitRequest {
        files: vec![FileId("61".into())],
        message: "a message".into(),
        expected_head: None,
    };
    let late = Err(deadline());
    assert_eq!(at_once(commit(inner, tree(), request, until)).await, late);
    let request = PullRequestRequest {
        base: "dev".into(),
        title: "a title".into(),
        body: String::new(),
        draft: false,
    };
    let opened = at_once(pull_request(inner, tree(), request, until)).await;
    assert_eq!(opened, late);
    assert_eq!(
        at_once(prepare_push(inner, tree(), None, until)).await,
        late
    );
    let preview = PreviewId("pv_1111111111111111".into());
    let pushed = at_once(run_preview(inner, preview, GitOpKind::Push, until)).await;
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
    let commit = DaemonCommand::Commit {
        worktree_id: tree,
        request: CommitRequest {
            files: vec![FileId("61".into())],
            message: "a message".into(),
            expected_head: None,
        },
    };
    command(&inner, commit).await.unwrap();
    // Until it waits for the root.
    for _ in 0..100 {
        tokio::task::yield_now().await;
    }
    inner.phase.send_replace(Phase::Stopping);
    inner.ws.stop_token().cancel();
    let ended = async {
        loop {
            let op = inner.ws.store.git_ops().await.unwrap().remove(0);
            if let GitOpState::Finished { outcome } = op.state {
                return outcome;
            }
            tokio::task::yield_now().await;
        }
    };
    let outcome = tokio::time::timeout(COMMAND_DEADLINE, ended).await;
    assert_eq!(
        outcome.unwrap(),
        GitOpOutcome::Interrupted { cleaned: true }
    );
    drop((guard, inner));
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
