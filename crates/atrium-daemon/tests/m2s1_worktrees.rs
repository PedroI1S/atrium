//! M2 stage 1 tests (contract `docs/contracts/m2-stage1.md`): Daemon: worktrees.
//!
//! The orchestrator wrote the stubs; their bodies are M2S1-07a's, which
//! un-ignores each one as it implements it (contract §8).

mod common;
mod m2s1_git_support;
mod m2s1_support;

use atrium_core::Store;
use atrium_core::store::SqliteStore;
use atrium_protocol::agent::{AgentEvent, AgentEventEnvelope, Provider, ToolKind};
use atrium_protocol::git::*;
use atrium_protocol::limits::*;
use atrium_protocol::wire::{DaemonCommand as Cmd, ErrorCode as Code};
use atrium_protocol::workspace::*;
use common::{Rig, native, soon};
use m2s1_git_support::*;
use m2s1_support::*;
use std::fs;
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
    let marks = rig.folder.path().canonicalize().unwrap().join("marks");
    let mark = rig.folder.path().canonicalize().unwrap().join("mark");
    script(&mark, &format!("echo \"$0 $*\" >> '{}'", marks.display()));
    let program = mark.to_str().unwrap();
    for key in [
        "core.fsmonitor",
        "filter.m.process",
        "diff.external",
        "diff.m.command",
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
    let owned = records.iter().find(|t| t.kind == WorktreeKind::Owned);
    let mut half = owned.unwrap().clone();
    half.state = WorktreeState::Removing;
    half.op = Some(atrium_core::WorktreeOp::Remove {
        discard_changes: true,
        branch: BranchDeletion::Force,
        branch_tip: tree.head.clone(),
    });
    store.put_worktree(&half).await.unwrap();
    half.worktree_id = WorktreeId("wt_0000000000000001".into());
    half.path = path.with_file_name("other");
    half.leaf = None;
    half.state = WorktreeState::Creating;
    half.op = Some(atrium_core::WorktreeOp::Create {
        branch: "atrium/other".into(),
        branch_created: false,
        base_commit: tree.head.clone().unwrap(),
    });
    store.put_worktree(&half).await.unwrap();
    drop(store);
    rig.boot(|_| {}).await;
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
        c.ok(diff(id)).await;
    }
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
