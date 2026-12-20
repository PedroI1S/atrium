//! M2 stage 1 tests (contract `docs/contracts/m2-stage1.md`): Daemon: worktrees.
//!
//! The orchestrator wrote the stubs; their bodies are M2S1-07a's, which
//! un-ignores each one as it implements it (contract §8).

mod common;
mod m2s1_git_support;
mod m2s1_support;

use atrium_core::store::SqliteStore;
use atrium_core::{Store, WorktreeRecord};
use atrium_protocol::agent::{AgentEvent, AgentEventEnvelope, Provider, ToolKind};
use atrium_protocol::git::*;
use atrium_protocol::limits::*;
use atrium_protocol::wire::{DaemonCommand as Cmd, ErrorCode as Code};
use atrium_protocol::workspace::*;
use common::{Rig, native, soon};
use m2s1_git_support::*;
use m2s1_support::*;
use std::fs;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};

fn refresh_cmd(tree: &WorktreeId) -> Cmd {
    Cmd::RefreshWorktree {
        worktree_id: tree.clone(),
    }
}

async fn branches(root: &Path) -> Vec<String> {
    let names = git(root, &["branch", "--format=%(refname:short)"]).await;
    names.lines().map(str::to_owned).collect()
}

/// Requirement 2, S18.
#[tokio::test]
async fn req2_discovery_up_to_cap_with_default_base() {
    // One worktree fewer than the cap: the main checkout takes a place.
    let mut rig = private_rig().await;
    let root = repo(&rig, "main").await;
    let head = head(&root).await;
    let link = |i: usize| {
        let wt = root.parent().unwrap().join(format!("link{i:04}"));
        let admin = root.join(format!(".git/worktrees/link{i:04}"));
        fs::create_dir_all(&admin).unwrap();
        fs::create_dir(&wt).unwrap();
        fs::write(wt.join(".git"), format!("gitdir: {}\n", admin.display())).unwrap();
        fs::write(admin.join("gitdir"), format!("{}/.git\n", wt.display())).unwrap();
        fs::write(admin.join("commondir"), "../..\n").unwrap();
        fs::write(admin.join("HEAD"), format!("{head}\n")).unwrap();
    };
    (0..MAX_WORKTREES_TOTAL - 2).for_each(link);
    let mut c = rig.dev().await;
    let ws = add(&mut c, &root).await;
    assert_eq!(ws.roots[0].omitted_worktrees, 0);
    let mut w = Watch::new(&rig).await;
    assert_eq!(w.trees.len(), MAX_WORKTREES_TOTAL - 1);
    for tree in w.trees.values() {
        match tree.kind {
            WorktreeKind::Main => assert_eq!(tree.base, None),
            _ => assert_eq!(
                tree.base,
                Some(BaseRef {
                    name: "dev".into(),
                    commit: head.clone()
                })
            ),
        }
        assert_eq!(tree.git, None, "S9: nothing was read");
    }
    // The last place, and then none: refused before anything is made.
    created(&mut c, &mut w, &ws, "last").await;
    let one_more = create_cmd(&ws, "one more", None);
    assert_eq!(c.refused(one_more).await, Code::LimitReached);
    assert!(!root.with_file_name("main-wt").join("one-more").exists());
    assert!(!branches(&root).await.contains(&"atrium/one-more".into()));
    // A removal frees one.
    let last = w.trees.values().find(|t| t.kind == WorktreeKind::Owned);
    let last = last.unwrap().worktree_id.clone();
    c.ok(remove_cmd(&last, false, BranchDeletion::Force)).await;
    w.removed(&last).await.unwrap();
    created(&mut c, &mut w, &ws, "one more").await;
    rig.stop(true).await;
}

#[tokio::test]
async fn changes_base_cannot_authorize_deletion() {
    let mut rig = private_rig().await;
    let root = repo(&rig, "main").await;
    let mut c = rig.dev().await;
    let ws = add(&mut c, &root).await;
    let mut w = Watch::new(&rig).await;
    for name in ["self", "detached", "unborn", "alias", "same"] {
        let tree = created(&mut c, &mut w, &ws, name).await;
        let branch = tree.branch.unwrap();
        let id = tree.worktree_id;
        let path = Path::new(&tree.path);
        if name == "self" {
            commit_file(path, "only", "unique").await;
            c.ok(Cmd::SetWorktreeBase {
                worktree_id: id.clone(),
                base: branch.clone(),
            })
            .await;
        }
        let tip = head(path).await;
        match name {
            "detached" => {
                git(&root, &["checkout", "--detach"]).await;
            }
            "unborn" => {
                git(&root, &["symbolic-ref", "HEAD", "refs/heads/unborn"]).await;
            }
            "alias" => {
                git(
                    &root,
                    &["symbolic-ref", "refs/heads/alias", "refs/heads/dev"],
                )
                .await;
                git(&root, &["symbolic-ref", "HEAD", "refs/heads/alias"]).await;
            }
            "same" => {
                git(path, &["checkout", "--detach"]).await;
                git(&root, &["checkout", &branch]).await;
            }
            _ => {}
        }
        c.ok(remove_cmd(&id, false, BranchDeletion::IfMerged)).await;
        if name == "self" {
            w.removed(&id).await.unwrap();
        } else {
            let message = w.removed(&id).await.unwrap_err();
            assert!(message.contains("kept"), "{message}");
            c.ok(remove_cmd(&id, false, BranchDeletion::Keep)).await;
            w.forget_failure(&id);
            w.removed(&id).await.unwrap();
        }
        assert_eq!(git(&root, &["rev-parse", &branch]).await, tip);
        git(&root, &["symbolic-ref", "HEAD", "refs/heads/dev"]).await;
    }
    rig.stop(true).await;
}

/// Git says the same of a branch that it can't read as of one that isn't
/// there: neither is taken for free, nor for deleted.
#[tokio::test]
async fn a_branch_that_cant_be_read_is_not_absent() {
    let mut rig = private_rig().await;
    let root = repo(&rig, "main").await;
    let mut c = rig.dev().await;
    let ws = add(&mut c, &root).await;
    let mut w = Watch::new(&rig).await;
    let tree = created(&mut c, &mut w, &ws, "mine").await;
    let unknown = "1234567890123456789012345678901234567890\n";
    for (name, broken) in [("mine", "garbage\n"), ("mine", unknown), ("new", unknown)] {
        let file = root.join(".git/refs/heads/atrium").join(name);
        fs::write(&file, broken).unwrap();
        let cmd = match name {
            "new" => create_cmd(&ws, name, None),
            _ => remove_cmd(&tree.worktree_id, true, BranchDeletion::Force),
        };
        assert_eq!(c.refused(cmd).await, Code::GitFailed, "{broken:?}");
        assert_eq!(fs::read_to_string(&file).unwrap(), broken);
    }
    // One that only `packed-refs` has.
    let packed = root.join(".git/packed-refs");
    fs::write(
        &packed,
        format!("{} refs/heads/atrium/old\n", unknown.trim()),
    )
    .unwrap();
    assert_eq!(
        c.refused(create_cmd(&ws, "old", None)).await,
        Code::GitFailed
    );
    assert!(Path::new(&tree.path).exists());
    assert_eq!(Watch::new(&rig).await.trees.len(), 2);
    rig.stop(true).await;
}

#[tokio::test]
async fn lookup_error_keeps_record() {
    let script = r#"case "$*" in
        *'refs/heads/atrium/mine^{commit}'*) if test -f "$HOME/fail"; then echo "fatal: I/O error" >&2; exit 128; fi ;;
        *'worktree remove '*) "$real" "$@" || exit 2
            touch .git/refs/heads/mine.lock
            exit 1 ;;
    esac"#;
    let Some(_) = isolated("lookup_error_keeps_record", script, "exit 9").await else {
        return;
    };
    let mut rig = private_rig().await;
    let root = repo(&rig, "main").await;
    let mut c = rig.dev().await;
    let ws = add(&mut c, &root).await;
    let mut w = Watch::new(&rig).await;
    let tree = created(&mut c, &mut w, &ws, "mine").await;
    let id = tree.worktree_id;
    fs::write(rig.home.join("fail"), "").unwrap();
    assert_eq!(
        c.refused(remove_cmd(&id, false, BranchDeletion::Force))
            .await,
        Code::GitFailed
    );
    assert!(Path::new(&tree.path).exists());
    assert!(Watch::new(&rig).await.trees.contains_key(&id));
    assert!(branches(&root).await.contains(&"atrium/mine".into()));
    // Git removed the folder but returned failure and left a lock.
    // Report the block and the end together, without trying to delete
    // the record that the block protects.
    fs::remove_file(rig.home.join("fail")).unwrap();
    c.ok(remove_cmd(&id, true, BranchDeletion::Keep)).await;
    let message = w.removed(&id).await.unwrap_err();
    assert!(message.contains("safety block"), "{message}");
    assert_eq!(w.blocks.len(), 1);
    assert!(!Path::new(&tree.path).exists());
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
async fn expired_reservation_cannot_recover() {
    let mut rig = private_rig().await;
    let root = repo(&rig, "main").await;
    let ws = add(&mut rig.dev().await, &root).await;
    git(&root, &["branch", "reserved"]).await;
    rig.stop(true).await;
    let id = WorktreeId("wt_1234567890abcdef".into());
    let row = WorktreeRecord {
        worktree_id: id.clone(),
        root_id: ws.roots[0].root_id.clone(),
        path: rig.home.join("gone"),
        kind: WorktreeKind::Owned,
        branch: Some("reserved".into()),
        base: None,
        leaf: None,
        state: WorktreeState::Removing,
        op: None,
        verdict_seq: 0,
        created_ms: 1,
        updated_ms: 2,
    };
    db(&rig).await.put_worktree(&row).await.unwrap();
    rig.boot(|_| {}).await;
    assert!(matches!(
        Watch::new(&rig).await.trees[&id].state,
        WorktreeState::Failed { .. }
    ));
    assert!(branches(&root).await.contains(&"reserved".into()));
    rig.stop(true).await;
}

#[tokio::test]
async fn escaped_semantic_boundaries() {
    let mut rig = private_rig().await;
    let root = repo(&rig, "main").await;
    let mut c = rig.dev().await;
    let ws = add(&mut c, &root).await;
    let mut w = Watch::new(&rig).await;
    let tree = main_of(&w);
    let commit = |message| Cmd::Commit {
        worktree_id: tree.clone(),
        request: CommitRequest {
            message,
            files: vec![file_id("f")],
            expected_head: w.trees[&tree].head.clone(),
        },
    };
    let limit = MAX_COMMIT_MESSAGE_BYTES;
    let exact = format!("{}\"\\\x01", "x".repeat(limit - 12));
    assert_eq!(serde_json::to_vec(&exact).unwrap().len(), limit);
    for text in [format!("{exact}!"), "\\".repeat(limit / 2 + 1)] {
        assert_eq!(c.refused(commit(text)).await, Code::Invalid);
    }
    let pr = |title, body| Cmd::CreatePullRequest {
        worktree_id: tree.clone(),
        request: PullRequestRequest {
            title,
            body,
            base: "dev".into(),
            draft: false,
        },
    };
    for cmd in [
        pr("\"".repeat(MAX_PR_TITLE_BYTES / 2), "".into()),
        pr("title".into(), "\n".repeat(MAX_PR_BODY_BYTES / 2)),
        create_cmd(&ws, "name", Some(&"\"".repeat(MAX_REF_BYTES / 2))),
        Cmd::PreparePush {
            worktree_id: tree.clone(),
            remote: Some("x".repeat(MAX_REMOTE_NAME_BYTES - 1)),
        },
    ] {
        assert_eq!(c.refused(cmd).await, Code::Invalid);
    }
    fs::write(root.join("f"), "one").unwrap();
    let accepted = commit(exact);
    assert!(matches!(
        run(&mut c, &mut w, accepted).await,
        GitOpOutcome::Committed { .. }
    ));
    let long = PathBuf::from("\"".repeat(180))
        .join("\"".repeat(180))
        .join("\"".repeat(180));
    fs::create_dir_all(root.join(long.parent().unwrap())).unwrap();
    fs::write(root.join(long), "x").unwrap();
    let diff: DiffSummary = serde_json::from_value(
        c.ok(Cmd::GetDiff {
            worktree_id: tree.clone(),
            scope: DiffScope::Uncommitted,
        })
        .await,
    )
    .unwrap();
    assert!(diff.files.is_empty());
    assert_eq!(diff.omitted_files, 1);
    let branch = "\"".repeat(130);
    git(&root, &["checkout", "-b", &branch]).await;
    assert_eq!(
        c.refused(Cmd::GetCommitInfo {
            worktree_id: tree.clone()
        })
        .await,
        Code::Precondition
    );
    assert_eq!(c.refused(refresh_cmd(&tree)).await, Code::Precondition);
    assert_eq!(
        c.refused(create_cmd(&ws, "default", None)).await,
        Code::Precondition
    );
    git(&root, &["checkout", "dev"]).await;
    fs::write(
        root.join("atrium.toml"),
        format!("[worktree]\nbase = '{branch}'\n"),
    )
    .unwrap();
    let sha256 = config(&mut c, &ws).await.sha256.unwrap();
    c.ok(trust_cmd(&ws, sha256)).await;
    assert_eq!(
        c.refused(create_cmd(&ws, "configured", None)).await,
        Code::Precondition
    );
    assert_eq!(view(&rig).await.trees.len(), 1);
    rig.stop(true).await;
}

#[tokio::test]
async fn configured_push_and_upstream_names_fit_on_the_wire() {
    let mut rig = private_rig().await;
    let root = repo(&rig, "main").await;
    let mut c = rig.dev().await;
    add(&mut c, &root).await;
    let tree = main_of(&Watch::new(&rig).await);
    let push = Cmd::PreparePush {
        worktree_id: tree.clone(),
        remote: None,
    };
    let name = "x".repeat(MAX_REMOTE_NAME_BYTES - 1);
    git(&root, &["remote", "add", &name, "file:///unused"]).await;
    git(&root, &["config", "branch.dev.remote", &name]).await;
    assert_eq!(c.refused(push.clone()).await, Code::Precondition);
    // Too long only as JSON: git looks for a file of this name too, and macOS
    // takes no path of more than 1024 bytes.
    let url = format!("file:///{}", "\"".repeat(MAX_PATH_BYTES / 2));
    git(&root, &["remote", "add", "origin", &url]).await;
    git(&root, &["config", "branch.dev.remote", "origin"]).await;
    let (code, message) = c.command(push).await.unwrap_err();
    assert_eq!(code, Code::Precondition);
    assert!(message.contains("URL is too long"), "{message}");
    let remote_branch = "x".repeat(248);
    git(
        &root,
        &[
            "update-ref",
            &format!("refs/remotes/origin/{remote_branch}"),
            "HEAD",
        ],
    )
    .await;
    git(
        &root,
        &[
            "config",
            "branch.dev.merge",
            &format!("refs/heads/{remote_branch}"),
        ],
    )
    .await;
    let (code, message) = c.command(refresh_cmd(&tree)).await.unwrap_err();
    assert_eq!(code, Code::Precondition);
    assert!(
        message.contains("upstream") && message.contains("dev"),
        "{message}"
    );
    rig.stop(true).await;
}

/// S7.
#[tokio::test]
async fn s7_create_and_remove_owned_worktree() {
    let mut rig = private_rig().await;
    let root = repo(&rig, "main").await;
    let base = commit_file(&root, "tracked", "one\n").await;
    let mut c = rig.dev().await;
    let ws = add(&mut c, &root).await;
    let mut w = Watch::new(&rig).await;
    let home = root.parent().unwrap();

    let tree = created(&mut c, &mut w, &ws, "Fix: login").await;
    let path = home.join("main-wt/fix-login");
    assert_eq!(Path::new(&tree.path), path);
    assert_eq!(tree.kind, WorktreeKind::Owned);
    // What Atrium didn't create, it doesn't remove.
    let main = remove_cmd(&main_of(&w), true, BranchDeletion::Force);
    let (code, message) = c.command(main).await.unwrap_err();
    assert_eq!(code, Code::Precondition);
    assert!(message.contains("it created"), "{message}");
    assert_eq!(tree.branch.as_deref(), Some("atrium/fix-login"));
    assert_eq!(tree.head.as_ref(), Some(&base));
    assert_eq!(
        tree.base,
        Some(BaseRef {
            name: "dev".into(),
            commit: base.clone()
        })
    );
    assert_eq!(head(&path).await, base);
    assert_eq!(
        git(&path, &["branch", "--show-current"]).await,
        "atrium/fix-login"
    );
    // The branch follows nothing, so a push never goes to the base.
    let upstream = git(&root, &["for-each-ref", "--format=%(upstream)"]).await;
    assert_eq!(upstream.trim(), "");
    // A name that is taken, by the folder or by the branch.
    for name in ["fix login", "FIX-login"] {
        assert_eq!(
            c.refused(create_cmd(&ws, name, None)).await,
            Code::Precondition
        );
    }
    git(&root, &["branch", "atrium/taken"]).await;
    let taken = create_cmd(&ws, "taken", None);
    assert_eq!(c.refused(taken).await, Code::Precondition);
    assert!(!home.join("main-wt/taken").exists());
    assert_eq!(w.trees.len(), 2);

    // Changes are only discarded if the user says so.
    let id = &tree.worktree_id;
    fs::write(path.join("new"), "").unwrap();
    for deletion in [BranchDeletion::Keep, BranchDeletion::Force] {
        let remove = remove_cmd(id, false, deletion);
        assert_eq!(c.refused(remove).await, Code::Precondition);
    }
    assert!(path.join("new").exists());
    c.ok(remove_cmd(id, true, BranchDeletion::Keep)).await;
    w.removed(id).await.unwrap();
    assert!(!path.exists());
    assert!(branches(&root).await.contains(&"atrium/fix-login".into()));
    let listed = git(&root, &["worktree", "list", "--porcelain"]).await;
    assert!(!listed.contains("fix-login"));

    // `IfMerged` keeps a branch with commits of its own, and `Force` doesn't.
    for (name, commits, deletion, kept) in [
        ("merged", false, BranchDeletion::IfMerged, false),
        ("ahead", true, BranchDeletion::IfMerged, true),
        ("forced", true, BranchDeletion::Force, false),
    ] {
        let tree = created(&mut c, &mut w, &ws, name).await;
        if commits {
            commit_file(Path::new(&tree.path), "more", "").await;
        }
        c.ok(remove_cmd(&tree.worktree_id, false, deletion)).await;
        w.removed(&tree.worktree_id).await.unwrap();
        let branch = format!("atrium/{name}");
        assert_eq!(branches(&root).await.contains(&branch), kept, "{name}");
    }

    // Only Atrium's own worktrees.
    let linked = home.join("linked");
    git(&root, &["worktree", "add", linked.to_str().unwrap()]).await;
    rig.stop(true).await;
    assert_eq!(db(&rig).await.worktrees().await.unwrap().len(), 1);
    rig.boot(|_| {}).await;
    let mut c = rig.dev().await;
    let w = Watch::new(&rig).await;
    for path in [&root, &linked] {
        let remove = remove_cmd(&tree_at(&w, path), true, BranchDeletion::Force);
        assert_eq!(c.refused(remove).await, Code::Precondition);
        assert!(path.join(".git").exists());
    }
    rig.stop(true).await;
}

/// `[worktree]` says where files are written: only a trusted file does.
#[tokio::test]
async fn creation_follows_only_a_trusted_config() {
    let mut rig = private_rig().await;
    let root = repo(&rig, "main").await;
    git(&root, &["branch", "release"]).await;
    commit_file(&root, "tracked", "one\n").await;
    let mut c = rig.dev().await;
    let ws = add(&mut c, &root).await;
    let mut w = Watch::new(&rig).await;
    let file = root.join("atrium.toml");
    fs::write(
        &file,
        "[worktree]\ndir = \"~/trees//\"\nbranch_prefix = \"me/\"\nbase = \"release\"\n",
    )
    .unwrap();
    let create = create_cmd(&ws, "one", None);
    assert_eq!(c.refused(create).await, Code::Untrusted);
    let sha256 = config(&mut c, &ws).await.sha256.unwrap();
    c.ok(trust_cmd(&ws, sha256)).await;
    let tree = created(&mut c, &mut w, &ws, "one").await;
    let home = root.parent().unwrap();
    assert_eq!(Path::new(&tree.path), home.join("trees/one"));
    assert_eq!(tree.branch.as_deref(), Some("me/one"));
    assert_eq!(tree.base.unwrap().name, "release");
    assert!(!home.join("trees/one/tracked").exists());
    // An edit ends the trust.
    let mut text = fs::read_to_string(&file).unwrap();
    text.push('#');
    fs::write(&file, text).unwrap();
    let create = create_cmd(&ws, "two", None);
    assert_eq!(c.refused(create).await, Code::Untrusted);
    // Places where Atrium never creates one.
    for dir in [root.join("inside"), rig.paths.data_dir.join("wt")] {
        fs::write(&file, format!("[worktree]\ndir = \"{}\"\n", dir.display())).unwrap();
        let sha256 = config(&mut c, &ws).await.sha256.unwrap();
        c.ok(trust_cmd(&ws, sha256)).await;
        let create = create_cmd(&ws, "two", None);
        assert_eq!(c.refused(create).await, Code::Precondition, "{dir:?}");
        assert!(!dir.exists());
    }
    fs::write(&file, "[worktree\n").unwrap();
    let create = create_cmd(&ws, "two", None);
    assert_eq!(c.refused(create).await, Code::Precondition);
    rig.stop(true).await;
}

/// A creation that fails takes back what it made, and only that.
#[tokio::test]
async fn a_failed_creation_leaves_foreign_things_alone() {
    let mut rig = private_rig().await;
    let root = repo(&rig, "main").await;
    let mut c = rig.dev().await;
    let ws = add(&mut c, &root).await;
    let mut w = Watch::new(&rig).await;
    let main = main_of(&w);
    // A commit holds the root's lock while the user takes the two names.
    let gate = Gate::hook(&rig, &root, "pre-commit");
    fs::write(root.join("a"), "").unwrap();
    let before = head(&root).await;
    let op = start(&mut c, commit_cmd(&main, &["a"], Some(&before))).await;
    gate.started().await;
    let mut ids = Vec::new();
    for name in ["branch", "folder"] {
        let tree = c.ok(create_cmd(&ws, name, None)).await;
        let tree: WorktreeSummary = serde_json::from_value(tree).unwrap();
        assert_eq!(tree.state, WorktreeState::Creating);
        // Neither usable nor removable meanwhile.
        for cmd in [
            refresh_cmd(&tree.worktree_id),
            remove_cmd(&tree.worktree_id, true, BranchDeletion::Force),
            commit_cmd(&tree.worktree_id, &["a"], None),
        ] {
            assert_eq!(c.refused(cmd).await, Code::Busy);
        }
        ids.push(tree.worktree_id);
    }
    git(&root, &["branch", "atrium/branch"]).await;
    let folder = root.with_file_name("main-wt").join("folder");
    fs::create_dir_all(&folder).unwrap();
    fs::write(folder.join("theirs"), "theirs").unwrap();
    gate.go();
    w.outcome(&op.op_id).await;
    for id in &ids {
        let tree = w.settled(id).await;
        assert!(
            matches!(tree.state, WorktreeState::Failed { .. }),
            "{tree:?}"
        );
        assert_eq!(tree.branch, None, "it isn't Atrium's");
    }
    assert_eq!(branches(&root).await, ["atrium/branch", "dev"]);
    assert_eq!(git(&root, &["rev-parse", "atrium/branch"]).await, before);
    assert!(!folder.with_file_name("branch").exists());
    assert_eq!(fs::read(folder.join("theirs")).unwrap(), b"theirs");
    // The failed records can be dismissed, and that deletes nothing either.
    for id in &ids {
        c.ok(remove_cmd(id, true, BranchDeletion::Force)).await;
        w.forget_failure(id);
        w.removed(id).await.unwrap();
    }
    assert_eq!(branches(&root).await, ["atrium/branch", "dev"]);
    assert_eq!(fs::read(folder.join("theirs")).unwrap(), b"theirs");
    rig.stop(true).await;
}

/// A stop in the middle of a checkout.
#[tokio::test]
async fn a_stop_takes_back_a_half_made_worktree() {
    let mut rig = private_rig().await;
    let root = repo(&rig, "main").await;
    commit_file(&root, ".gitattributes", "big filter=slow\n").await;
    commit_file(&root, "big", "big").await;
    let gate = Gate::new(&rig, "smudge");
    let filter = rig.folder.path().canonicalize().unwrap().join("slow");
    script(&filter, &format!("{}\nexec cat", gate.body()));
    git(
        &root,
        &["config", "filter.slow.smudge", filter.to_str().unwrap()],
    )
    .await;
    let mut c = rig.dev().await;
    let ws = add(&mut c, &root).await;
    let tree = c.ok(create_cmd(&ws, "half", None)).await;
    let tree: WorktreeSummary = serde_json::from_value(tree).unwrap();
    let pid = gate.started().await;
    rig.stop(true).await;
    process_gone(pid).await;
    let store = db(&rig).await;
    let record = store.worktrees().await.unwrap();
    let record = record.iter().find(|t| t.worktree_id == tree.worktree_id);
    let record = record.unwrap();
    assert!(
        matches!(record.state, WorktreeState::Failed { .. }),
        "{record:?}"
    );
    assert_eq!((&record.op, &record.branch), (&None, &None));
    assert!(store.processes().await.unwrap().is_empty());
    assert!(!Path::new(&tree.path).exists());
    assert_eq!(branches(&root).await, ["dev"]);
    let listed = git(&root, &["worktree", "list", "--porcelain"]).await;
    assert_eq!(listed.matches("worktree ").count(), 1, "{listed}");
}

/// S7: a live session, terminal, run or operation there.
#[tokio::test]
async fn s7_removal_refused_while_live() {
    use atrium_protocol::checks::*;
    use atrium_protocol::terminal::*;
    use atrium_protocol::thread::{Cleanup, Location};
    let mut rig = private_rig().await;
    let root = repo(&rig, "main").await;
    let mut c = rig.dev().await;
    let ws = add(&mut c, &root).await;
    let mut w = Watch::new(&rig).await;
    let tree = created(&mut c, &mut w, &ws, "live").await;
    let id = &tree.worktree_id;
    let remove = || remove_cmd(id, true, BranchDeletion::Force);
    rig.stop(true).await;

    // A thread of the worktree that can be resumed. Starting one there is
    // stage C's.
    let store = soon(SqliteStore::open(&rig.paths.store, Default::default()))
        .await
        .unwrap();
    let thread = store
        .create_thread(atrium_core::NewThread {
            provider: Provider::Claude,
            model: None,
            effort: None,
            preset: atrium_protocol::policy::Preset::Normal,
            location: Location::Worktree {
                workspace_id: ws.workspace_id.clone(),
                worktree_id: id.clone(),
            },
            title: "a thread".into(),
        })
        .await
        .unwrap()
        .thread_id;
    let incarnation = store.begin_incarnation(&thread).await.unwrap();
    let events = [
        AgentEvent::SessionStarted {
            provider: Provider::Claude,
            native_session_id: "native-1".into(),
            model: None,
            tools: vec![],
            enforcement: atrium_protocol::policy::EnforcementDescriptor::evaluate(
                Provider::Claude,
                None,
                false,
                vec![],
                vec![],
                vec![],
            ),
        },
        AgentEvent::SessionEnded {
            exit_code: Some(0),
            reason: None,
        },
    ];
    let envelopes = events
        .into_iter()
        .zip(0..)
        .map(|(event, seq)| AgentEventEnvelope {
            incarnation,
            seq,
            at_ms: 1,
            event,
        });
    store
        .append(&thread, incarnation, envelopes.collect())
        .await
        .unwrap();
    drop(store);
    let store = boot_with_store(&mut rig).await;
    let mut c = rig.dev().await;
    c.ok(Cmd::ResumeThread {
        thread_id: thread.clone(),
    })
    .await;
    let mut session = rig.script().await;
    session.started("native-1").await;
    assert_eq!(c.refused(remove()).await, Code::Busy);
    // Archived, with its session still ending.
    c.ok(Cmd::ArchiveThread {
        thread_id: thread.clone(),
    })
    .await;
    assert_eq!(c.refused(remove()).await, Code::Busy);
    session.ended(Some(0)).await;

    // A terminal.
    let mut terminal = atrium_core::TerminalRecord {
        terminal_id: TerminalId("term_0000000000000001".into()),
        worktree_id: id.clone(),
        thread_id: None,
        state: TerminalState::Running,
        created_ms: 1,
    };
    store.put_terminal(&terminal).await.unwrap();
    // The session is gone once the terminal is what is in the way.
    until_async(async || match c.command(remove()).await {
        Err((Code::Busy, message)) => message.contains("terminal"),
        other => panic!("{other:?}"),
    })
    .await;
    terminal.state = TerminalState::Exited {
        code: Some(0),
        end: TerminalEnd::Closed,
        cleanup: Cleanup::Verified,
    };
    store.put_terminal(&terminal).await.unwrap();

    // A run.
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
            worktree_id: id.clone(),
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
    assert_eq!(c.refused(remove()).await, Code::Busy);
    run.summary.state = CheckRunState::Finished {
        outcome: RunOutcome::Cancelled,
    };
    run.summary.finished_at_ms = Some(2);
    store.finish_run(&run.summary).await.unwrap();

    // An operation.
    let mut w = Watch::new(&rig).await;
    let gate = Gate::hook(&rig, &root, "pre-commit");
    fs::write(Path::new(&tree.path).join("a"), "").unwrap();
    let before = tree.head.as_deref();
    let op = start(&mut c, commit_cmd(id, &["a"], before)).await;
    gate.started().await;
    assert_eq!(c.refused(remove()).await, Code::Busy);
    gate.go();
    let outcome = w.outcome(&op.op_id).await;
    assert!(matches!(outcome, GitOpOutcome::Committed { .. }));
    assert!(Path::new(&tree.path).join("a").exists());

    // Nothing is in the way any more.
    c.ok(remove()).await;
    w.removed(id).await.unwrap();
    assert!(!Path::new(&tree.path).exists());
    rig.stop(true).await;
}

/// S7: a folder whose `LeafId` differs from the stored one isn't removed, and no git command runs on it.
#[tokio::test]
async fn s7_replaced_folder_is_refused_before_removal() {
    let name = "s7_replaced_folder_is_refused_before_removal";
    let Some(tools) = isolated(name, "", "exit 9").await else {
        return;
    };
    let mut rig = private_rig().await;
    let root = repo(&rig, "main").await;
    let mut c = rig.dev().await;
    let ws = add(&mut c, &root).await;
    let mut w = Watch::new(&rig).await;
    let tree = created(&mut c, &mut w, &ws, "mine").await;
    let path = PathBuf::from(&tree.path);
    let saved = path.with_file_name("saved");
    fs::rename(&path, &saved).unwrap();
    // As convincing as it gets: git itself would take it for the worktree.
    fs::create_dir(&path).unwrap();
    fs::copy(saved.join(".git"), path.join(".git")).unwrap();
    fs::write(path.join("theirs"), "theirs").unwrap();
    let before = contents(&path);
    tools.calls();
    for discard in [false, true] {
        let remove = remove_cmd(&tree.worktree_id, discard, BranchDeletion::Force);
        let (code, message) = c.command(remove).await.unwrap_err();
        assert_eq!(code, Code::Precondition);
        assert!(message.contains("replaced"), "{message}");
    }
    assert_eq!(tools.calls(), [""; 0], "no git command ran");
    assert_eq!(contents(&path), before);
    assert_eq!(view(&rig).await.trees.len(), 2);

    // The same when it happens after the command was accepted.
    fs::remove_dir_all(&path).unwrap();
    fs::rename(&saved, &path).unwrap();
    let gate = Gate::hook(&rig, &root, "pre-commit");
    fs::write(root.join("a"), "").unwrap();
    let main = main_of(&w);
    let before_commit = head(&root).await;
    let op = start(&mut c, commit_cmd(&main, &["a"], Some(&before_commit))).await;
    gate.started().await;
    let remove = remove_cmd(&tree.worktree_id, true, BranchDeletion::Force);
    c.ok(remove.clone()).await;
    assert_eq!(c.refused(remove.clone()).await, Code::Busy);
    fs::rename(&path, &saved).unwrap();
    fs::create_dir(&path).unwrap();
    fs::copy(saved.join(".git"), path.join(".git")).unwrap();
    fs::write(path.join("theirs"), "theirs").unwrap();
    gate.go();
    w.outcome(&op.op_id).await;
    let message = w.removed(&tree.worktree_id).await.unwrap_err();
    assert!(message.contains("replaced"), "{message}");
    assert_eq!(contents(&path), before);
    assert!(!tools.calls().iter().any(|c| c.contains("remove")));

    // The user puts it back: a refresh makes it usable and it can go.
    fs::remove_dir_all(&path).unwrap();
    fs::rename(&saved, &path).unwrap();
    let now = c.ok(refresh_cmd(&tree.worktree_id)).await;
    let now: WorktreeSummary = serde_json::from_value(now).unwrap();
    assert_eq!(now.state, WorktreeState::Ready);
    c.ok(remove).await;
    w.forget_failure(&tree.worktree_id);
    w.removed(&tree.worktree_id).await.unwrap();
    assert!(!path.exists());
    rig.stop(true).await;
}

/// The record as it would be if its worktree had been made an hour earlier,
/// and the folder there now had got the inode of the one that Atrium made.
/// Many file systems do that at once. The store keeps a record's first time,
/// so the record is put in again.
async fn an_hour_older(rig: &Rig, id: &WorktreeId, change: impl Fn(&mut WorktreeRecord)) {
    let store = db(rig).await;
    let records = store.worktrees().await.unwrap();
    let mut t = records.into_iter().find(|t| t.worktree_id == *id).unwrap();
    let meta = fs::symlink_metadata(&t.path).unwrap();
    t.leaf = Some(atrium_core::LeafId {
        dev: meta.dev(),
        ino: meta.ino(),
    });
    t.created_ms -= 3_600_000;
    change(&mut t);
    store.remove_worktree_record(id).await.unwrap();
    store.put_worktree(&t).await.unwrap();
}

/// S7: the user deleted the worktree and made something of their own at its
/// path: an empty folder, or a worktree of the same repository. Neither is
/// Atrium's to delete, not even after a crash, and the user is told how to go
/// on.
#[tokio::test]
async fn s7_a_folder_made_again_at_the_same_path_is_never_removed() {
    let mut rig = private_rig().await;
    let root = repo(&rig, "main").await;
    let mut c = rig.dev().await;
    let ws = add(&mut c, &root).await;
    let mut w = Watch::new(&rig).await;
    let mut made = Vec::new();
    for name in ["empty", "worktree"] {
        let tree = created(&mut c, &mut w, &ws, name).await;
        fs::remove_dir_all(&tree.path).unwrap();
        git(&root, &["worktree", "prune"]).await;
        fs::create_dir(&tree.path).unwrap();
        made.push(tree);
    }
    let [empty, worktree] = &made[..] else {
        panic!()
    };
    git(
        &root,
        &["worktree", "add", "-b", "theirs", &worktree.path, "dev"],
    )
    .await;
    let theirs = Path::new(&worktree.path);
    fs::write(theirs.join("work"), "not committed").unwrap();
    let before = contents(theirs);
    let kept = || Path::new(&empty.path).is_dir() && contents(theirs) == before;
    rig.stop(true).await;
    for tree in &made {
        an_hour_older(&rig, &tree.worktree_id, |_| {}).await;
    }
    rig.boot(|_| {}).await;
    let mut c = rig.dev().await;
    for tree in &made {
        for discard in [false, true] {
            let remove = remove_cmd(&tree.worktree_id, discard, BranchDeletion::Force);
            let (code, message) = c.command(remove).await.unwrap_err();
            assert_eq!(code, Code::Precondition);
            assert!(message.contains("replaced"), "{message}");
            assert!(message.contains("git worktree prune"), "{message}");
        }
    }
    assert!(kept());

    // A crash during a removal, and during a creation.
    let base = head(&root).await;
    for creating in [false, true] {
        rig.stop(true).await;
        for tree in &made {
            an_hour_older(&rig, &tree.worktree_id, |t| {
                // The hour is already in the record.
                t.created_ms += 3_600_000;
                t.state = match creating {
                    true => WorktreeState::Creating,
                    false => WorktreeState::Removing,
                };
                t.op = Some(match creating {
                    true => atrium_core::WorktreeOp::Create {
                        branch: t.branch.clone().unwrap(),
                        branch_created: false,
                        base_commit: base.clone(),
                    },
                    false => atrium_core::WorktreeOp::Remove {
                        discard_changes: true,
                        branch: BranchDeletion::Keep,
                        branch_tip: None,
                    },
                });
            })
            .await;
        }
        rig.boot(|_| {}).await;
        let w = Watch::new(&rig).await;
        for tree in &made {
            let state = &w.trees[&tree.worktree_id].state;
            assert!(matches!(state, WorktreeState::Failed { .. }), "{state:?}");
        }
        assert!(kept());
    }

    // What the message says works: the folder goes elsewhere, and then
    // Atrium's record can go.
    let elsewhere = theirs.with_file_name("elsewhere");
    let moved = elsewhere.to_str().unwrap();
    git(&root, &["worktree", "move", &worktree.path, moved]).await;
    let mut c = rig.dev().await;
    let mut w = Watch::new(&rig).await;
    let id = &worktree.worktree_id;
    c.ok(remove_cmd(id, true, BranchDeletion::Keep)).await;
    w.forget_failure(id);
    w.removed(id).await.unwrap();
    assert_eq!(fs::read(elsewhere.join("work")).unwrap(), b"not committed");
    rig.stop(true).await;
}

/// S7: the folder is Atrium's, but the worktree that its `.git` names isn't.
/// And a worktree whose agent switched the branch is still Atrium's.
#[tokio::test]
async fn s7_only_the_worktree_that_atrium_registered_is_removed() {
    let mut rig = private_rig().await;
    let root = repo(&rig, "main").await;
    let mut c = rig.dev().await;
    let ws = add(&mut c, &root).await;
    let mut w = Watch::new(&rig).await;
    let tree = created(&mut c, &mut w, &ws, "mine").await;
    let other = created(&mut c, &mut w, &ws, "other").await;
    let (path, other) = (Path::new(&tree.path), Path::new(&other.path));
    let remove = remove_cmd(&tree.worktree_id, true, BranchDeletion::Keep);
    let own = fs::read(path.join(".git")).unwrap();
    fs::copy(other.join(".git"), path.join(".git")).unwrap();
    let (code, message) = c.command(remove.clone()).await.unwrap_err();
    assert_eq!(code, Code::Precondition);
    assert!(message.contains("another"), "{message}");
    assert!(path.join(".git").exists());
    fs::write(path.join(".git"), own).unwrap();

    git(path, &["checkout", "-b", "switched"]).await;
    commit_file(path, "more", "").await;
    c.ok(remove).await;
    w.removed(&tree.worktree_id).await.unwrap();
    assert!(!path.exists());
    assert!(other.exists());
    rig.stop(true).await;
}

/// S13: a read has a process there. Its folder stays until that ended.
#[tokio::test]
async fn a_removal_is_refused_while_a_read_runs_in_the_worktree() {
    let mut rig = private_rig().await;
    let root = repo(&rig, "main").await;
    commit_file(&root, ".gitattributes", "big filter=slow\n").await;
    commit_file(&root, "big", "one").await;
    let mut c = rig.dev().await;
    let ws = add(&mut c, &root).await;
    let mut w = Watch::new(&rig).await;
    let tree = created(&mut c, &mut w, &ws, "read").await;
    let path = Path::new(&tree.path);
    let gate = Gate::new(&rig, "filter");
    let filter = rig.folder.path().canonicalize().unwrap().join("slow");
    script(&filter, &format!("{}\nexec cat", gate.body()));
    let filter = filter.to_str().unwrap();
    git(&root, &["config", "filter.slow.clean", filter]).await;
    fs::write(path.join("big"), "two").unwrap();
    let diff = Cmd::GetDiff {
        worktree_id: tree.worktree_id.clone(),
        scope: DiffScope::Uncommitted,
    };
    let mut reader = rig.dev().await;
    let remove = remove_cmd(&tree.worktree_id, true, BranchDeletion::Force);
    let refused = async {
        gate.started().await;
        let refused = c.command(remove.clone()).await;
        gate.go();
        refused
    };
    let (_, refused) = tokio::join!(reader.command(diff), refused);
    let (code, message) = refused.unwrap_err();
    assert_eq!(code, Code::Busy);
    assert!(message.contains("command"), "{message}");
    assert_eq!(fs::read(path.join("big")).unwrap(), b"two");
    c.ok(remove).await;
    w.removed(&tree.worktree_id).await.unwrap();
    rig.stop(true).await;
}

/// S7, S13: the branch of a creation that git couldn't finish is locked. It
/// is said that the branch is still there, and the lock blocks the root.
#[tokio::test]
async fn a_branch_that_couldnt_be_taken_back_is_shown_and_its_lock_blocks() {
    let mut rig = private_rig().await;
    let root = repo(&rig, "main").await;
    commit_file(&root, ".gitattributes", "big filter=bad\n").await;
    commit_file(&root, "big", "one").await;
    // The checkout fails, and by then the branch is locked.
    let lock = root.join(".git/refs/heads/atrium/half.lock");
    let filter = rig.folder.path().canonicalize().unwrap().join("bad");
    script(&filter, &format!(": > '{}'; exit 1", lock.display()));
    let filter = filter.to_str().unwrap();
    git(&root, &["config", "filter.bad.smudge", filter]).await;
    git(&root, &["config", "filter.bad.required", "true"]).await;
    git(&root, &["config", "filter.bad.clean", "cat"]).await;
    let mut c = rig.dev().await;
    let ws = add(&mut c, &root).await;
    let mut w = Watch::new(&rig).await;
    let tree = c.ok(create_cmd(&ws, "half", None)).await;
    let tree: WorktreeSummary = serde_json::from_value(tree).unwrap();
    let tree = w.settled(&tree.worktree_id).await;
    let WorktreeState::Failed { message } = &tree.state else {
        panic!("{tree:?}")
    };
    assert!(message.contains("Not cleaned up"), "{message}");
    assert_eq!(tree.branch.as_deref(), Some("atrium/half"));
    assert_eq!(branches(&root).await, ["atrium/half", "dev"]);
    let block = w.block().await;
    assert!(matches!(block.resource, BlockedResource::Root { .. }));
    let shown = lock.to_str().unwrap();
    assert!(matches!(&block.kind, BlockKind::LockFile { path } if path == shown));
    let id = &tree.worktree_id;
    let remove = || remove_cmd(id, true, BranchDeletion::Force);
    assert_eq!(c.refused(remove()).await, Code::Blocked);

    // Once the lock is gone, the user can end it.
    fs::remove_file(&lock).unwrap();
    c.ok(refresh_cmd(&main_of(&w))).await;
    c.ok(remove()).await;
    w.forget_failure(id);
    w.removed(id).await.unwrap();
    assert_eq!(branches(&root).await, ["dev"]);

    // Locked before git made the branch: the record names none.
    let lock = lock.with_file_name("early.lock");
    fs::create_dir_all(lock.parent().unwrap()).unwrap();
    fs::write(&lock, "").unwrap();
    let tree = c.ok(create_cmd(&ws, "early", None)).await;
    let tree: WorktreeSummary = serde_json::from_value(tree).unwrap();
    let tree = w.settled(&tree.worktree_id).await;
    assert!(matches!(tree.state, WorktreeState::Failed { .. }));
    assert_eq!(tree.branch, None);
    let blocks = view(&rig).await.blocks;
    let shown = lock.to_str().unwrap();
    assert_eq!(blocks.len(), 1);
    assert!(matches!(&blocks[0].kind, BlockKind::LockFile { path } if path == shown));
    rig.stop(true).await;
}

/// The same for a removal, also if the branch was only to go if merged: it
/// is, and it was kept for another reason.
#[tokio::test]
async fn a_merged_branch_that_couldnt_be_deleted_is_not_called_unmerged() {
    let mut rig = private_rig().await;
    let root = repo(&rig, "main").await;
    let mut c = rig.dev().await;
    let ws = add(&mut c, &root).await;
    let mut w = Watch::new(&rig).await;
    let tree = created(&mut c, &mut w, &ws, "merged").await;
    let id = &tree.worktree_id;
    let lock = root.join(".git/refs/heads/atrium/merged.lock");
    fs::write(&lock, "").unwrap();
    let remove = || remove_cmd(id, false, BranchDeletion::IfMerged);
    c.ok(remove()).await;
    let message = w.removed(id).await.unwrap_err();
    assert!(message.contains("was kept"), "{message}");
    assert_eq!(branches(&root).await, ["atrium/merged", "dev"]);
    fs::remove_file(&lock).unwrap();
    c.ok(refresh_cmd(&main_of(&w))).await;
    c.ok(remove()).await;
    w.forget_failure(id);
    w.removed(id).await.unwrap();
    assert_eq!(branches(&root).await, ["dev"]);
    rig.stop(true).await;
}

/// Requirement 6: a crash while git made the branch leaves it locked, and
/// nothing else says that this creation ever named it. Another creation in
/// the same root is still taken back.
#[tokio::test]
async fn the_lock_of_a_crashed_creation_blocks_and_others_are_still_cleaned() {
    let mut rig = private_rig().await;
    let root = repo(&rig, "main").await;
    let mut c = rig.dev().await;
    let ws = add(&mut c, &root).await;
    let mut w = Watch::new(&rig).await;
    let whole = created(&mut c, &mut w, &ws, "whole").await;
    rig.stop(true).await;
    let base = head(&root).await;
    git(&root, &["branch", "atrium/second"]).await;
    let lock = root.join(".git/refs/heads/atrium/first.lock");
    fs::write(&lock, "").unwrap();
    let store = db(&rig).await;
    let mut t = store.worktrees().await.unwrap();
    t.retain(|t| t.worktree_id == whole.worktree_id);
    let mut t = t.remove(0);
    for (n, name) in [(1, "first"), (2, "second")] {
        let branch = format!("atrium/{name}");
        t.worktree_id = WorktreeId(format!("wt_{n:016x}"));
        t.path = t.path.with_file_name(name);
        t.leaf = None;
        t.state = WorktreeState::Creating;
        t.branch = Some(branch.clone());
        t.op = Some(atrium_core::WorktreeOp::Create {
            branch,
            branch_created: n == 2,
            base_commit: base.clone(),
        });
        store.put_worktree(&t).await.unwrap();
    }
    drop(store);
    rig.boot(|_| {}).await;
    let snap = view(&rig).await;
    let shown = lock.to_str().unwrap();
    assert_eq!(snap.blocks.len(), 1);
    assert!(matches!(&snap.blocks[0].kind, BlockKind::LockFile { path } if path == shown));
    assert_eq!(branches(&root).await, ["atrium/whole", "dev"]);
    rig.stop(true).await;
}

/// S14: refused before anything is stored or made.
#[tokio::test]
async fn a_branch_that_looks_like_an_option_is_refused_at_once() {
    let mut rig = private_rig().await;
    let root = repo(&rig, "main").await;
    let mut c = rig.dev().await;
    let ws = add(&mut c, &root).await;
    let text = "[worktree]\nbranch_prefix = \"-bad/\"\n";
    fs::write(root.join("atrium.toml"), text).unwrap();
    let sha256 = config(&mut c, &ws).await.sha256.unwrap();
    c.ok(trust_cmd(&ws, sha256)).await;
    let create = create_cmd(&ws, "one", None);
    assert_eq!(c.refused(create).await, Code::Invalid);
    assert_eq!(view(&rig).await.trees.len(), 1);
    assert!(!root.with_file_name("main-wt").exists());
    rig.stop(true).await;
}

/// S7: ancestors that others could change, or that lead elsewhere. An
/// ancestor of another user takes another user: `atrium-git` tests that rule.
#[tokio::test]
async fn s7_unsafe_ancestors_are_refused() {
    let mut rig = private_rig().await;
    let root = repo(&rig, "main").await;
    let mut c = rig.dev().await;
    let ws = add(&mut c, &root).await;
    let mut w = Watch::new(&rig).await;
    let home = root.parent().unwrap();
    let real = home.join("real");
    let open = home.join("open");
    for dir in [&real, &open] {
        fs::create_dir(dir).unwrap();
    }
    fs::set_permissions(&open, fs::Permissions::from_mode(0o770)).unwrap();
    std::os::unix::fs::symlink(&real, home.join("link")).unwrap();
    for (n, dir, at_once) in [
        (0, "~/link", false),
        (1, "~/link/below", false),
        (2, "~/open", false),
        (3, "~/open/below", false),
        (4, "~/real/../real", true),
    ] {
        let text = format!("[worktree]\ndir = \"{dir}\"\n");
        fs::write(root.join("atrium.toml"), text).unwrap();
        let sha256 = config(&mut c, &ws).await.sha256.unwrap();
        c.ok(trust_cmd(&ws, sha256)).await;
        let create = create_cmd(&ws, &format!("tree {n}"), None);
        if at_once {
            assert_eq!(c.refused(create).await, Code::Precondition, "{dir}");
        } else {
            let tree = c.ok(create).await;
            let tree: WorktreeSummary = serde_json::from_value(tree).unwrap();
            let tree = w.settled(&tree.worktree_id).await;
            let WorktreeState::Failed { message } = &tree.state else {
                panic!("{dir}: {tree:?}")
            };
            assert!(message.contains("ancestor"), "{dir}: {message}");
        }
        assert!(contents(&real).is_empty() && contents(&open).is_empty());
        assert!(!real.join("below").exists() && !open.join("below").exists());
    }
    assert_eq!(branches(&root).await, ["dev"]);
    // Positive control.
    fs::write(root.join("atrium.toml"), "[worktree]\ndir = \"~/real\"\n").unwrap();
    let sha256 = config(&mut c, &ws).await.sha256.unwrap();
    c.ok(trust_cmd(&ws, sha256)).await;
    created(&mut c, &mut w, &ws, "fine").await;
    assert!(real.join("fine").exists());
    rig.stop(true).await;
}

/// Atrium never prunes, so a folder that the user deleted is the user's to
/// tell git about.
#[tokio::test]
async fn a_deleted_folder_is_missing_until_git_forgets_it() {
    let mut rig = private_rig().await;
    let root = repo(&rig, "main").await;
    let mut c = rig.dev().await;
    let ws = add(&mut c, &root).await;
    let mut w = Watch::new(&rig).await;
    let tree = created(&mut c, &mut w, &ws, "gone").await;
    let id = &tree.worktree_id;
    fs::remove_dir_all(&tree.path).unwrap();
    let diff = Cmd::GetDiff {
        worktree_id: id.clone(),
        scope: DiffScope::Uncommitted,
    };
    assert_eq!(c.refused(diff).await, Code::Precondition);
    let now: WorktreeSummary = serde_json::from_value(c.ok(refresh_cmd(id)).await).unwrap();
    assert_eq!(now.state, WorktreeState::Missing);
    let remove = || remove_cmd(id, true, BranchDeletion::Force);
    let (code, message) = c.command(remove()).await.unwrap_err();
    assert_eq!(code, Code::Precondition);
    assert!(message.contains("git worktree prune"), "{message}");
    git(&root, &["worktree", "prune"]).await;
    c.ok(remove()).await;
    w.removed(id).await.unwrap();
    assert_eq!(branches(&root).await, ["dev"]);
    rig.stop(true).await;
}

/// S9: daemon start, discovery, recovery and 100 agent tool events run no marker program.
#[tokio::test]
async fn s9_no_content_read_without_user_action() {
    let mut rig = private_rig().await;
    let root = repo(&rig, "main").await;
    commit_file(&root, "tracked", "one\n").await;
    let mut c = rig.dev().await;
    let ws = add(&mut c, &root).await;
    let mut w = Watch::new(&rig).await;
    let tree = created(&mut c, &mut w, &ws, "owned").await;
    let path = PathBuf::from(&tree.path);
    // Two branches that the recovery below deletes: that of a creation, and
    // that of a removal whose folder git had already removed.
    let gone = created(&mut c, &mut w, &ws, "gone").await;
    git(&root, &["worktree", "remove", &gone.path]).await;
    git(&root, &["branch", "atrium/other"]).await;
    let marks = rig.folder.path().canonicalize().unwrap().join("marks");
    let mark = rig.folder.path().canonicalize().unwrap().join("mark");
    script(&mark, &format!("echo \"$0 $*\" >> '{}'", marks.display()));
    let program = mark.to_str().unwrap();
    for key in [
        "core.fsmonitor",
        "filter.m.process",
        "diff.external",
        "diff.m.command",
        "diff.m.textconv",
        "core.pager",
        "core.editor",
        "core.sshCommand",
        "credential.helper",
        "gpg.program",
    ] {
        git(&root, &["config", key, program]).await;
    }
    let filter = format!("{program} clean; cat");
    git(&root, &["config", "filter.m.clean", &filter]).await;
    git(&root, &["config", "--unset", "filter.m.process"]).await;
    for dir in [&root, &path] {
        fs::write(dir.join(".gitattributes"), "* filter=m diff=m\n").unwrap();
        fs::write(dir.join("tracked"), "two\n").unwrap();
    }
    for hook in [
        "post-checkout",
        "reference-transaction",
        "post-index-change",
        "pre-commit",
    ] {
        fs::create_dir_all(root.join(".git/hooks")).unwrap();
        fs::copy(&mark, root.join(".git/hooks").join(hook)).unwrap();
    }
    let _ = fs::remove_file(&marks);

    // Starting, with one of each thing to recover, and discovery.
    rig.stop(true).await;
    let store = db(&rig).await;
    for (n, worktree_id) in [(1, main_of(&w)), (2, tree.worktree_id.clone())] {
        store
            .put_git_op(&GitOpSummary {
                op_id: GitOpId(format!("op_{n:016x}")),
                worktree_id,
                kind: GitOpKind::Commit,
                state: GitOpState::Running,
                started_at_ms: 1,
                finished_at_ms: None,
            })
            .await
            .unwrap();
    }
    let records = store.worktrees().await.unwrap();
    let mut half = None;
    for id in [&gone.worktree_id, &tree.worktree_id] {
        let mut t = records
            .iter()
            .find(|t| t.worktree_id == *id)
            .unwrap()
            .clone();
        t.state = WorktreeState::Removing;
        t.op = Some(atrium_core::WorktreeOp::Remove {
            discard_changes: true,
            branch: BranchDeletion::Force,
            branch_tip: tree.head.clone(),
        });
        store.put_worktree(&t).await.unwrap();
        half = Some(t);
    }
    let mut half = half.unwrap();
    half.worktree_id = WorktreeId("wt_0000000000000001".into());
    half.path = path.with_file_name("other");
    half.leaf = None;
    half.state = WorktreeState::Creating;
    half.op = Some(atrium_core::WorktreeOp::Create {
        branch: "atrium/other".into(),
        branch_created: true,
        base_commit: tree.head.clone().unwrap(),
    });
    store.put_worktree(&half).await.unwrap();
    drop(store);
    rig.boot(|_| {}).await;
    let refs = fs::read_dir(root.join(".git/refs/heads/atrium")).unwrap();
    let refs: Vec<_> = refs.map(|r| r.unwrap().file_name()).collect();
    assert_eq!(refs, ["owned"], "positive control: branches were deleted");
    let mut c = rig.dev().await;
    let snap = view(&rig).await;
    assert_eq!(snap.trees.len(), 3);
    assert!(snap.trees.iter().all(|t| t.git.is_none()));
    let failed = |t: &&WorktreeSummary| matches!(t.state, WorktreeState::Failed { .. });
    assert_eq!(snap.trees.iter().filter(failed).count(), 2);

    // An agent that works.
    let thread = c.start_thread(native(), Some("go")).await.thread_id;
    let mut session = rig.script().await;
    session.command().await;
    session.started("native-1").await;
    session.turn(1).await;
    for i in 0..100 {
        session
            .emit(AgentEvent::ToolCallStarted {
                call_id: format!("call-{i}"),
                name: "Edit".into(),
                kind: ToolKind::Edit,
                title: Some(root.join("tracked").display().to_string()),
                input: serde_json::json!({ "file_path": root.join("tracked") }),
            })
            .await;
    }
    session.turn_done(1).await;
    c.thread_when(&thread, |t| {
        t.state == atrium_protocol::thread::ThreadState::Idle
    })
    .await;
    assert!(view(&rig).await.trees.iter().all(|t| t.git.is_none()));
    assert!(
        !marks.exists(),
        "{}",
        fs::read_to_string(&marks).unwrap_or_default()
    );

    // Positive control: the user's refresh reads content, with the filter
    // that says so and none of the rest.
    let main = main_of(&Watch::new(&rig).await);
    let now: WorktreeSummary = serde_json::from_value(c.ok(refresh_cmd(&main)).await).unwrap();
    assert!(now.git.unwrap().changed_files > 0);
    let marks = fs::read_to_string(&marks).unwrap();
    assert!(marks.lines().all(|m| m.ends_with(" clean")), "{marks}");
    rig.stop(true).await;
}

/// S18.
#[tokio::test]
async fn s18_set_worktree_base() {
    let mut rig = private_rig().await;
    let (root, feature) = with_feature(&rig).await;
    let mut c = rig.dev().await;
    let ws = add(&mut c, &root).await;
    let mut w = Watch::new(&rig).await;
    let owned = created(&mut c, &mut w, &ws, "owned").await;
    let (main, tree) = (main_of(&w), tree_at(&w, &feature));
    let first = head(&root).await;
    let base = |name: &str, commit: &str| {
        Some(BaseRef {
            name: name.into(),
            commit: commit.into(),
        })
    };
    let set = |id: &WorktreeId, name: &str| Cmd::SetWorktreeBase {
        worktree_id: id.clone(),
        base: name.into(),
    };
    let diff = |id: &WorktreeId| Cmd::GetDiff {
        worktree_id: id.clone(),
        scope: DiffScope::SinceBase,
    };
    // The main checkout has none until the user gives it one.
    assert_eq!(w.trees[&main].base, None);
    assert_eq!(c.refused(diff(&main)).await, Code::Precondition);
    let tip = head(&feature).await;
    for (id, name, commit) in [
        (&main, "dev", &first),
        (&tree, "dev", &first),
        (&owned.worktree_id, "feature", &tip),
    ] {
        let now: WorktreeSummary = serde_json::from_value(c.ok(set(id, name)).await).unwrap();
        assert_eq!(now.base, base(name, commit));
        let summary: DiffSummary = serde_json::from_value(c.ok(diff(id)).await).unwrap();
        let files: Vec<_> = summary.files.iter().map(|f| f.path.as_str()).collect();
        let committed: &[&str] = if id == &tree { &["feature.txt"] } else { &[] };
        assert_eq!(files, committed, "exactly what was committed");
    }
    // Two histories with nothing in common.
    let files = git(&root, &["rev-parse", "dev^{tree}"]).await;
    let orphan = git(&root, &["commit-tree", "-m", "orphan", &files]).await;
    git(&root, &["branch", "orphan", &orphan]).await;
    c.ok(set(&tree, "orphan")).await;
    assert_eq!(c.refused(diff(&tree)).await, Code::Precondition);
    c.ok(set(&tree, "dev")).await;
    let now: WorktreeSummary = serde_json::from_value(c.ok(refresh_cmd(&tree)).await).unwrap();
    assert_eq!(now.git.unwrap().ahead_of_base, Some(1));
    // The commit is the one of the moment: the branch moving changes nothing.
    commit_file(&root, "later", "").await;
    let now: WorktreeSummary = serde_json::from_value(c.ok(refresh_cmd(&tree)).await).unwrap();
    assert_eq!(now.base, base("dev", &first));
    // A count from the base before isn't shown with the new one.
    let now: WorktreeSummary = serde_json::from_value(c.ok(set(&tree, "feature")).await).unwrap();
    assert_eq!(now.base, base("feature", &tip));
    assert_eq!(now.git.unwrap().ahead_of_base, None);
    let summary: DiffSummary = serde_json::from_value(c.ok(diff(&tree)).await).unwrap();
    assert!(summary.files.is_empty());
    for (name, code) in [
        ("missing", Code::Precondition),
        ("--all", Code::Invalid),
        ("", Code::Invalid),
    ] {
        assert_eq!(c.refused(set(&tree, name)).await, code, "{name}");
    }
    rig.stop(true).await;
    rig.boot(|_| {}).await;
    let w = Watch::new(&rig).await;
    assert_eq!(w.trees[&tree].base, base("feature", &tip));
    assert_eq!(w.trees[&main].base, base("dev", &first));
    rig.stop(true).await;
}

/// S14: path, ref, `FileId`, message, title, check name, a 257 KiB config.
///
/// The names that `RunChecks` takes are tested with it (stage C); here it is
/// the name in the file.
#[tokio::test]
async fn s14_oversized_inputs_are_refused_not_truncated() {
    let mut rig = private_rig().await;
    let (root, feature) = with_feature(&rig).await;
    remote(&rig, &root).await;
    let mut c = rig.dev().await;
    let ws = add(&mut c, &root).await;
    let w = Watch::new(&rig).await;
    let tree = tree_at(&w, &feature);
    let long = |n: usize| "a".repeat(n);
    let request = CommitRequest {
        files: vec![file_id("a")],
        message: "m".into(),
        expected_head: None,
    };
    let commit = |request| Cmd::Commit {
        worktree_id: tree.clone(),
        request,
    };
    let pr = |base: String, title: String, body: String| Cmd::CreatePullRequest {
        worktree_id: tree.clone(),
        request: PullRequestRequest {
            base,
            title,
            body,
            draft: false,
        },
    };
    let file = |id: FileId| Cmd::GetFileDiff {
        worktree_id: tree.clone(),
        scope: DiffScope::Uncommitted,
        file: id,
        context: DiffContext::Full,
    };
    // Of a file that has a diff, so only the number can be refused.
    fs::write(feature.join("changed"), "changed").unwrap();
    let lines = |n| Cmd::GetFileDiff {
        worktree_id: tree.clone(),
        scope: DiffScope::Uncommitted,
        file: file_id("changed"),
        context: DiffContext::Lines { n },
    };
    c.ok(lines(100)).await;
    for command in [
        add_cmd(Path::new(&format!("/{}", long(MAX_PATH_BYTES)))),
        create_cmd(&ws, &long(WORKTREE_SLUG_MAX + 1), None),
        create_cmd(&ws, &"é".repeat(MAX_NAME_CHARS + 1), None),
        create_cmd(&ws, "a", Some(&long(MAX_REF_BYTES + 1))),
        Cmd::SetWorktreeBase {
            worktree_id: tree.clone(),
            base: long(MAX_REF_BYTES + 1),
        },
        Cmd::PrepareMerge {
            worktree_id: tree.clone(),
            into: long(MAX_REF_BYTES + 1),
            mode: MergeMode::NoFf,
        },
        Cmd::PreparePush {
            worktree_id: tree.clone(),
            remote: Some(long(MAX_REMOTE_NAME_BYTES + 1)),
        },
        file(file_id(&long(MAX_PATH_BYTES + 1))),
        file(FileId("AA".into())),
        file(FileId("6".into())),
        lines(101),
        commit(CommitRequest {
            files: vec![file_id(&long(MAX_PATH_BYTES + 1))],
            ..request.clone()
        }),
        commit(CommitRequest {
            message: long(MAX_COMMIT_MESSAGE_BYTES + 1),
            ..request.clone()
        }),
        commit(CommitRequest {
            expected_head: Some(long(MAX_REF_BYTES + 1)),
            ..request
        }),
        pr(long(MAX_REF_BYTES + 1), "t".into(), String::new()),
        pr("dev".into(), long(MAX_PR_TITLE_BYTES + 1), String::new()),
        pr("dev".into(), "t".into(), long(MAX_PR_BODY_BYTES + 1)),
    ] {
        let shown: String = format!("{command:?}").chars().take(200).collect();
        assert_eq!(c.refused(command).await, Code::Invalid, "{shown}");
    }
    let snap = view(&rig).await;
    assert!(snap.ops.is_empty());
    assert_eq!((snap.trees.len(), snap.workspaces.len()), (2, 1));

    // Exactly at the cap is fine.
    let exact = created(
        &mut c,
        &mut Watch::new(&rig).await,
        &ws,
        &long(WORKTREE_SLUG_MAX),
    )
    .await;
    assert!(exact.path.ends_with(&long(WORKTREE_SLUG_MAX)));

    // A prefix that would give too long a branch.
    let toml = root.join("atrium.toml");
    let prefix = format!("{}/", long(MAX_REF_BYTES - 12));
    fs::write(&toml, format!("[worktree]\nbranch_prefix = \"{prefix}\"\n")).unwrap();
    let sha256 = config(&mut c, &ws).await.sha256.unwrap();
    c.ok(trust_cmd(&ws, sha256)).await;
    let create = create_cmd(&ws, "a", None);
    assert_eq!(c.refused(create).await, Code::Invalid);

    // A check's name in the file: the check isn't offered under a cut name.
    let name = long(MAX_CHECK_NAME_BYTES + 1);
    fs::write(&toml, format!("[checks]\n{name} = \"true\"\n")).unwrap();
    let ConfigState::Present { errors, checks, .. } = config(&mut c, &ws).await.state else {
        panic!()
    };
    assert!(!errors.is_empty() && checks.is_empty(), "{checks:?}");

    fs::write(&toml, vec![b'#'; 257 * 1024]).unwrap();
    let large = config(&mut c, &ws).await;
    assert_eq!((large.text, large.sha256), (None, None));
    assert_eq!(large.state, ConfigState::TooLarge { bytes: 257 * 1024 });
    let create = create_cmd(&ws, "b", None);
    assert_eq!(c.refused(create).await, Code::Precondition);
    rig.stop(true).await;
}

/// A commit that ended while a refresh was reading: the refresh, which read
/// the old HEAD, doesn't put it back.
#[tokio::test]
async fn a_refresh_doesnt_undo_a_commit_that_ended_meanwhile() {
    // The first `status` with a gate there waits. By then the refresh has
    // the HEAD from the list of worktrees.
    let also = "case \" $* \" in *' status '*) \
                if mv \"$HOME/gate\" \"$HOME/reached\" 2>/dev/null; then n=0; \
                while ! test -e \"$HOME/go\" && test $n -lt 6000; \
                do sleep 0.02; n=$((n+1)); done; fi;; esac";
    let name = "a_refresh_doesnt_undo_a_commit_that_ended_meanwhile";
    if isolated(name, also, "exit 9").await.is_none() {
        return;
    }
    let mut rig = private_rig().await;
    let root = repo(&rig, "main").await;
    let mut c = rig.dev().await;
    add(&mut c, &root).await;
    let mut w = Watch::new(&rig).await;
    let main = main_of(&w);
    let before = head(&root).await;
    let refreshed: WorktreeSummary =
        serde_json::from_value(c.ok(refresh_cmd(&main)).await).unwrap();
    assert_eq!(refreshed.head.as_ref(), Some(&before));

    // Git runs with the rig's HOME.
    let home = rig.home.clone();
    fs::write(home.join("gate"), "").unwrap();
    fs::write(root.join("a"), "a").unwrap();
    let mut other = rig.dev().await;
    let commits = async {
        until_async(async || home.join("reached").exists()).await;
        let commit = commit_cmd(&main, &["a"], Some(&before));
        let outcome = run(&mut other, &mut w, commit).await;
        fs::write(home.join("go"), "").unwrap();
        outcome
    };
    let (refreshed, outcome) = tokio::join!(c.ok(refresh_cmd(&main)), commits);
    let commit = head(&root).await;
    assert_ne!(commit, before);
    let expected = GitOpOutcome::Committed {
        commit: commit.clone(),
    };
    assert_eq!(outcome, expected);
    let refreshed: WorktreeSummary = serde_json::from_value(refreshed).unwrap();
    assert_eq!(refreshed.head.as_ref(), Some(&commit));
    assert_eq!(view(&rig).await.trees[0].head, Some(commit));
    rig.stop(true).await;
}

/// A refresh finds what the user did outside of Atrium.
#[tokio::test]
async fn a_refresh_shows_branch_head_and_status() {
    let mut rig = private_rig().await;
    let (root, feature) = with_feature(&rig).await;
    let mut c = rig.dev().await;
    add(&mut c, &root).await;
    let w = Watch::new(&rig).await;
    let tree = tree_at(&w, &feature);
    git(&feature, &["checkout", "-b", "renamed"]).await;
    let commit = commit_file(&feature, "more", "").await;
    fs::write(feature.join("new"), "").unwrap();
    fs::write(feature.join("more"), "changed\n").unwrap();
    let now: WorktreeSummary = serde_json::from_value(c.ok(refresh_cmd(&tree)).await).unwrap();
    assert_eq!(now.branch.as_deref(), Some("renamed"));
    assert_eq!(now.head, Some(commit));
    let status = now.git.clone().unwrap();
    // The untracked file is one of the changed ones.
    assert_eq!((status.changed_files, status.untracked), (2, 1));
    assert_eq!(
        view(&rig).await.trees.iter().find(|t| **t == now),
        Some(&now)
    );
    // Its repository is another one now: no git runs there, and it is missing.
    fs::rename(&feature, feature.with_file_name("moved")).unwrap();
    let mut other = Rig::in_folder(private_folder());
    other.home = feature.parent().unwrap().to_owned();
    repo(&other, "feature").await;
    let now: WorktreeSummary = serde_json::from_value(c.ok(refresh_cmd(&tree)).await).unwrap();
    assert_eq!((now.state, now.git), (WorktreeState::Missing, None));
    rig.stop(true).await;
}
