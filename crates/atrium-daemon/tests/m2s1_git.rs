//! M2 stage 1 tests (contract `docs/contracts/m2-stage1.md`): Daemon: git operations (S3-S6, S14).
//!
//! The orchestrator wrote the stubs; their bodies are M2S1-07a's, which
//! un-ignores each one as it implements it (contract §8).

mod common;
mod m2s1_git_support;
mod m2s1_support;

use atrium_protocol::git::*;
use atrium_protocol::limits::*;
use atrium_protocol::wire::{DaemonCommand as Cmd, ErrorCode as Code};
use atrium_protocol::workspace::*;
use common::{Rig, soon};
use m2s1_git_support::*;
use m2s1_support::*;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::sync::atomic::Ordering;

fn refusal(outcome: &GitOpOutcome) -> GitRefusal {
    match outcome {
        GitOpOutcome::Refused { code, .. } => *code,
        other => panic!("not refused: {other:?}"),
    }
}

fn ran(calls: &[String], what: &str) -> bool {
    let word = format!(" {what} ");
    calls.iter().any(|c| format!("{c} ").contains(&word))
}

/// S3: argv asserted absent.
#[tokio::test]
async fn s3_reused_expired_or_changed_preview_is_refused() {
    let name = "s3_reused_expired_or_changed_preview_is_refused";
    let Some(tools) = isolated(name, "", "exit 9").await else {
        return;
    };
    let mut rig = private_rig().await;
    let root = repo(&rig, "main").await;
    let bare = remote(&rig, &root).await;
    let mut c = rig.dev().await;
    add(&mut c, &root).await;
    let mut w = Watch::new(&rig).await;
    let main = main_of(&w);

    let preview = push_preview(&mut c, &main).await;
    let push = |p: &PushPreview| Cmd::Push {
        preview_id: p.preview_id.clone(),
    };
    tools.calls();
    let outcome = run(&mut c, &mut w, push(&preview)).await;
    let commit = head(&root).await;
    assert_eq!(
        outcome,
        GitOpOutcome::Pushed {
            commit: commit.clone(),
            upstream_set: true
        }
    );
    assert!(ran(&tools.calls(), "push"), "positive control");
    assert_eq!(git(&bare, &["rev-parse", "dev"]).await, commit);

    // Used.
    tools.calls();
    let outcome = run(&mut c, &mut w, push(&preview)).await;
    assert_eq!(refusal(&outcome), GitRefusal::PreviewExpired);
    assert!(tools.calls().is_empty(), "not even a read");

    // Changed: another commit, then another place to push to.
    let preview = push_preview(&mut c, &main).await;
    git(&root, &["commit", "--allow-empty", "-m", "more"]).await;
    tools.calls();
    let outcome = run(&mut c, &mut w, push(&preview)).await;
    assert_eq!(refusal(&outcome), GitRefusal::PreviewChanged);
    assert!(!ran(&tools.calls(), "push"));
    let preview = push_preview(&mut c, &main).await;
    let elsewhere = format!("file://{}/elsewhere", rig.home.display());
    git(
        &root,
        &["remote", "set-url", "--push", "origin", &elsewhere],
    )
    .await;
    tools.calls();
    let outcome = run(&mut c, &mut w, push(&preview)).await;
    assert_eq!(refusal(&outcome), GitRefusal::PreviewChanged);
    assert!(!ran(&tools.calls(), "push"));
    assert_eq!(git(&bare, &["rev-parse", "dev"]).await, commit);

    // A preview is for one kind of operation, and for one daemon.
    let other = Cmd::Merge {
        preview_id: preview.preview_id.clone(),
    };
    assert_eq!(c.refused(other).await, Code::UnknownTarget);
    rig.stop(true).await;
    rig.boot(|options| options.preview_ttl = std::time::Duration::ZERO)
        .await;
    let mut c = rig.dev().await;
    assert_eq!(c.refused(push(&preview)).await, Code::UnknownTarget);

    // Expired.
    let mut w = Watch::new(&rig).await;
    git(&root, &["config", "--unset", "remote.origin.pushurl"]).await;
    let preview = push_preview(&mut c, &main).await;
    tools.calls();
    let outcome = run(&mut c, &mut w, push(&preview)).await;
    assert_eq!(refusal(&outcome), GitRefusal::PreviewExpired);
    assert!(!ran(&tools.calls(), "push"));
    assert_eq!(git(&bare, &["rev-parse", "dev"]).await, commit);
    rig.stop(true).await;
}

/// S3: `PreviewChanged`.
#[tokio::test]
async fn s3_commit_between_prepare_merge_and_merge() {
    let mut rig = private_rig().await;
    let (root, feature) = with_feature(&rig).await;
    let mut c = rig.dev().await;
    add(&mut c, &root).await;
    let mut w = Watch::new(&rig).await;
    let (main, tree) = (main_of(&w), tree_at(&w, &feature));
    let merge = |p: &MergePreview| Cmd::Merge {
        preview_id: p.preview_id.clone(),
    };
    for (changed, name) in [(&feature, "one"), (&root, "two")] {
        let preview = merge_preview(&mut c, &tree, "dev").await;
        assert_eq!(
            (preview.blockers.len(), &preview.main_worktree_id),
            (0, &main)
        );
        commit_file(changed, name, "text").await;
        let before = head(&root).await;
        let op = start(&mut c, merge(&preview)).await;
        assert_eq!(op.worktree_id, main);
        let outcome = w.outcome(&op.op_id).await;
        assert_eq!(refusal(&outcome), GitRefusal::PreviewChanged);
        assert_eq!(head(&root).await, before);
    }
    // A blocker that came up since is a change too.
    let preview = merge_preview(&mut c, &tree, "dev").await;
    fs::write(root.join("two"), "edited").unwrap();
    let outcome = run(&mut c, &mut w, merge(&preview)).await;
    assert_eq!(refusal(&outcome), GitRefusal::PreviewChanged);
    // One that was shown refuses the merge itself.
    let preview = merge_preview(&mut c, &tree, "dev").await;
    assert_eq!(preview.blockers.len(), 1, "{preview:?}");
    let outcome = run(&mut c, &mut w, merge(&preview)).await;
    assert_eq!(refusal(&outcome), GitRefusal::Precondition);
    git(&root, &["checkout", "two"]).await;

    let preview = merge_preview(&mut c, &tree, "dev").await;
    let outcome = run(&mut c, &mut w, merge(&preview)).await;
    let commit = head(&root).await;
    assert_eq!(
        outcome,
        GitOpOutcome::Merged {
            commit: commit.clone()
        }
    );
    assert_eq!(w.trees[&main].head, Some(commit));
    assert!(root.join("feature.txt").exists());
    rig.stop(true).await;
}

/// S3 for `Merge`: argv asserted absent.
#[tokio::test]
async fn s3_reused_expired_or_changed_merge_preview_is_refused() {
    let name = "s3_reused_expired_or_changed_merge_preview_is_refused";
    let Some(tools) = isolated(name, "", "exit 9").await else {
        return;
    };
    let merges = |calls: &[String]| calls.iter().any(|c| c.contains("|merge "));
    let mut rig = private_rig().await;
    let (root, feature) = with_feature(&rig).await;
    let mut c = rig.dev().await;
    add(&mut c, &root).await;
    let mut w = Watch::new(&rig).await;
    let tree = tree_at(&w, &feature);
    let merge = |p: &MergePreview| Cmd::Merge {
        preview_id: p.preview_id.clone(),
    };

    // Changed.
    let preview = merge_preview(&mut c, &tree, "dev").await;
    commit_file(&feature, "more", "").await;
    let before = head(&root).await;
    tools.calls();
    let outcome = run(&mut c, &mut w, merge(&preview)).await;
    assert_eq!(refusal(&outcome), GitRefusal::PreviewChanged);
    assert!(!merges(&tools.calls()));
    assert_eq!(head(&root).await, before);

    let preview = merge_preview(&mut c, &tree, "dev").await;
    let outcome = run(&mut c, &mut w, merge(&preview)).await;
    assert!(matches!(outcome, GitOpOutcome::Merged { .. }));
    assert!(merges(&tools.calls()), "positive control");
    // Used.
    let outcome = run(&mut c, &mut w, merge(&preview)).await;
    assert_eq!(refusal(&outcome), GitRefusal::PreviewExpired);
    assert!(tools.calls().is_empty(), "not even a read");

    // Expired.
    rig.stop(true).await;
    rig.boot(|options| options.preview_ttl = std::time::Duration::ZERO)
        .await;
    let mut c = rig.dev().await;
    let mut w = Watch::new(&rig).await;
    commit_file(&feature, "last", "").await;
    let before = head(&root).await;
    let preview = merge_preview(&mut c, &tree, "dev").await;
    tools.calls();
    let outcome = run(&mut c, &mut w, merge(&preview)).await;
    assert_eq!(refusal(&outcome), GitRefusal::PreviewExpired);
    assert!(tools.calls().is_empty());
    assert_eq!(head(&root).await, before);
    rig.stop(true).await;
}

/// S3: a preview that showed a blocker never merges, also if the blocker was
/// a safety block that is gone since.
#[tokio::test]
async fn a_merge_preview_with_a_safety_block_is_never_run() {
    let mut rig = private_rig().await;
    let (root, feature) = with_feature(&rig).await;
    add(&mut rig.dev().await, &root).await;
    let w = Watch::new(&rig).await;
    let (main, tree) = (main_of(&w), tree_at(&w, &feature));
    rig.stop(true).await;
    let lock = root.join(".git/index.lock");
    let block = Block {
        block_id: BlockId("blk_0000000000000001".into()),
        resource: BlockedResource::Worktree {
            worktree_id: main.clone(),
        },
        kind: BlockKind::LockFile {
            path: lock.to_str().unwrap().into(),
        },
        since_ms: 1,
    };
    db(&rig).await.add_block(&block).await.unwrap();
    rig.boot(|_| {}).await;
    let mut c = rig.dev().await;
    let mut w = Watch::new(&rig).await;
    let merge = |p: &MergePreview| Cmd::Merge {
        preview_id: p.preview_id.clone(),
    };
    let preview = merge_preview(&mut c, &tree, "dev").await;
    assert_eq!(preview.blockers.len(), 1, "{preview:?}");
    c.ok(Cmd::RefreshWorktree { worktree_id: main }).await;
    assert!(view(&rig).await.blocks.is_empty());
    let before = head(&root).await;
    let outcome = run(&mut c, &mut w, merge(&preview)).await;
    assert_eq!(refusal(&outcome), GitRefusal::PreviewChanged);
    assert_eq!(head(&root).await, before);
    let preview = merge_preview(&mut c, &tree, "dev").await;
    let outcome = run(&mut c, &mut w, merge(&preview)).await;
    assert!(matches!(outcome, GitOpOutcome::Merged { .. }));
    rig.stop(true).await;
}

/// It isn't in the line for the root's lock.
#[tokio::test]
async fn an_expired_preview_is_refused_at_once() {
    let mut rig = private_rig().await;
    let root = repo(&rig, "main").await;
    remote(&rig, &root).await;
    rig.stop(true).await;
    rig.boot(|options| options.preview_ttl = std::time::Duration::ZERO)
        .await;
    let mut c = rig.dev().await;
    add(&mut c, &root).await;
    let mut w = Watch::new(&rig).await;
    let main = main_of(&w);
    let preview = push_preview(&mut c, &main).await;
    let gate = Gate::hook(&rig, &root, "pre-commit");
    fs::write(root.join("a"), "").unwrap();
    let before = head(&root).await;
    let commit = start(&mut c, commit_cmd(&main, &["a"], Some(&before))).await;
    gate.started().await;
    let push = Cmd::Push {
        preview_id: preview.preview_id,
    };
    let outcome = run(&mut c, &mut w, push).await;
    assert_eq!(refusal(&outcome), GitRefusal::PreviewExpired);
    assert_eq!(w.ops[&commit.op_id].state, GitOpState::Running);
    gate.go();
    w.outcome(&commit.op_id).await;
    rig.stop(true).await;
}

/// S3: one that expires while it waits for the lock isn't used either.
#[tokio::test]
async fn a_preview_that_expires_in_the_line_is_refused() {
    let mut rig = private_rig().await;
    let root = repo(&rig, "main").await;
    let bare = remote(&rig, &root).await;
    rig.stop(true).await;
    let ttl = std::time::Duration::from_secs(2);
    rig.boot(|options| options.preview_ttl = ttl).await;
    let mut c = rig.dev().await;
    add(&mut c, &root).await;
    let mut w = Watch::new(&rig).await;
    let main = main_of(&w);
    // On a busy machine one can expire before the line. Then it is done
    // again: the push was in it if it still ran when the commit had ended.
    let mut tries = 0;
    loop {
        tries += 1;
        assert!(tries < 20, "none gets to the line in time");
        let gate = Gate::hook(&rig, &root, "post-commit");
        let pushed = head(&root).await;
        let preview = push_preview(&mut c, &main).await;
        let expired = tokio::time::Instant::now() + ttl;
        // The commit is there already when its hook waits, so the push would
        // find another commit. It is refused for the time, which is asked
        // first.
        fs::write(root.join("a"), tries.to_string()).unwrap();
        let commit = start(&mut c, commit_cmd(&main, &["a"], Some(&pushed))).await;
        gate.started().await;
        let push = Cmd::Push {
            preview_id: preview.preview_id,
        };
        let push = start(&mut c, push).await;
        tokio::time::sleep_until(expired).await;
        gate.go();
        w.outcome(&commit.op_id).await;
        let in_line = w.ops[&push.op_id].state == GitOpState::Running;
        let outcome = w.outcome(&push.op_id).await;
        assert_eq!(refusal(&outcome), GitRefusal::PreviewExpired);
        if in_line {
            break;
        }
        gate.again();
    }
    assert_eq!(git(&bare, &["branch", "--list"]).await, "");
    rig.stop(true).await;
}

/// S3, S14: an operation that was still looking when the daemon was told to
/// stop goes no further, while a connection keeps the server from ending.
#[tokio::test]
async fn nothing_is_pushed_once_the_daemon_is_stopping() {
    // The look at the push URL waits while the test says so.
    let also = "case \" $* \" in *' get-url '*) n=0; \
                while test -e \"$HOME/hold\" && test $n -lt 3000; do \
                : > \"$HOME/held\"; sleep 0.02; n=$((n+1)); done;; esac";
    let name = "nothing_is_pushed_once_the_daemon_is_stopping";
    let Some(tools) = isolated(name, also, "exit 9").await else {
        return;
    };
    let mut rig = private_rig().await;
    let root = repo(&rig, "main").await;
    let bare = remote(&rig, &root).await;
    let mut c = rig.dev().await;
    add(&mut c, &root).await;
    let main = main_of(&Watch::new(&rig).await);
    let preview = push_preview(&mut c, &main).await;
    let home = rig.home.clone();
    fs::write(home.join("hold"), "").unwrap();
    let push = Cmd::Push {
        preview_id: preview.preview_id,
    };
    start(&mut c, push).await;
    until_async(async || home.join("held").exists()).await;
    // It never says hello, so the server waits for it.
    let silent = tokio::net::UnixStream::connect(rig.socket()).await.unwrap();
    // Connections are accepted in order, so the silent one is in.
    drop(rig.dev().await);
    let daemon = rig.daemon.take().unwrap();
    daemon.stop(true);
    fs::remove_file(home.join("hold")).unwrap();
    tokio::time::timeout(std::time::Duration::from_secs(90), daemon.stopped())
        .await
        .unwrap();
    drop(silent);
    assert!(!ran(&tools.calls(), "push"));
    assert_eq!(git(&bare, &["branch", "--list"]).await, "");
    assert_eq!(
        db(&rig).await.git_ops().await.unwrap()[0].state,
        GitOpState::Finished {
            outcome: GitOpOutcome::Interrupted { cleaned: true }
        }
    );
}

/// S3: the second is refused.
#[tokio::test]
async fn s3_two_commits_with_the_same_expected_head() {
    let mut rig = private_rig().await;
    let root = repo(&rig, "main").await;
    let (mut a, mut b) = (rig.dev().await, rig.dev().await);
    add(&mut a, &root).await;
    let mut w = Watch::new(&rig).await;
    let main = main_of(&w);
    let before = head(&root).await;
    fs::write(root.join("a"), "a").unwrap();
    fs::write(root.join("b"), "b").unwrap();
    let (first, second) = tokio::join!(
        start(&mut a, commit_cmd(&main, &["a"], Some(&before))),
        start(&mut b, commit_cmd(&main, &["b"], Some(&before)))
    );
    let outcomes = [
        w.outcome(&first.op_id).await,
        w.outcome(&second.op_id).await,
    ];
    let commit = head(&root).await;
    let done = GitOpOutcome::Committed {
        commit: commit.clone(),
    };
    let won = outcomes.iter().position(|o| *o == done).expect("one won");
    assert_eq!(refusal(&outcomes[1 - won]), GitRefusal::Precondition);
    assert_eq!(git(&root, &["rev-parse", "HEAD^"]).await, before);
    assert_eq!(w.trees[&main].head, Some(commit));
    let left = git(&root, &["status", "--porcelain"]).await;
    assert_eq!(left, ["?? b", "?? a"][won]);
    rig.stop(true).await;
}

/// S3.
#[tokio::test]
async fn s3_unborn_head() {
    let mut rig = private_rig().await;
    let other = repo(&rig, "other").await;
    let root = rig.home.canonicalize().unwrap().join("new");
    fs::create_dir(&root).unwrap();
    git(&root, &["init", "-b", "dev"]).await;
    git(&root, &["config", "user.email", "test@example.invalid"]).await;
    git(&root, &["config", "user.name", "Test"]).await;
    let mut c = rig.dev().await;
    add(&mut c, &root).await;
    let mut w = Watch::new(&rig).await;
    let main = main_of(&w);
    assert_eq!(w.trees[&main].head, None);
    fs::write(root.join("a"), "a").unwrap();
    let wrong = head(&other).await;
    let outcome = run(&mut c, &mut w, commit_cmd(&main, &["a"], Some(&wrong))).await;
    assert_eq!(refusal(&outcome), GitRefusal::Precondition);
    let outcome = run(&mut c, &mut w, commit_cmd(&main, &["a"], None)).await;
    let commit = head(&root).await;
    assert_eq!(outcome, GitOpOutcome::Committed { commit });
    fs::write(root.join("a"), "b").unwrap();
    let outcome = run(&mut c, &mut w, commit_cmd(&main, &["a"], None)).await;
    assert_eq!(refusal(&outcome), GitRefusal::Precondition);
    rig.stop(true).await;
}

/// S6.
#[tokio::test]
async fn s6_merge_residue_block_when_not_cleaned() {
    // `merge --abort` fails while the test asks for it.
    let also = "case \" $* \" in *' --abort '*) \
                if test -e \"$HOME/no-abort\"; then echo no >&2; exit 1; fi;; esac";
    let name = "s6_merge_residue_block_when_not_cleaned";
    let Some(tools) = isolated(name, also, "exit 9").await else {
        return;
    };
    let mut rig = private_rig().await;
    let (root, feature) = with_feature(&rig).await;
    commit_file(&root, "feature.txt", "other\n").await;
    let mut c = rig.dev().await;
    add(&mut c, &root).await;
    let mut w = Watch::new(&rig).await;
    let (main, tree) = (main_of(&w), tree_at(&w, &feature));
    let merge = |p: MergePreview| Cmd::Merge {
        preview_id: p.preview_id,
    };
    let before = head(&root).await;
    let preview = merge_preview(&mut c, &tree, "dev").await;
    let outcome = run(&mut c, &mut w, merge(preview)).await;
    let conflict = |cleaned| GitOpOutcome::Conflict {
        paths: vec!["feature.txt".into()],
        omitted: 0,
        cleaned,
    };
    assert_eq!(outcome, conflict(true));
    assert!(!root.join(".git/MERGE_HEAD").exists());
    assert!(w.blocks.is_empty());

    // The daemon's HOME is the rig's; git runs in the child with it.
    fs::write(rig.home.join("no-abort"), "").unwrap();
    let preview = merge_preview(&mut c, &tree, "dev").await;
    let op = start(&mut c, merge(preview)).await;
    let outcome = w.outcome(&op.op_id).await;
    assert!(ran(&tools.calls(), "--abort"), "positive control");
    assert_eq!(outcome, conflict(false));
    assert!(root.join(".git/MERGE_HEAD").exists());
    // It was posted before the outcome.
    let block = w.blocks.values().next().unwrap().clone();
    assert_eq!(
        block.resource,
        BlockedResource::Worktree {
            worktree_id: main.clone()
        }
    );
    assert!(matches!(&block.kind, BlockKind::MergeResidue { op_id, .. } if *op_id == op.op_id));
    let commit = commit_cmd(&main, &["feature.txt"], Some(&before));
    assert_eq!(c.refused(commit.clone()).await, Code::Blocked);
    // Only the main worktree is blocked, and the preview says so.
    let preview = merge_preview(&mut c, &tree, "dev").await;
    assert!(preview.blockers.iter().any(|b| b.contains("safety block")));
    assert_eq!(c.refused(merge(preview)).await, Code::Blocked);

    rig.stop(true).await;
    rig.boot(|_| {}).await;
    let mut c = rig.dev().await;
    assert_eq!(view(&rig).await.blocks, std::slice::from_ref(&block));
    assert_eq!(c.refused(commit).await, Code::Blocked);
    git(&root, &["reset", "--merge"]).await;
    c.ok(Cmd::AcknowledgeBlock {
        block_id: block.block_id,
    })
    .await;
    fs::write(root.join("new"), "").unwrap();
    let mut w = Watch::new(&rig).await;
    let outcome = run(&mut c, &mut w, commit_cmd(&main, &["new"], Some(&before))).await;
    assert!(matches!(outcome, GitOpOutcome::Committed { .. }));
    rig.stop(true).await;
}

/// S14: outcomes through `GitOpUpdated`.
#[tokio::test]
async fn s14_long_writes_answer_at_once() {
    let mut rig = private_rig().await;
    let root = repo(&rig, "main").await;
    remote(&rig, &root).await;
    let mut c = rig.dev().await;
    let ws = add(&mut c, &root).await;
    let mut w = Watch::new(&rig).await;
    let main = main_of(&w);
    let gate = Gate::hook(&rig, &root, "pre-commit");
    let before = head(&root).await;
    fs::write(root.join("a"), "a").unwrap();
    // The answer comes while the hook waits for the test.
    let first = start(&mut c, commit_cmd(&main, &["a"], Some(&before))).await;
    gate.started().await;
    // The connection, and the root's reads, go on.
    c.ok(Cmd::GetCommitInfo {
        worktree_id: main.clone(),
    })
    .await;
    // The next one waits for the root's lock, and can be cancelled there.
    let second = start(&mut c, commit_cmd(&main, &["a"], Some(&before))).await;
    let cancel = |op: &GitOpSummary| Cmd::CancelGitOperation {
        op_id: op.op_id.clone(),
    };
    c.ok(cancel(&second)).await;
    assert_eq!(
        w.outcome(&second.op_id).await,
        GitOpOutcome::Cancelled { cleaned: true }
    );
    assert_eq!(w.ops[&first.op_id].state, GitOpState::Running);
    assert_eq!(c.refused(cancel(&second)).await, Code::Precondition);
    // The worktree is in use, and a client that leaves changes nothing.
    let remove = Cmd::RemoveWorkspace {
        workspace_id: ws.workspace_id.clone(),
    };
    assert_eq!(c.refused(remove).await, Code::Busy);
    drop(c);
    gate.go();
    let outcome = w.outcome(&first.op_id).await;
    let commit = head(&root).await;
    assert_ne!(commit, before);
    assert_eq!(outcome, GitOpOutcome::Committed { commit });
    let op = &w.ops[&first.op_id];
    assert!(op.finished_at_ms.unwrap() >= op.started_at_ms);

    // A running hook is cancelled too, with its processes.
    let mut c = rig.dev().await;
    gate.again();
    let before = head(&root).await;
    fs::write(root.join("new"), "").unwrap();
    let op = start(&mut c, commit_cmd(&main, &["new"], Some(&before))).await;
    let hook = gate.started().await;
    c.ok(cancel(&op)).await;
    assert_eq!(
        w.outcome(&op.op_id).await,
        GitOpOutcome::Cancelled { cleaned: true }
    );
    process_gone(hook).await;
    assert_eq!(head(&root).await, before);
    assert_eq!(git(&root, &["status", "--porcelain"]).await, "?? new");

    // A push that was started and cancelled says that it can't know.
    let gate = Gate::hook(&rig, &root, "pre-push");
    let preview = push_preview(&mut c, &main).await;
    let push = Cmd::Push {
        preview_id: preview.preview_id,
    };
    let op = start(&mut c, push).await;
    gate.started().await;
    c.ok(cancel(&op)).await;
    let outcome = w.outcome(&op.op_id).await;
    assert!(
        matches!(outcome, GitOpOutcome::Unknown { .. }),
        "{outcome:?}"
    );
    rig.stop(true).await;
}

/// S14: a 1 GB repository gives `DeadlineExceeded`.
#[tokio::test]
async fn s14_get_diff_hits_the_deadline() {
    // What takes long in a large repository is reading its content. A clean
    // filter that never ends stands for it: no disk is that slow for sure.
    let mut rig = private_rig().await;
    let root = repo(&rig, "main").await;
    commit_file(&root, "big", "one").await;
    commit_file(&root, ".gitattributes", "big filter=slow\n").await;
    let gate = Gate::new(&rig, "filter");
    let filter = rig.folder.path().canonicalize().unwrap().join("slow");
    script(&filter, &gate.body());
    git(
        &root,
        &["config", "filter.slow.clean", filter.to_str().unwrap()],
    )
    .await;
    fs::write(root.join("big"), "other").unwrap();
    let mut c = rig.dev().await;
    add(&mut c, &root).await;
    let main = main_of(&Watch::new(&rig).await);
    let diff = Cmd::GetDiff {
        worktree_id: main.clone(),
        scope: DiffScope::Uncommitted,
    };
    let (code, pid) = tokio::join!(c.refused(diff.clone()), gate.started());
    assert_eq!(code, Code::DeadlineExceeded);
    process_gone(pid).await;
    // The daemon is as usable as before.
    git(&root, &["config", "filter.slow.clean", "cat"]).await;
    let summary: DiffSummary = serde_json::from_value(c.ok(diff).await).unwrap();
    assert_eq!(summary.files.len(), 1);
    rig.stop(true).await;
    assert!(db(&rig).await.processes().await.unwrap().is_empty());
}

/// Requirement 5: socket tests for every command and error code.
///
/// Elsewhere: `Untrusted` and `LimitReached` in `m2s1_worktrees.rs`,
/// `DeadlineExceeded` above, the checks' and terminals' commands with them.
#[tokio::test]
async fn every_command_and_error_code() {
    let mut rig = private_rig().await;
    let (root, feature) = with_feature(&rig).await;
    remote(&rig, &root).await;
    let mut c = rig.dev().await;
    let ws = add(&mut c, &root).await;
    let mut w = Watch::new(&rig).await;
    let (main, tree) = (main_of(&w), tree_at(&w, &feature));
    let commands = |tree: &WorktreeId| {
        let id = tree.clone();
        vec![
            Cmd::RefreshWorktree {
                worktree_id: id.clone(),
            },
            remove_cmd(&id, false, BranchDeletion::Keep),
            Cmd::SetWorktreeBase {
                worktree_id: id.clone(),
                base: "dev".into(),
            },
            Cmd::GetDiff {
                worktree_id: id.clone(),
                scope: DiffScope::Uncommitted,
            },
            Cmd::GetFileDiff {
                worktree_id: id.clone(),
                scope: DiffScope::Uncommitted,
                file: file_id("a"),
                context: DiffContext::Lines { n: 3 },
            },
            Cmd::GetCommitInfo {
                worktree_id: id.clone(),
            },
            commit_cmd(&id, &["a"], None),
            Cmd::PreparePush {
                worktree_id: id.clone(),
                remote: None,
            },
            Cmd::CreatePullRequest {
                worktree_id: id.clone(),
                request: PullRequestRequest {
                    base: "dev".into(),
                    title: "a title".into(),
                    body: String::new(),
                    draft: false,
                },
            },
            Cmd::PrepareMerge {
                worktree_id: id,
                into: "dev".into(),
                mode: MergeMode::NoFf,
            },
        ]
    };
    let by_id = |id: &str| {
        [
            Cmd::Push {
                preview_id: PreviewId(format!("pv_{id}")),
            },
            Cmd::Merge {
                preview_id: PreviewId(format!("pv_{id}")),
            },
            Cmd::CancelGitOperation {
                op_id: GitOpId(format!("op_{id}")),
            },
            create_cmd(
                &WorkspaceSummary {
                    workspace_id: WorkspaceId(format!("ws_{id}")),
                    ..ws.clone()
                },
                "a",
                None,
            ),
        ]
    };
    for (id, code) in [
        ("0000000000000000", Code::UnknownTarget),
        ("000000000000000G", Code::Invalid),
    ] {
        let mut all = commands(&WorktreeId(format!("wt_{id}")));
        all.extend(by_id(id));
        for command in all {
            let shown = format!("{command:?}");
            assert_eq!(c.refused(command).await, code, "{shown}");
        }
    }

    // Precondition: each command's own.
    for command in [
        remove_cmd(&main, true, BranchDeletion::Keep),
        Cmd::SetWorktreeBase {
            worktree_id: main.clone(),
            base: "missing".into(),
        },
        Cmd::GetDiff {
            worktree_id: main.clone(),
            scope: DiffScope::SinceBase,
        },
        Cmd::PreparePush {
            worktree_id: main.clone(),
            remote: Some("missing".into()),
        },
        Cmd::PrepareMerge {
            worktree_id: tree.clone(),
            into: "missing".into(),
            mode: MergeMode::FfOnly,
        },
        create_cmd(&ws, "feature two", Some("missing")),
    ] {
        let shown = format!("{command:?}");
        assert_eq!(c.refused(command).await, Code::Precondition, "{shown}");
    }

    // Each read's answer.
    fs::write(root.join("a"), "a\n").unwrap();
    for command in commands(&main).into_iter().skip(2) {
        if matches!(command, Cmd::Commit { .. } | Cmd::CreatePullRequest { .. }) {
            continue;
        }
        c.ok(command).await;
    }
    let outcome = run(&mut c, &mut w, {
        let before = head(&root).await;
        commit_cmd(&main, &["a"], Some(&before))
    })
    .await;
    assert!(matches!(outcome, GitOpOutcome::Committed { .. }));

    // GitFailed: git itself ends with an error.
    let index = root.join(".git/index");
    let good = fs::read(&index).unwrap();
    fs::write(&index, "broken").unwrap();
    for command in [
        Cmd::RefreshWorktree {
            worktree_id: main.clone(),
        },
        Cmd::GetDiff {
            worktree_id: main.clone(),
            scope: DiffScope::Uncommitted,
        },
    ] {
        assert_eq!(c.refused(command).await, Code::GitFailed);
    }
    fs::write(&index, good).unwrap();

    // Busy: a worktree that is being removed, and one operation more than
    // may wait.
    let gate = Gate::hook(&rig, &root, "pre-commit");
    fs::write(root.join("a"), "b\n").unwrap();
    let before = head(&root).await;
    let op = start(&mut c, commit_cmd(&main, &["a"], Some(&before))).await;
    gate.started().await;
    let mut waiting = Vec::new();
    loop {
        match c.command(commit_cmd(&main, &["a"], Some(&before))).await {
            Ok(op) => waiting.push(serde_json::from_value::<GitOpSummary>(op).unwrap().op_id),
            Err((code, _)) => {
                assert_eq!(code, Code::Busy);
                break;
            }
        }
    }
    assert_eq!(waiting.len(), 31);
    for op_id in &waiting {
        c.ok(Cmd::CancelGitOperation {
            op_id: op_id.clone(),
        })
        .await;
        w.outcome(op_id).await;
    }
    gate.go();
    assert!(matches!(
        w.outcome(&op.op_id).await,
        GitOpOutcome::Committed { .. }
    ));

    // StorageReadOnly: nothing is started that can't be recorded.
    let latest = Watch::new(&rig).await.ops;
    assert!(!latest.is_empty());
    rig.free_bytes.store(1024, Ordering::Relaxed);
    until_async(async || {
        let refresh = Cmd::RefreshWorktree {
            worktree_id: main.clone(),
        };
        c.command(refresh).await.is_err()
    })
    .await;
    let before = head(&root).await;
    fs::write(root.join("a"), "c\n").unwrap();
    for command in [
        commit_cmd(&main, &["a"], Some(&before)),
        create_cmd(&ws, "full", None),
        Cmd::SetWorktreeBase {
            worktree_id: main.clone(),
            base: "dev".into(),
        },
    ] {
        assert_eq!(c.refused(command).await, Code::StorageReadOnly);
    }
    assert_eq!(head(&root).await, before);
    assert_eq!(Watch::new(&rig).await.ops, latest);
    rig.free_bytes.store(u64::MAX, Ordering::Relaxed);
    rig.stop(true).await;

    // Blocked: the root.
    let store = db(&rig).await;
    store
        .add_block(&Block {
            block_id: BlockId("blk_0000000000000001".into()),
            resource: BlockedResource::Root {
                root_id: ws.roots[0].root_id.clone(),
            },
            kind: BlockKind::CleanupUnverified {
                message: "test".into(),
            },
            since_ms: 1,
        })
        .await
        .unwrap();
    drop(store);
    rig.boot(|_| {}).await;
    let mut c = rig.dev().await;
    for command in [
        commit_cmd(&main, &["a"], Some(&before)),
        create_cmd(&ws, "blocked", None),
    ] {
        assert_eq!(c.refused(command).await, Code::Blocked);
    }
    rig.stop(true).await;
}

/// The shared defect of stage A: a draining daemon refused every process of
/// the operation it was waiting for.
#[tokio::test]
async fn a_draining_daemon_finishes_the_running_operation_and_refuses_others() {
    let mut rig = private_rig().await;
    let root = repo(&rig, "main").await;
    let mut c = rig.dev().await;
    add(&mut c, &root).await;
    let mut w = Watch::new(&rig).await;
    let main = main_of(&w);
    let gate = Gate::hook(&rig, &root, "pre-commit");
    let before = head(&root).await;
    fs::write(root.join("a"), "a").unwrap();
    let op = start(&mut c, commit_cmd(&main, &["a"], Some(&before))).await;
    gate.started().await;
    // It counts as work, so this is refused as for a turn.
    let stop = Cmd::ShutdownDaemon { force: false };
    assert_eq!(c.refused(stop).await, Code::TurnsRunning);
    rig.daemon.as_ref().unwrap().stop(false);
    let again = commit_cmd(&main, &["a"], Some(&before));
    assert_eq!(c.refused(again).await, Code::Busy);
    let info = Cmd::GetCommitInfo {
        worktree_id: main.clone(),
    };
    assert_eq!(c.refused(info).await, Code::Busy);
    gate.go();
    // The commit still has processes to start after its hook.
    let outcome = w.outcome(&op.op_id).await;
    let commit = head(&root).await;
    assert_ne!(commit, before);
    assert_eq!(outcome, GitOpOutcome::Committed { commit });
    w.disconnected().await;
    soon(rig.daemon.take().unwrap().stopped()).await;
    assert!(db(&rig).await.processes().await.unwrap().is_empty());
}

/// The daemon waits for the operation, so the user must still be able to end
/// it. One that only waits for the root's lock is new work: it is refused.
#[tokio::test]
async fn a_draining_daemon_lets_the_user_cancel() {
    let mut rig = private_rig().await;
    let root = repo(&rig, "main").await;
    let mut c = rig.dev().await;
    add(&mut c, &root).await;
    let mut w = Watch::new(&rig).await;
    let main = main_of(&w);
    let gate = Gate::hook(&rig, &root, "pre-commit");
    let before = head(&root).await;
    fs::write(root.join("a"), "a").unwrap();
    let commit = || commit_cmd(&main, &["a"], Some(&before));
    let op = start(&mut c, commit()).await;
    gate.started().await;
    let waiting = start(&mut c, commit()).await;
    rig.daemon.as_ref().unwrap().stop(false);
    c.ok(Cmd::CancelGitOperation {
        op_id: op.op_id.clone(),
    })
    .await;
    assert_eq!(
        w.outcome(&op.op_id).await,
        GitOpOutcome::Cancelled { cleaned: true }
    );
    let outcome = w.outcome(&waiting.op_id).await;
    assert_eq!(refusal(&outcome), GitRefusal::Busy);
    w.disconnected().await;
    soon(rig.daemon.take().unwrap().stopped()).await;
    assert_eq!(head(&root).await, before);
}

/// The same while it stops: the cleanup is made of new processes.
#[tokio::test]
async fn a_stopping_daemon_cancels_and_cleans_up_a_merge() {
    let (mut rig, root, op) = stopped_in_hook("prepare-commit-msg", None).await;
    assert_eq!(git(&root, &["status", "--porcelain"]).await, "");
    assert!(!root.join(".git/MERGE_HEAD").exists());
    let store = db(&rig).await;
    assert_eq!(
        store.git_ops().await.unwrap()[0].state,
        GitOpState::Finished {
            outcome: GitOpOutcome::Interrupted { cleaned: true }
        }
    );
    assert_eq!(store.git_ops().await.unwrap()[0].op_id, op);
    assert!(store.blocks().await.unwrap().is_empty());
    assert!(store.processes().await.unwrap().is_empty());
    drop(store);
    rig.boot(|_| {}).await;
    assert!(view(&rig).await.blocks.is_empty());
    rig.stop(true).await;
}

/// The cleanup has a deadline of its own (8 s), and its git may have to be
/// killed (5 s more). The daemon waits for that and for its own look, so the
/// outcome is stored by this daemon, and is known to be clean.
#[tokio::test]
async fn a_stop_waits_for_a_slow_cleanup() {
    // `merge` waits for its end. The next git ignores SIGTERM.
    let also = "case \" $* \" in *' merge '*) : > \"$HOME/merging\"; exec sleep 120;; esac\n\
                if mv \"$HOME/merging\" \"$HOME/cleaning\" 2>/dev/null; then \
                trap '' TERM; sleep 120; exit 1; fi";
    let name = "a_stop_waits_for_a_slow_cleanup";
    if isolated(name, also, "exit 9").await.is_none() {
        return;
    }
    let mut rig = private_rig().await;
    let (root, feature) = with_feature(&rig).await;
    let mut c = rig.dev().await;
    add(&mut c, &root).await;
    let tree = tree_at(&Watch::new(&rig).await, &feature);
    let preview = merge_preview(&mut c, &tree, "dev").await;
    let merge = Cmd::Merge {
        preview_id: preview.preview_id,
    };
    start(&mut c, merge).await;
    // Git runs with the rig's HOME.
    let home = rig.home.clone();
    until_async(async || home.join("merging").exists()).await;
    let daemon = rig.daemon.take().unwrap();
    daemon.stop(true);
    tokio::time::timeout(std::time::Duration::from_secs(90), daemon.stopped())
        .await
        .unwrap();
    assert!(home.join("cleaning").exists(), "positive control");
    let store = db(&rig).await;
    assert_eq!(
        store.git_ops().await.unwrap()[0].state,
        GitOpState::Finished {
            outcome: GitOpOutcome::Interrupted { cleaned: true }
        }
    );
    assert!(store.blocks().await.unwrap().is_empty());
    assert!(store.processes().await.unwrap().is_empty());
}

/// Git has changed the files by then, but has no `MERGE_HEAD` to abort: the
/// merge isn't called clean, and the block is stored with the outcome. So is
/// the one of a lock file that was left.
#[tokio::test]
async fn a_merge_that_cant_be_aborted_at_a_stop_is_blocked() {
    let lock = Some("packed-refs.lock");
    let (rig, root, op) = stopped_in_hook("pre-merge-commit", lock).await;
    assert_ne!(git(&root, &["status", "--porcelain"]).await, "");
    let store = db(&rig).await;
    assert_eq!(
        store.git_ops().await.unwrap()[0].state,
        GitOpState::Finished {
            outcome: GitOpOutcome::Interrupted { cleaned: false }
        }
    );
    // Stored by the daemon that stopped: no other has started since.
    let blocks = store.blocks().await.unwrap();
    assert_eq!(blocks.len(), 2);
    let is = |what: &dyn Fn(&BlockKind) -> bool| blocks.iter().any(|b| what(&b.kind));
    assert!(is(
        &|kind| matches!(kind, BlockKind::MergeResidue { op_id, .. } if *op_id == op)
    ));
    let lock = root.join(".git/packed-refs.lock");
    assert!(is(
        &|kind| matches!(kind, BlockKind::LockFile { path } if std::path::Path::new(path) == lock)
    ));
    assert!(lock.exists());
}

/// What waited for the root's lock looks at its checkout again: another
/// repository in its place gets no commit.
#[tokio::test]
async fn a_checkout_replaced_while_a_commit_waits_is_refused() {
    let mut rig = private_rig().await;
    let (root, feature) = with_feature(&rig).await;
    let mut c = rig.dev().await;
    add(&mut c, &root).await;
    let mut w = Watch::new(&rig).await;
    let (main, tree) = (main_of(&w), tree_at(&w, &feature));
    let gate = Gate::hook(&rig, &root, "pre-commit");
    let before = head(&root).await;
    fs::write(root.join("a"), "a").unwrap();
    let first = start(&mut c, commit_cmd(&main, &["a"], Some(&before))).await;
    gate.started().await;
    let theirs = repo(&rig, "theirs").await;
    let their_head = head(&theirs).await;
    fs::write(theirs.join("b"), "b").unwrap();
    // Nothing but the folder can refuse it: the expected HEAD is theirs.
    let waiting = start(&mut c, commit_cmd(&tree, &["b"], Some(&their_head))).await;
    fs::rename(&feature, feature.with_file_name("moved")).unwrap();
    fs::rename(&theirs, &feature).unwrap();
    gate.go();
    let outcome = w.outcome(&first.op_id).await;
    assert!(matches!(outcome, GitOpOutcome::Committed { .. }));
    let outcome = w.outcome(&waiting.op_id).await;
    assert_eq!(refusal(&outcome), GitRefusal::Precondition);
    assert_eq!(head(&feature).await, their_head);
    rig.stop(true).await;
}

/// A merge whose hook was waiting when the daemon was told to stop, with a
/// lock file that something left in the git folder.
async fn stopped_in_hook(hook: &str, lock: Option<&str>) -> (Rig, std::path::PathBuf, GitOpId) {
    let mut rig = private_rig().await;
    let (root, feature) = with_feature(&rig).await;
    let mut c = rig.dev().await;
    add(&mut c, &root).await;
    let w = Watch::new(&rig).await;
    let tree = tree_at(&w, &feature);
    let gate = Gate::hook(&rig, &root, hook);
    let before = head(&root).await;
    let preview = merge_preview(&mut c, &tree, "dev").await;
    let merge = Cmd::Merge {
        preview_id: preview.preview_id,
    };
    let op = start(&mut c, merge).await;
    let hook = gate.started().await;
    assert!(root.join("feature.txt").exists(), "half merged");
    if let Some(lock) = lock {
        fs::write(root.join(".git").join(lock), "").unwrap();
    }
    rig.stop(true).await;
    process_gone(hook).await;
    assert_eq!(head(&root).await, before);
    (rig, root, op.op_id)
}

/// Requirement 6: what a crash left of each kind of operation.
#[tokio::test]
async fn operations_that_a_crash_ended_are_never_called_clean() {
    let mut rig = private_rig().await;
    let root = repo(&rig, "main").await;
    add(&mut rig.dev().await, &root).await;
    let main = main_of(&Watch::new(&rig).await);
    for (n, kind) in [
        GitOpKind::Commit,
        GitOpKind::Push,
        GitOpKind::PullRequest,
        GitOpKind::Merge,
    ]
    .into_iter()
    .enumerate()
    {
        rig.stop(true).await;
        let store = db(&rig).await;
        let op_id = GitOpId(format!("op_{n:016x}"));
        store
            .put_git_op(&GitOpSummary {
                op_id: op_id.clone(),
                worktree_id: main.clone(),
                kind,
                state: GitOpState::Running,
                started_at_ms: n as u64 + 1,
                finished_at_ms: None,
            })
            .await
            .unwrap();
        drop(store);
        rig.boot(|_| {}).await;
        let snap = view(&rig).await;
        let GitOpState::Finished { outcome } = &snap.ops[0].state else {
            panic!("{:?}", snap.ops);
        };
        match kind {
            GitOpKind::Commit | GitOpKind::Merge => {
                assert_eq!(*outcome, GitOpOutcome::Interrupted { cleaned: false });
            }
            _ => assert!(matches!(outcome, GitOpOutcome::Unknown { .. })),
        }
        let residue = kind == GitOpKind::Merge;
        assert_eq!(snap.blocks.len(), usize::from(residue));
        if residue {
            assert!(matches!(
                &snap.blocks[0].kind,
                BlockKind::MergeResidue { op_id: id, .. } if *id == op_id
            ));
        }
    }
    rig.stop(true).await;
}

/// S13 for git: a lock file that an interrupted write left blocks until a
/// refresh finds it gone. Atrium never deletes it.
#[tokio::test]
async fn an_interrupted_writes_lock_files_block_until_they_are_gone() {
    let mut rig = private_rig().await;
    let (root, feature) = with_feature(&rig).await;
    let mut c = rig.dev().await;
    add(&mut c, &root).await;
    let w = Watch::new(&rig).await;
    let (main, tree) = (main_of(&w), tree_at(&w, &feature));
    let index = root.join(".git/worktrees/feature/index.lock");
    // Not from a write of ours: nothing is blocked.
    fs::write(&index, "").unwrap();
    rig.stop(true).await;
    rig.boot(|_| {}).await;
    assert!(view(&rig).await.blocks.is_empty());
    rig.stop(true).await;
    let store = db(&rig).await;
    store
        .put_git_op(&GitOpSummary {
            op_id: GitOpId("op_0000000000000001".into()),
            worktree_id: tree.clone(),
            kind: GitOpKind::Commit,
            state: GitOpState::Running,
            started_at_ms: 1,
            finished_at_ms: None,
        })
        .await
        .unwrap();
    drop(store);
    let packed = root.join(".git/packed-refs.lock");
    fs::write(&packed, "").unwrap();
    // Twice: the second start finds the same locks and the same blocks.
    for _ in 0..2 {
        rig.boot(|_| {}).await;
        let blocks = view(&rig).await.blocks;
        let of = |path: &std::path::Path| {
            let found = blocks.iter().find(|b| {
                matches!(&b.kind, BlockKind::LockFile { path: p }
                    if std::path::Path::new(p) == path)
            });
            found.unwrap().resource.clone()
        };
        assert_eq!(blocks.len(), 2);
        assert!(
            matches!(of(&index), BlockedResource::Worktree { worktree_id } if worktree_id == tree)
        );
        assert!(matches!(of(&packed), BlockedResource::Root { .. }));
        rig.stop(true).await;
    }
    rig.boot(|_| {}).await;
    let mut c = rig.dev().await;
    let refresh = |id: &WorktreeId| Cmd::RefreshWorktree {
        worktree_id: id.clone(),
    };
    // Still there: the block stays, and so does the file.
    c.ok(refresh(&main)).await;
    assert_eq!(view(&rig).await.blocks.len(), 2);
    assert!(packed.exists() && index.exists());
    fs::remove_file(&packed).unwrap();
    c.ok(refresh(&main)).await;
    let blocks = view(&rig).await.blocks;
    assert_eq!(blocks.len(), 1);
    fs::write(root.join("a"), "").unwrap();
    let mut w = Watch::new(&rig).await;
    let before = head(&root).await;
    let outcome = run(&mut c, &mut w, commit_cmd(&main, &["a"], Some(&before))).await;
    assert!(matches!(outcome, GitOpOutcome::Committed { .. }));
    let head = head(&feature).await;
    let commit = commit_cmd(&tree, &["b"], Some(&head));
    assert_eq!(c.refused(commit).await, Code::Blocked);
    fs::remove_file(&index).unwrap();
    c.ok(refresh(&tree)).await;
    assert!(view(&rig).await.blocks.is_empty());
    rig.stop(true).await;
}

/// The paths of the root's `LockFile` blocks.
fn root_locks(blocks: &[Block]) -> Vec<std::path::PathBuf> {
    let path = |b: &Block| match (&b.kind, &b.resource) {
        (BlockKind::LockFile { path }, BlockedResource::Root { .. }) => Some(path.into()),
        _ => None,
    };
    blocks.iter().filter_map(path).collect()
}

/// S13: the branch of the push, not the one that the worktree's summary has
/// (`dev`) nor the one that is checked out by then (`later`).
#[tokio::test]
async fn a_lock_on_what_a_push_writes_is_found() {
    let mut rig = private_rig().await;
    let root = repo(&rig, "main").await;
    remote(&rig, &root).await;
    let mut c = rig.dev().await;
    add(&mut c, &root).await;
    let main = main_of(&Watch::new(&rig).await);
    git(&root, &["checkout", "-b", "release"]).await;
    let gate = Gate::hook(&rig, &root, "pre-push");
    let preview = push_preview(&mut c, &main).await;
    assert_eq!(preview.branch, "release");
    let push = Cmd::Push {
        preview_id: preview.preview_id,
    };
    start(&mut c, push).await;
    gate.started().await;
    git(&root, &["checkout", "-b", "later"]).await;
    let lock = root.join(".git/refs/remotes/origin/release.lock");
    fs::create_dir_all(lock.parent().unwrap()).unwrap();
    fs::write(&lock, "").unwrap();
    rig.stop(true).await;
    let blocks = db(&rig).await.blocks().await.unwrap();
    assert_eq!(root_locks(&blocks), [lock]);
}

/// The push itself went well, and noting it here didn't.
#[tokio::test]
async fn a_lock_that_kept_the_upstream_from_being_set_is_found() {
    let mut rig = private_rig().await;
    let root = repo(&rig, "main").await;
    let bare = remote(&rig, &root).await;
    let mut c = rig.dev().await;
    add(&mut c, &root).await;
    let mut w = Watch::new(&rig).await;
    let preview = push_preview(&mut c, &main_of(&w)).await;
    let lock = root.join(".git/refs/remotes/origin/dev.lock");
    fs::create_dir_all(lock.parent().unwrap()).unwrap();
    fs::write(&lock, "").unwrap();
    let push = Cmd::Push {
        preview_id: preview.preview_id,
    };
    let outcome = run(&mut c, &mut w, push).await;
    let commit = head(&root).await;
    assert_eq!(git(&bare, &["rev-parse", "dev"]).await, commit);
    let upstream_set = false;
    let pushed = GitOpOutcome::Pushed {
        commit,
        upstream_set,
    };
    assert_eq!(outcome, pushed);
    let blocks: Vec<_> = w.blocks.values().cloned().collect();
    assert_eq!(root_locks(&blocks), [lock]);
    rig.stop(true).await;
}

/// S13 at a start: what is known of a crashed push is its kind, and of a
/// commit, the checkout. The user had switched the branch of both.
#[tokio::test]
async fn the_locks_of_a_crashed_push_and_commit_are_found() {
    let mut rig = private_rig().await;
    let (root, feature) = with_feature(&rig).await;
    add(&mut rig.dev().await, &root).await;
    let w = Watch::new(&rig).await;
    let (main, tree) = (main_of(&w), tree_at(&w, &feature));
    rig.stop(true).await;
    git(&root, &["checkout", "-b", "release"]).await;
    git(&feature, &["checkout", "-b", "switched"]).await;
    let mut locks = [
        ".git/refs/heads/switched.lock",
        ".git/refs/remotes/origin/release.lock",
    ]
    .map(|lock| root.join(lock));
    for lock in &locks {
        fs::create_dir_all(lock.parent().unwrap()).unwrap();
        fs::write(lock, "").unwrap();
    }
    let store = db(&rig).await;
    for (n, worktree_id, kind) in [(1, main, GitOpKind::Push), (2, tree, GitOpKind::Commit)] {
        let op = GitOpSummary {
            op_id: GitOpId(format!("op_{n:016x}")),
            worktree_id,
            kind,
            state: GitOpState::Running,
            started_at_ms: n,
            finished_at_ms: None,
        };
        store.put_git_op(&op).await.unwrap();
    }
    drop(store);
    rig.boot(|_| {}).await;
    let mut found = root_locks(&view(&rig).await.blocks);
    found.sort();
    locks.sort();
    assert_eq!(found, locks);
    rig.stop(true).await;
}

/// S3, S7: git itself would go along with each of these, and commit to
/// another branch than the one that the user was shown.
#[tokio::test]
async fn a_worktree_replaced_by_another_one_is_refused() {
    let mut rig = private_rig().await;
    let (root, feature) = with_feature(&rig).await;
    let other = feature.with_file_name("other");
    let shown = other.to_str().unwrap();
    git(&root, &["worktree", "add", "-b", "other", shown]).await;
    let mut c = rig.dev().await;
    add(&mut c, &root).await;
    let mut w = Watch::new(&rig).await;
    let tree = tree_at(&w, &feature);
    let aside = feature.with_file_name("aside");
    fs::rename(&feature, &aside).unwrap();
    // Links to the main checkout and to where its own folder went, then
    // another worktree in its place.
    for link in [Some(&root), Some(&aside), None] {
        let _ = fs::remove_file(&feature);
        let there = if let Some(to) = link {
            std::os::unix::fs::symlink(to, &feature).unwrap();
            to
        } else {
            fs::rename(&other, &feature).unwrap();
            &feature
        };
        fs::write(there.join("a"), "a").unwrap();
        let before = head(there).await;
        let commit = commit_cmd(&tree, &["a"], Some(&before));
        let outcome = run(&mut c, &mut w, commit).await;
        assert_eq!(refusal(&outcome), GitRefusal::Precondition);
        assert_eq!(head(there).await, before);
        for read in [
            Cmd::GetDiff {
                worktree_id: tree.clone(),
                scope: DiffScope::Uncommitted,
            },
            Cmd::PreparePush {
                worktree_id: tree.clone(),
                remote: None,
            },
        ] {
            assert_eq!(c.refused(read).await, Code::Precondition);
        }
    }
    rig.stop(true).await;
}

/// The fake `gh` does what a file in its folder says.
#[tokio::test]
async fn pull_request_outcomes() {
    let name = "pull_request_outcomes";
    let gh = "printf '%s\\n' \"$@\" > \"$HOME/gh-args\"\n\
              if test -e \"$HOME/gh-fail\"; then echo 'no such repository' >&2; exit 1; fi\n\
              if test -e \"$HOME/gh-url\"; then cat \"$HOME/gh-url\"; exit; fi\n\
              if test -e \"$HOME/gh-wait\"; then echo $$ > \"$HOME/gh-pid\"; exec sleep 120; fi\n\
              echo https://example.invalid/pull/1";
    if isolated(name, "", gh).await.is_none() {
        return;
    }
    let mut rig = private_rig().await;
    let (root, feature) = with_feature(&rig).await;
    let mut c = rig.dev().await;
    add(&mut c, &root).await;
    let mut w = Watch::new(&rig).await;
    let tree = tree_at(&w, &feature);
    let cmd = |draft| Cmd::CreatePullRequest {
        worktree_id: tree.clone(),
        request: PullRequestRequest {
            base: "dev".into(),
            title: "--web".into(),
            body: "line\nline".into(),
            draft,
        },
    };
    assert_eq!(
        run(&mut c, &mut w, cmd(true)).await,
        GitOpOutcome::PullRequest {
            url: "https://example.invalid/pull/1".into()
        }
    );
    let args = fs::read_to_string(rig.home.join("gh-args")).unwrap();
    assert!(args.contains("--head\nfeature\n--title\n--web\n--body\nline\nline\n--draft\n"));
    let url = rig.home.join("gh-url");
    fs::write(&url, format!("https://{}", "a".repeat(MAX_PATH_BYTES - 9))).unwrap();
    assert!(matches!(run(&mut c, &mut w, cmd(false)).await,
        GitOpOutcome::Unknown { message } if message.contains("URL")));
    fs::remove_file(url).unwrap();
    fs::write(rig.home.join("gh-fail"), "").unwrap();
    let outcome = run(&mut c, &mut w, cmd(false)).await;
    assert!(
        matches!(&outcome, GitOpOutcome::Failed { message, .. } if message == "no such repository"),
        "{outcome:?}"
    );
    fs::remove_file(rig.home.join("gh-fail")).unwrap();
    fs::write(rig.home.join("gh-wait"), "").unwrap();
    let op = start(&mut c, cmd(false)).await;
    let pid = rig.home.join("gh-pid");
    common::until(|| fs::read_to_string(&pid).is_ok_and(|p| p.ends_with('\n'))).await;
    // It holds no root lock.
    fs::write(feature.join("a"), "").unwrap();
    let before = head(&feature).await;
    let commit = run(&mut c, &mut w, commit_cmd(&tree, &["a"], Some(&before))).await;
    assert!(matches!(commit, GitOpOutcome::Committed { .. }));
    c.ok(Cmd::CancelGitOperation {
        op_id: op.op_id.clone(),
    })
    .await;
    let outcome = w.outcome(&op.op_id).await;
    assert!(
        matches!(outcome, GitOpOutcome::Unknown { .. }),
        "{outcome:?}"
    );
    process_gone(fs::read_to_string(&pid).unwrap().trim().parse().unwrap()).await;
    rig.stop(true).await;
}

/// S4: the URL's credentials are in no preview and no message, wherever the
/// message was cut.
#[tokio::test]
async fn a_pushs_credentials_are_never_shown() {
    let mut rig = private_rig().await;
    let root = repo(&rig, "main").await;
    let bare = remote(&rig, &root).await;
    let mut c = rig.dev().await;
    add(&mut c, &root).await;
    let mut w = Watch::new(&rig).await;
    let main = main_of(&w);
    // In ssh's place, a script that runs here what ssh would run there. Git
    // connects before the hook, and then tells it the whole URL.
    let ssh = rig.folder.path().canonicalize().unwrap().join("ssh");
    script(&ssh, "for last; do :; done; exec sh -c \"$last\"");
    let ssh = ssh.to_str().unwrap();
    git(&root, &["config", "core.sshCommand", ssh]).await;
    git(&root, &["config", "ssh.variant", "simple"]).await;
    // Most of what the hook prints is password, so any cut is inside one.
    // 30 KB of it, of which `atrium-git` keeps the last 16.
    let shown = format!("ssh://host.invalid{}", bare.display());
    let url = shown.replace("://", &format!("://me:{}@", "secret".repeat(150)));
    git(&root, &["remote", "set-url", "origin", &url]).await;
    script(
        &root.join(".git/hooks/pre-push"),
        "touch hook-ran; for i in 1 2 3 4 5 6; do for j in 1 2 3 4 5; do echo \"to $2\" >&2; done; done; exit 1",
    );
    let preview = push_preview(&mut c, &main).await;
    assert_eq!(preview.url_display, shown);
    let push = Cmd::Push {
        preview_id: preview.preview_id,
    };
    let outcome = run(&mut c, &mut w, push).await;
    let GitOpOutcome::Failed { message, .. } = outcome else {
        panic!("{outcome:?}")
    };
    assert!(!message.contains(&shown), "no hook output");
    assert!(root.join("hook-ran").exists());
    assert!(!message.contains("secret"), "{message}");
    assert!(!message.contains('@'), "{message}");
    rig.stop(true).await;
}

/// Two clients, one preview: it is used once.
#[tokio::test]
async fn a_preview_serves_one_of_two_simultaneous_commands() {
    let mut rig = Rig::in_folder(private_folder());
    rig.boot(|_| {}).await;
    let root = repo(&rig, "main").await;
    remote(&rig, &root).await;
    let (mut a, mut b) = (rig.dev().await, rig.dev().await);
    add(&mut a, &root).await;
    let mut w = Watch::new(&rig).await;
    let preview = push_preview(&mut a, &main_of(&w)).await;
    let push = || Cmd::Push {
        preview_id: preview.preview_id.clone(),
    };
    let (first, second) = tokio::join!(start(&mut a, push()), start(&mut b, push()));
    let outcomes = [
        w.outcome(&first.op_id).await,
        w.outcome(&second.op_id).await,
    ];
    let pushed = |o: &&GitOpOutcome| matches!(o, GitOpOutcome::Pushed { .. });
    let expired = |o: &&GitOpOutcome| {
        matches!(
            o,
            GitOpOutcome::Refused {
                code: GitRefusal::PreviewExpired,
                ..
            }
        )
    };
    assert_eq!(outcomes.iter().filter(pushed).count(), 1, "{outcomes:?}");
    assert_eq!(outcomes.iter().filter(expired).count(), 1, "{outcomes:?}");
    rig.stop(true).await;
}

/// S14, the limits of this file's commands.
#[tokio::test]
async fn commit_and_pull_request_limits() {
    let mut rig = private_rig().await;
    let root = repo(&rig, "main").await;
    let mut c = rig.dev().await;
    add(&mut c, &root).await;
    let main = main_of(&Watch::new(&rig).await);
    let request = CommitRequest {
        files: vec![file_id("a")],
        message: "m".into(),
        expected_head: None,
    };
    let bad = [
        CommitRequest {
            files: vec![],
            ..request.clone()
        },
        CommitRequest {
            files: vec![file_id("a"); MAX_COMMIT_FILES + 1],
            ..request.clone()
        },
        CommitRequest {
            message: " \n".into(),
            ..request.clone()
        },
    ];
    for request in bad {
        let cmd = Cmd::Commit {
            worktree_id: main.clone(),
            request,
        };
        assert_eq!(c.refused(cmd).await, Code::Invalid);
    }
    assert!(view(&rig).await.ops.is_empty(), "nothing was started");
    rig.stop(true).await;
}

#[tokio::test]
async fn decoded_push_secret_never_persists() {
    let script_body = r#"case " $* " in *' get-url '*) if test -f "$HOME/fail"; then echo sensitive >&2; exit 128; fi;; esac"#;
    let Some(_tools) = isolated("decoded_push_secret_never_persists", script_body, "exit 9").await
    else {
        return;
    };
    let mut rig = private_rig().await;
    let root = repo(&rig, "main").await;
    git(
        &root,
        &[
            "remote",
            "add",
            "origin",
            "ssh://me%3Asecret@host.invalid/a",
        ],
    )
    .await;
    let ssh = rig.home.join("ssh");
    script(
        &ssh,
        r#"echo "$1" > "$HOME/argument"; echo "$1" >&2; exit 1"#,
    );
    git(&root, &["config", "core.sshCommand", ssh.to_str().unwrap()]).await;
    git(&root, &["config", "ssh.variant", "simple"]).await;
    let mut c = rig.dev().await;
    add(&mut c, &root).await;
    let mut w = Watch::new(&rig).await;
    let main = main_of(&w);
    let push = async |c: &mut common::Wire| Cmd::Push {
        preview_id: push_preview(c, &main).await.preview_id,
    };
    let cmd = push(&mut c).await;
    let result = run(&mut c, &mut w, cmd).await;
    assert!(
        fs::read_to_string(rig.home.join("argument"))
            .unwrap()
            .contains("me:secret")
    );
    assert!(
        matches!(&result, GitOpOutcome::Failed{message,..} if !message.contains("secret") && message.contains("128")),
        "{result:?}"
    );
    let cmd = push(&mut c).await;
    fs::write(rig.home.join("fail"), "").unwrap();
    let error = c
        .command(Cmd::PreparePush {
            worktree_id: main,
            remote: None,
        })
        .await
        .unwrap_err();
    assert!(!error.1.contains("sensitive"));
    let result = run(&mut c, &mut w, cmd).await;
    assert_eq!(refusal(&result), GitRefusal::PreviewChanged);
    assert!(!format!("{result:?}").contains("sensitive"));
    rig.stop(true).await;
    let history = format!("{:?}", db(&rig).await.git_ops().await.unwrap());
    assert!(!history.contains("secret") && !history.contains("sensitive"));
}

#[tokio::test]
async fn preview_expires_during_git_revalidation() {
    let barrier = r#"case " $* " in *' get-url '*|*' status '*)
    if test -f "$HOME/hold"; then
        touch "$HOME/held"; while test -f "$HOME/hold"; do sleep 0.02; done
    fi;; esac"#;
    let Some(tools) = isolated("preview_expires_during_git_revalidation", barrier, "exit 9").await
    else {
        return;
    };
    let mut rig = Rig::in_folder(private_folder());
    let ttl = std::time::Duration::from_secs(2);
    rig.boot(|opts| opts.preview_ttl = ttl).await;
    let (root, linked) = with_feature(&rig).await;
    remote(&rig, &root).await;
    let mut c = rig.dev().await;
    add(&mut c, &root).await;
    let mut w = Watch::new(&rig).await;
    let before = head(&root).await;
    for verb in ["push", "merge"] {
        let cmd = if verb == "push" {
            Cmd::Push {
                preview_id: push_preview(&mut c, &main_of(&w)).await.preview_id,
            }
        } else {
            Cmd::Merge {
                preview_id: merge_preview(&mut c, &tree_at(&w, &linked), "dev")
                    .await
                    .preview_id,
            }
        };
        let by = tokio::time::Instant::now() + ttl;
        tools.calls();
        fs::write(rig.home.join("hold"), "").unwrap();
        let op = start(&mut c, cmd).await;
        soon(common::until(|| rig.home.join("held").exists())).await;
        tokio::time::sleep_until(by).await;
        fs::remove_file(rig.home.join("hold")).unwrap();
        let outcome = w.outcome(&op.op_id).await;
        assert_eq!(refusal(&outcome), GitRefusal::PreviewExpired);
        assert!(!ran(&tools.calls(), verb));
        fs::remove_file(rig.home.join("held")).unwrap();
    }
    assert_eq!(head(&root).await, before);
    rig.stop(true).await;
}

#[tokio::test]
async fn cleaned_write_can_leave_locks() {
    let mut rig = private_rig().await;
    let root = repo(&rig, "main").await;
    let mut c = rig.dev().await;
    add(&mut c, &root).await;
    let mut w = Watch::new(&rig).await;
    let gate = Gate::hook(&rig, &root, "pre-commit");
    fs::write(root.join("a"), "new").unwrap();
    let op = start(
        &mut c,
        commit_cmd(&main_of(&w), &["a"], Some(&head(&root).await)),
    )
    .await;
    gate.started().await;
    let lock = root.join(".git/refs/heads/dev.lock");
    fs::write(&lock, "").unwrap();
    c.ok(Cmd::CancelGitOperation {
        op_id: op.op_id.clone(),
    })
    .await;
    let outcome = w.outcome(&op.op_id).await;
    assert_eq!(outcome, GitOpOutcome::Cancelled { cleaned: true });
    assert_eq!(root_locks(&view(&rig).await.blocks), [lock]);
    rig.stop(true).await;
}

/// Where Atrium can't look for the lock files of a crashed write, it says so
/// in a block, and a lock's block outlives a repository that is out of reach.
#[tokio::test]
async fn a_failed_look_for_locks_is_not_an_absence() {
    let mut rig = private_rig().await;
    let root = repo(&rig, "main").await;
    add(&mut rig.dev().await, &root).await;
    let main = main_of(&Watch::new(&rig).await);
    rig.stop(true).await;
    let crash = async |rig: &Rig, n: u64| {
        let op = GitOpSummary {
            op_id: GitOpId(format!("op_{n:016x}")),
            worktree_id: main.clone(),
            kind: GitOpKind::Commit,
            state: GitOpState::Running,
            started_at_ms: n,
            finished_at_ms: None,
        };
        db(rig).await.put_git_op(&op).await.unwrap();
    };
    crash(&rig, 1).await;
    let hidden = root.join(".git/refs/tags");
    fs::set_permissions(&hidden, fs::Permissions::from_mode(0o000)).unwrap();
    rig.boot(|_| {}).await;
    fs::set_permissions(&hidden, fs::Permissions::from_mode(0o755)).unwrap();
    let blocks = view(&rig).await.blocks;
    let [block] = &blocks[..] else {
        panic!("{blocks:?}");
    };
    assert!(matches!(block.resource, BlockedResource::Root { .. }));
    assert!(matches!(block.kind, BlockKind::CleanupUnverified { .. }));
    let ack = Cmd::AcknowledgeBlock {
        block_id: block.block_id.clone(),
    };
    rig.dev().await.ok(ack).await;
    rig.stop(true).await;

    // A path that fits on disk but not on the wire cannot be refreshed
    // by a partial name. The uncertainty must still be acknowledgeable.
    crash(&rig, 2).await;
    let long = hidden
        .join("\"".repeat(180))
        .join("\"".repeat(180))
        .join(format!("{}.lock", "\"".repeat(180)));
    fs::create_dir_all(long.parent().unwrap()).unwrap();
    fs::write(&long, "").unwrap();
    rig.boot(|_| {}).await;
    let blocks = view(&rig).await.blocks;
    assert_eq!(blocks.len(), 1);
    assert!(matches!(
        blocks[0].kind,
        BlockKind::CleanupUnverified { .. }
    ));
    assert!(long.exists());
    fs::remove_file(long).unwrap();
    rig.dev()
        .await
        .ok(Cmd::AcknowledgeBlock {
            block_id: blocks[0].block_id.clone(),
        })
        .await;
    rig.stop(true).await;
    crash(&rig, 3).await;
    let lock = root.join(".git/refs/heads/dev.lock");
    fs::write(&lock, "").unwrap();
    rig.boot(|_| {}).await;
    let locks = std::slice::from_ref(&lock);
    assert_eq!(root_locks(&view(&rig).await.blocks), locks);
    let away = root.with_file_name("away");
    fs::rename(&root, &away).unwrap();
    let refresh = Cmd::RefreshWorktree { worktree_id: main };
    // ENOTDIR is not proof of absence. ENOENT is, even for an ancestor.
    fs::write(&root, "not a directory").unwrap();
    rig.dev().await.refused(refresh.clone()).await;
    assert_eq!(root_locks(&view(&rig).await.blocks), locks);
    fs::remove_file(&root).unwrap();
    rig.dev().await.refused(refresh.clone()).await;
    assert!(view(&rig).await.blocks.is_empty());
    fs::rename(&away, &root).unwrap();
    assert!(lock.exists());
    fs::remove_file(&lock).unwrap();
    rig.dev().await.ok(refresh).await;
    assert!(view(&rig).await.blocks.is_empty());
    rig.stop(true).await;
}

#[tokio::test]
async fn older_interrupted_writer_survives_pruning() {
    let mut rig = private_rig().await;
    let root = repo(&rig, "main").await;
    add(&mut rig.dev().await, &root).await;
    let main = main_of(&Watch::new(&rig).await);
    rig.stop(true).await;
    let store = db(&rig).await;
    for i in 0..=GIT_OPS_KEPT_PER_WORKTREE + 1 {
        store
            .put_git_op(&GitOpSummary {
                worktree_id: main.clone(),
                op_id: GitOpId(format!("op_{i:016x}")),
                kind: if i == 0 {
                    GitOpKind::Push
                } else {
                    GitOpKind::Commit
                },
                started_at_ms: i as u64 + 1,
                finished_at_ms: (i > 0).then_some(i as u64 + 2),
                state: if i == 0 {
                    GitOpState::Running
                } else {
                    GitOpState::Finished {
                        outcome: GitOpOutcome::Cancelled { cleaned: true },
                    }
                },
            })
            .await
            .unwrap();
    }
    drop(store);
    let lock = root.join(".git/refs/remotes/origin/dev.lock");
    fs::create_dir_all(lock.parent().unwrap()).unwrap();
    fs::write(&lock, "").unwrap();
    rig.boot(|_| {}).await;
    assert_eq!(root_locks(&view(&rig).await.blocks), [lock]);
    rig.stop(true).await;
}
