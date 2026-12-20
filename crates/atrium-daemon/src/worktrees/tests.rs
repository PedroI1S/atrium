//! Socket commands with store and Git barriers, and internal ownership checks.
use super::*;
use crate::blocks::Recorder;
use crate::checks::tests::gates::Gates;
use crate::checks::tests::{Bench, connect, git, isolated, native, receive, send, stop, until};
use crate::workspaces::tests::{registered, start, with_git};
use atrium_host::supervise::ProcessRecorder;
use atrium_protocol::wire::{ClientMessage, CommandResult};
use std::sync::atomic::{AtomicU64, Ordering};

const HOUR: Duration = Duration::from_secs(3600);

/// `/tmp` is no place for a worktree: anybody can write to it. This is the
/// folder of the test's own program, below `target`.
fn private_folder() -> tempfile::TempDir {
    let program = std::env::current_exe().unwrap();
    tempfile::tempdir_in(program.parent().unwrap()).unwrap()
}

/// A creation of `path`, as it is stored before anything is made.
fn creation(root: &RootId, path: PathBuf, commit: &str, created_ms: u64) -> WorktreeRecord {
    WorktreeRecord {
        worktree_id: WorktreeId("wt_2222222222222222".into()),
        root_id: root.clone(),
        path,
        kind: WorktreeKind::Owned,
        branch: Some("atrium/new".into()),
        base: None,
        leaf: None,
        state: WorktreeState::Creating,
        op: Some(WorktreeOp::Create {
            branch: "atrium/new".into(),
            branch_created: false,
            base_commit: commit.into(),
        }),
        verdict_seq: 0,
        created_ms,
        updated_ms: 0,
    }
}

/// S7, S14: after `DeadlineExceeded` nothing is made or deleted, though the
/// store was only slow. What a crash would find meanwhile does nothing either.
#[tokio::test]
async fn deadline_wins_during_initial_store() {
    use atrium_protocol::wire::LocationRequest;
    if !isolated("worktrees::tests::deadline_wins_during_initial_store").await {
        return;
    }
    const MINE: &str = "wt_2222222222222222";
    let late = async |what: &str| {
        let bench = Bench::new("[checks]\nx = 'true'").await;
        let inner = bench.inner();
        let root = Path::new(&bench.main.path);
        git(root, &["branch", "atrium/new"]);
        // A creation that failed before it made a folder: its removal is the
        // branch's.
        let gone = root.with_file_name("gone");
        let mut mine = creation(&bench.main.root_id, gone, "c", now_ms());
        mine.state = failed("it failed");
        mine.op = None;
        let edit = inner.ws.edit(inner).await.unwrap();
        save(&edit, &bench.main.workspace_id, &mine, |_| {})
            .await
            .unwrap();
        drop(edit);
        let before = inner.ws.store.worktrees().await.unwrap();
        assert_eq!(before.len(), 3);

        let (workspace_id, root_id) = (bench.main.workspace_id.clone(), bench.main.root_id.clone());
        let (name, base) = ("other".to_owned(), None);
        let call = match what {
            "removal" => "worktrees",
            "creation" => "workspaces",
            _ => "signal",
        };
        let held = bench.gates.after(call);
        let command = match what {
            "removal" => DaemonCommand::RemoveWorktree {
                worktree_id: WorktreeId(MINE.into()),
                discard_changes: true,
                branch: BranchDeletion::Force,
            },
            "creation" => DaemonCommand::CreateWorktree {
                workspace_id,
                root_id,
                name,
                base,
            },
            _ => DaemonCommand::StartThread {
                agent: native(atrium_protocol::policy::Preset::Normal),
                message: None,
                location: LocationRequest::NewWorktree {
                    workspace_id,
                    root_id,
                    name,
                    base,
                },
            },
        };
        let mut client = subscribed(inner).await;
        send(
            &mut client,
            json!(ClientMessage::Command {
                request_id: 2,
                command
            }),
        )
        .await;
        held.reached().await;
        let answer = receive(&mut client).await;
        assert!(
            matches!(
                answer,
                ServerMessage::Response {
                    result: CommandResult::Err {
                        code: ErrorCode::DeadlineExceeded,
                        ..
                    },
                    ..
                }
            ),
            "{what}: {answer:?}"
        );
        bench.gates.clear(call);
        assert_eq!(inner.ws.store.worktrees().await.unwrap(), before, "{what}");
        assert_eq!(inner.hub().ws.trees.len(), before.len());
        assert!(
            crate::commands::list_threads(inner)
                .await
                .unwrap()
                .is_empty()
        );
        drop(held);
        drop(inner.ws.edit(inner).await.unwrap());
        until(async || inner.store.threads().await.unwrap().is_empty()).await;
        until(async || crate::git_ops::running(inner) == 0).await;
        let now = inner.ws.store.worktrees().await.unwrap();
        assert_eq!(now, before, "{what}");
        assert_eq!(inner.hub().ws.trees.len(), before.len());
        let branches = std::fs::read_dir(root.join(".git/refs/heads/atrium")).unwrap();
        assert_eq!(branches.count(), 1, "{what}");
        let threads = crate::commands::list_threads(inner).await.unwrap();
        assert_eq!(threads.len(), 0, "{what}");
        stop(bench.daemon).await;
    };
    tokio::join!(late("removal"), late("creation"), late("session"));
}

async fn subscribed(inner: &Inner) -> tokio::net::UnixStream {
    let mut stream = connect(inner).await;
    send(
        &mut stream,
        json!(ClientMessage::SubscribeWorkspaces { request_id: 1 }),
    )
    .await;
    while !matches!(receive(&mut stream).await, ServerMessage::WorkspacesSynced) {}
    stream
}

#[tokio::test]
async fn a_new_session_publishes_only_after_both_writes() {
    use atrium_protocol::wire::LocationRequest;
    if !isolated("worktrees::tests::a_new_session_publishes_only_after_both_writes").await {
        return;
    }
    for call in ["put_worktree", "rename"] {
        let mut bench = Bench::new("[checks]\nx='true'").await;
        let inner = bench.inner();
        let before = inner.ws.store.worktrees().await.unwrap();
        let mut stream = subscribed(inner).await;
        let command = DaemonCommand::StartThread {
            agent: native(atrium_protocol::policy::Preset::Normal),
            message: None,
            location: LocationRequest::NewWorktree {
                workspace_id: bench.main.workspace_id.clone(),
                root_id: bench.main.root_id.clone(),
                name: "other".into(),
                base: None,
            },
        };
        bench.gates.fail(call);
        send(
            &mut stream,
            json!(ClientMessage::Command {
                request_id: 2,
                command
            }),
        )
        .await;
        if call == "rename" {
            let ServerMessage::WorktreeUpdated { worktree } = receive(&mut stream).await else {
                panic!("missing end for accepted creation")
            };
            assert!(matches!(worktree.state, WorktreeState::Failed { .. }));
            assert!(worktree.branch.is_none());
            assert!(!Path::new(&worktree.path).exists());
        }
        let answer = receive(&mut stream).await;
        assert!(
            matches!(
                answer,
                ServerMessage::Response {
                    result: CommandResult::Err {
                        code: ErrorCode::Internal,
                        ..
                    },
                    ..
                }
            ),
            "{answer:?}"
        );
        let after = inner.ws.store.worktrees().await.unwrap();
        if call == "put_worktree" {
            assert_eq!(after, before);
        } else {
            assert_eq!(after.len(), before.len() + 1);
            assert!(after.iter().all(|t| t.op.is_none()));
        }
        assert!(inner.store.threads().await.unwrap().is_empty());
        assert!(inner.sessions().is_empty());
        assert!(bench.agents.try_recv().is_err());
        stop(bench.daemon).await;
    }
}

/// The same inode isn't the same folder: it has to be as old as its record.
#[test]
fn a_folder_is_atriums_only_if_it_was_born_with_its_record() {
    let temp = private_folder();
    let path = temp.path().join("leaf");
    let root = RootId("rt_1111111111111111".into());
    let start = now_ms();
    let ms = |time: Duration| time.as_millis() as u64;
    let record = |ago| creation(&root, path.clone(), "c", start - ms(ago));
    assert_eq!(leaf(&record(Duration::ZERO)).unwrap(), Leaf::Nothing);
    std::fs::create_dir(&path).unwrap();
    let meta = std::fs::symlink_metadata(&path).unwrap();
    let id = LeafId {
        dev: meta.dev(),
        ino: meta.ino(),
    };
    let found = |ago, id| {
        let mut t = record(ago);
        t.leaf = id;
        leaf(&t).unwrap()
    };
    let made = born(&meta).expect("a file system that says when");
    assert_eq!(found(Duration::ZERO, Some(id)), Leaf::Ours(made));
    // It waited for the root's lock.
    let waited = GIT_WORKTREE_TIMEOUT / 2;
    assert_eq!(found(waited, Some(id)), Leaf::Ours(made));
    assert_eq!(found(HOUR, Some(id)), Leaf::Replaced);
    let other = LeafId { ino: 1, ..id };
    for id in [None, Some(other)] {
        assert_eq!(found(Duration::ZERO, id), Leaf::Replaced);
    }
    // Older than its record: the clock was changed, and nothing is sure.
    let mut t = record(Duration::ZERO);
    t.leaf = Some(id);
    t.created_ms += ms(HOUR);
    assert_eq!(leaf(&t).unwrap(), Leaf::Unsure(OLDER));
    // A removal needs to be sure that it is Atrium's, a session only that it
    // isn't another one.
    assert_eq!(leaf(&t).unwrap().foreign(), Some(OLDER));
    assert!(!made_again(&t));
    t.created_ms -= ms(HOUR * 2);
    assert_eq!(leaf(&t).unwrap().foreign(), Some(REPLACED));
    assert!(made_again(&t));
    // Atrium didn't make this one, so it knows nothing about its folder.
    t.leaf = None;
    assert!(!made_again(&t));
    // A link there isn't followed.
    std::fs::remove_dir(&path).unwrap();
    std::os::unix::fs::symlink(temp.path(), &path).unwrap();
    assert_eq!(found(Duration::ZERO, None), Leaf::Replaced);
}

/// `/proc` is such a file system. A worktree there couldn't be removed, but
/// its sessions and checks would work.
#[cfg(target_os = "linux")]
#[test]
fn without_birth_times_a_folder_is_used_but_not_removed() {
    let path = Path::new("/proc/sys");
    let meta = std::fs::symlink_metadata(path).unwrap();
    assert_eq!(born(&meta), None);
    let root = RootId("rt_1111111111111111".into());
    let mut t = creation(&root, path.into(), "c", now_ms());
    let (dev, ino) = (meta.dev(), meta.ino());
    t.leaf = Some(LeafId { dev, ino });
    assert_eq!(leaf(&t).unwrap(), Leaf::Unsure(NO_BIRTH));
    assert_eq!(leaf(&t).unwrap().foreign(), Some(NO_BIRTH));
    assert!(!made_again(&t));
    t.leaf = Some(LeafId { dev, ino: ino + 1 });
    assert!(made_again(&t));
}

/// [`git_dir`] says what is in a worktree's place, because what the user can
/// do about it differs.
#[test]
fn the_refusal_of_a_folder_says_what_is_there() {
    let temp = private_folder();
    let base = temp.path().canonicalize().unwrap();
    let repository = |name: &str| {
        let path = base.join(name);
        std::fs::create_dir(&path).unwrap();
        git(&path, &["init", "-b", "dev"]);
        git(&path, &["commit", "--allow-empty", "-m", "base"]);
        path
    };
    let (main, other) = (repository("main"), repository("other"));
    let (leaf, sibling) = (base.join("leaf"), base.join("sibling"));
    for path in [&leaf, &sibling] {
        let branch = path.file_name().unwrap().to_str().unwrap();
        let path = path.to_str().unwrap();
        git(&main, &["worktree", "add", "-b", branch, path]);
    }
    let root = RootRecord {
        root_id: RootId("rt_1111111111111111".into()),
        position: 0,
        path: main.clone(),
        common_dir: main.join(".git"),
        trusted_sha256: None,
    };
    let dir = git_dir(&root, &leaf).unwrap();
    assert_eq!(dir, main.join(".git/worktrees/leaf"));
    assert_eq!(git_dir(&root, &main).unwrap(), main.join(".git"));
    let refused = |checkout: &Path, why: &str| {
        let (code, message) = git_dir(&root, checkout).unwrap_err();
        assert_eq!(code, ErrorCode::Precondition);
        assert!(message.contains(why), "{message:?} isn't {why:?}");
    };
    let own = std::fs::read(leaf.join(".git")).unwrap();
    let points_to = |git_dir: &Path| {
        let text = format!("gitdir: {}\n", git_dir.display());
        std::fs::write(leaf.join(".git"), text).unwrap();
    };
    points_to(&main.join(".git/worktrees/sibling"));
    refused(&leaf, "another worktree");
    points_to(&main.join(".git"));
    refused(&leaf, "another worktree");
    points_to(&other.join(".git"));
    refused(&leaf, "another repository");
    points_to(&base.join("nowhere"));
    refused(&leaf, "git knows");
    // It says everything that git's own folder says, and isn't in its place.
    let made_up = base.join("made-up");
    std::fs::create_dir(&made_up).unwrap();
    let note = |name: &str, path: PathBuf| {
        std::fs::write(made_up.join(name), path.to_str().unwrap()).unwrap();
    };
    note("commondir", main.join(".git"));
    note("gitdir", leaf.join(".git"));
    points_to(&made_up);
    refused(&leaf, "git knows");
    std::fs::remove_file(leaf.join(".git")).unwrap();
    refused(&leaf, "git knows");
    std::fs::write(leaf.join(".git"), own).unwrap();
    git_dir(&root, &leaf).unwrap();
    let moved = base.join("moved");
    std::fs::rename(&leaf, &moved).unwrap();
    refused(&leaf, "is gone");
    std::os::unix::fs::symlink(&moved, &leaf).unwrap();
    refused(&leaf, "was replaced");
}

/// A cleanup goes on after a stop, but not for longer than the stop waits:
/// its git is refused then, and the intent or the message says what is left.
#[tokio::test]
async fn an_overdue_cleanup_is_ended() {
    let name = "worktrees::tests::an_overdue_cleanup_is_ended";
    if std::env::var_os("ATRIUM_TEST_ISOLATED").is_none() {
        return with_held_git(name).await;
    }
    for action in ["commit", "create", "remove"] {
        cancel_during_cleanup(action).await;
    }
    let Some(dir) = with_git(name).await else {
        return;
    };
    let daemon = start(&dir).await;
    let inner = daemon.inner.clone();
    let (root_id, main) = registered(&inner, &dir.join("main")).await;
    let root = root_record(inner.ws.store.as_ref(), &root_id)
        .await
        .unwrap();
    let workspace = inner.hub().ws.trees[&main].workspace_id.clone();
    let by = Instant::now() + 10 * COMMAND_DEADLINE;
    let guard = RootWrite::acquire(&inner, &root_id, None, by)
        .await
        .unwrap();
    let place = private_folder();
    let base = place.path().canonicalize().unwrap().join("wt");
    let running = CancelToken::default();
    let made = async |name: &str, commit: &str| {
        let mut t = creation(&root_id, base.join(name), commit, now_ms());
        let made = create::make(&inner, &guard, &workspace, &root, &mut t, &running);
        (made.await.map(drop), t)
    };
    // It makes the folder, and then there is no such commit.
    let nothing = "1".repeat(40);
    let failed = |made| match made {
        Err(Stop::Failed(message)) => message,
        _ => panic!("it can't be made"),
    };
    let (cleaned, t) = made("cleaned", &nothing).await;
    assert!(!failed(cleaned).contains("Not cleaned up"));
    assert!(!t.path.exists());
    let ctx = context(&root_id, None, &root.path, None, by, &running);
    let commit = guard.git().resolve(&ctx, &repo(&root), "dev").await;
    let (ready, mut t) = made("ready", &commit.unwrap()).await;
    assert!(ready.is_ok());
    (t.op, t.state) = (None, WorktreeState::Ready);
    let edit = inner.ws.edit(&inner).await.unwrap();
    save(&edit, &workspace, &t, |_| {}).await.unwrap();
    drop(edit);

    // What `stop_within` does when its time is over. It ends a process that
    // runs already, and no other one is recorded.
    let late = late_context(&inner, &root_id, &t.worktree_id, &t.path, None);
    assert!(!late.cancel.is_cancelled());
    inner.ws.cleanup_token().cancel();
    assert!(late.cancel.is_cancelled());
    let remove = DaemonCommand::RemoveWorktree {
        worktree_id: t.worktree_id.clone(),
        discard_changes: true,
        branch: BranchDeletion::Force,
    };
    drop(guard);
    command(&inner, remove).await.unwrap();
    let mut state = WorktreeState::Removing;
    until(async || {
        let trees = inner.ws.store.worktrees().await.unwrap();
        let tree = trees.into_iter().find(|w| w.worktree_id == t.worktree_id);
        state = tree.expect("its record stays").state;
        state != WorktreeState::Removing
    })
    .await;
    assert!(matches!(state, WorktreeState::Failed { .. }), "{state:?}");

    drop(inner);
    daemon.stop(true);
    tokio::time::timeout(COMMAND_DEADLINE, daemon.stopped())
        .await
        .unwrap();
}

/// Run in a private home with a Git wrapper. Only the final HEAD read and
/// branch deletion wait on the FIFO. A failed add makes creation undo its
/// branch, and a normal removal deletes its branch by request.
async fn with_held_git(name: &str) {
    use std::os::unix::fs::PermissionsExt;
    let home = tempfile::tempdir_in("/tmp").unwrap();
    let script = home.path().join("git");
    std::fs::write(
        &script,
        r#"#!/bin/sh
PATH=${PATH#*:}
if test -f "$HOME/armed"; then
    case " $* " in
        *" worktree add "*) exit 1 ;;
        *" update-ref -d "*|*" HEAD^{commit} "*)
            mkfifo "$HOME/held" || exit 2
            read -r release < "$HOME/held" ;;
    esac
fi
exec git "$@"
"#,
    )
    .unwrap();
    std::fs::set_permissions(script, std::fs::Permissions::from_mode(0o700)).unwrap();
    let path = std::env::var_os("PATH").unwrap();
    let dirs = std::iter::once(home.path().to_owned()).chain(std::env::split_paths(&path));
    let child = tokio::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", name, "--nocapture"])
        .env_clear()
        .env("PATH", std::env::join_paths(dirs).unwrap())
        .env("HOME", home.path())
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("ATRIUM_TEST_ISOLATED", "1")
        .kill_on_drop(true)
        .output();
    let output = tokio::time::timeout(12 * COMMAND_DEADLINE, child)
        .await
        .unwrap()
        .unwrap();
    assert!(
        output.status.success() && String::from_utf8_lossy(&output.stdout).contains("1 passed"),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

async fn cancel_during_cleanup(action: &str) {
    use atrium_protocol::git::{CommitRequest, GitOpOutcome, GitOpState};
    let home = tempfile::tempdir_in("/tmp").unwrap();
    let mut options = crate::workspaces::tests::options(home.path());
    options.dev_socket = true;
    let daemon = crate::Daemon::start(options).await.unwrap();
    let inner = &daemon.inner;
    let folder = private_folder();
    let root = folder.path().canonicalize().unwrap().join("main");
    let (root_id, main) = registered(inner, &root).await;
    let tree = inner.hub().ws.trees[&main].clone();
    let create = DaemonCommand::CreateWorktree {
        workspace_id: tree.workspace_id,
        root_id,
        name: "other".into(),
        base: None,
    };
    let command = match action {
        "commit" => {
            git(&root, &["config", "user.name", "test"]);
            git(&root, &["config", "user.email", "test@example.invalid"]);
            std::fs::write(root.join("file"), "new").unwrap();
            DaemonCommand::Commit {
                worktree_id: main,
                request: CommitRequest {
                    files: vec![FileId("66696c65".into())],
                    expected_head: tree.head,
                    message: "change".into(),
                },
            }
        }
        "create" => create,
        _ => {
            let t: WorktreeSummary =
                serde_json::from_value(command(inner, create).await.unwrap()).unwrap();
            until(async || inner.hub().ws.trees[&t.worktree_id].state != WorktreeState::Creating)
                .await;
            assert_eq!(
                inner.hub().ws.trees[&t.worktree_id].state,
                WorktreeState::Ready
            );
            DaemonCommand::RemoveWorktree {
                worktree_id: t.worktree_id,
                discard_changes: true,
                branch: BranchDeletion::Force,
            }
        }
    };
    let mut stream = subscribed(inner).await;
    std::fs::write(home.path().join("armed"), "").unwrap();
    send(
        &mut stream,
        json!(ClientMessage::Command {
            request_id: 2,
            command
        }),
    )
    .await;
    let ended = async {
        loop {
            match receive(&mut stream).await {
                ServerMessage::GitOpUpdated { op }
                    if matches!(
                        op.state,
                        GitOpState::Finished {
                            outcome: GitOpOutcome::Committed { .. }
                        }
                    ) =>
                {
                    break;
                }
                ServerMessage::WorktreeUpdated { worktree }
                    if matches!(worktree.state, WorktreeState::Failed { .. }) =>
                {
                    break;
                }
                ServerMessage::Response {
                    result: CommandResult::Ok { .. },
                    ..
                }
                | ServerMessage::GitOpUpdated { .. }
                | ServerMessage::WorktreeUpdated { .. } => {}
                other => panic!("{action}: {other:?}"),
            }
        }
    };
    tokio::pin!(ended);
    tokio::select! {
        () = &mut ended => panic!("{action} ended before its cleanup"),
        () = until(async || home.path().join("held").exists()) => {}
    }
    assert_eq!(inner.ws.store.processes().await.unwrap().len(), 1);
    inner.ws.cleanup_token().cancel();
    // The independent Git deadline must not be what ends this process.
    let prompt = tokio::time::timeout(COMMAND_DEADLINE / 2, &mut ended)
        .await
        .is_ok();
    if !prompt {
        ended.await;
    }
    assert!(inner.ws.store.processes().await.unwrap().is_empty());
    stop(daemon).await;
    assert!(prompt, "{action} ignored cleanup cancellation");
}

async fn gated_store(home: &Path) -> (crate::Daemon, Arc<Gates>, Arc<AtomicU64>) {
    let mut options = crate::workspaces::tests::options(home);
    options.dev_socket = true;
    let free = Arc::new(AtomicU64::new(u64::MAX));
    let space = free.clone();
    options.store.free_space = Arc::new(move || space.load(Ordering::Relaxed));
    let gates = Gates::install(&mut options);
    let daemon = crate::Daemon::start(options).await.unwrap();
    (daemon, gates, free)
}

#[tokio::test]
async fn acknowledging_during_a_retry_retires_the_uncertainty() {
    if !isolated("worktrees::tests::acknowledging_during_a_retry_retires_the_uncertainty").await {
        return;
    }
    let temp = tempfile::tempdir_in("/tmp").unwrap();
    let home = temp.path().canonicalize().unwrap();
    let (daemon, gates, free) = gated_store(&home).await;
    let inner = &daemon.inner;
    let (root, main) = registered(inner, &home.join("main")).await;
    let workspace = inner.hub().ws.trees[&main].workspace_id.clone();
    let mut t = creation(&root, home.join("gone"), "c", now_ms());
    let edit = inner.ws.edit(inner).await.unwrap();
    save(&edit, &workspace, &t, |_| {}).await.unwrap();
    drop(edit);
    t.state = failed("failed");
    t.op = None;
    let mut client = connect(inner).await;
    free.store(0, Ordering::Relaxed);
    let held = gates.after("put_worktree");
    let left = [(
        BlockKind::CleanupUnverified {
            message: "scan".into(),
        },
        true,
    )];
    let cancel = CancelToken::default();
    let done = settle(inner, &workspace, &mut t, &left, &cancel, |_| {});
    let ack = async {
        held.reached().await;
        gates.clear("put_worktree");
        let block_id = inner.ws.store.blocks().await.unwrap().remove(0).block_id;
        free.store(u64::MAX, Ordering::Relaxed);
        let command = DaemonCommand::AcknowledgeBlock { block_id };
        send(
            &mut client,
            json!(ClientMessage::Command {
                request_id: 1,
                command
            }),
        )
        .await;
        drop(held);
        assert!(matches!(
            receive(&mut client).await,
            ServerMessage::Response {
                result: CommandResult::Ok { .. },
                ..
            }
        ));
    };
    tokio::join!(done, ack);
    assert!(inner.ws.store.blocks().await.unwrap().is_empty());
    assert!(
        inner
            .ws
            .store
            .worktrees()
            .await
            .unwrap()
            .iter()
            .all(|t| t.op.is_none())
    );
    stop(daemon).await;
}

/// Hold the first durable write until after the socket answer, then fail
/// it and every retry. Even without storage the subscriber must see an end.
#[tokio::test]
async fn a_late_store_failure_reaches_the_subscriber() {
    use atrium_protocol::git::{CommitRequest, GitOpOutcome, GitOpState};
    if !isolated("worktrees::tests::a_late_store_failure_reaches_the_subscriber").await {
        return;
    }
    let exercise = async |what: &str| {
        let temp = tempfile::tempdir_in("/tmp").unwrap();
        let home = temp.path().canonicalize().unwrap();
        let (daemon, gates, free) = gated_store(&home).await;
        let inner = &daemon.inner;
        let (root_id, worktree_id) = registered(inner, &home.join("main")).await;
        let workspace_id = inner.hub().ws.trees[&worktree_id].workspace_id.clone();
        let command = match what {
            "commit" => DaemonCommand::Commit {
                worktree_id,
                request: CommitRequest {
                    files: vec![FileId("61".into())],
                    expected_head: None,
                    message: "commit".into(),
                },
            },
            "create" => DaemonCommand::CreateWorktree {
                workspace_id,
                root_id,
                name: "new".into(),
                base: None,
            },
            _ => {
                let mut t = creation(&root_id, home.join("gone"), "c", now_ms());
                t.op = None;
                t.state = failed("no checkout");
                let edit = inner.ws.edit(inner).await.unwrap();
                save(&edit, &workspace_id, &t, |_| {}).await.unwrap();
                DaemonCommand::RemoveWorktree {
                    worktree_id: t.worktree_id,
                    discard_changes: true,
                    branch: BranchDeletion::Keep,
                }
            }
        };
        let mut stream = subscribed(inner).await;
        let held = gates.before(if what == "commit" {
            "put_git_op"
        } else {
            "put_worktree"
        });
        send(
            &mut stream,
            json!(ClientMessage::Command {
                request_id: 2,
                command
            }),
        )
        .await;
        held.reached().await;
        let reply = receive(&mut stream).await;
        let ServerMessage::Response {
            result: CommandResult::Ok { value },
            ..
        } = reply
        else {
            panic!("{what}: {reply:?}")
        };
        free.store(0, Ordering::Relaxed);
        // Finished git ops normally bypass the free-space check.
        gates.fail("put_git_op");
        drop(held);
        match receive(&mut stream).await {
            ServerMessage::GitOpUpdated { op } => {
                assert_eq!(value["op_id"], json!(op.op_id));
                assert!(matches!(
                    op.state,
                    GitOpState::Finished {
                        outcome: GitOpOutcome::Refused { .. }
                    }
                ));
                assert!(op.finished_at_ms.is_some());
                let mut snapshot = connect(inner).await;
                send(
                    &mut snapshot,
                    json!(ClientMessage::SubscribeWorkspaces { request_id: 1 }),
                )
                .await;
                loop {
                    match receive(&mut snapshot).await {
                        ServerMessage::WorkspacesSynced => break,
                        ServerMessage::GitOpUpdated { .. } => {
                            panic!("unstored refusal in snapshot")
                        }
                        _ => {}
                    }
                }
            }
            ServerMessage::WorktreeUpdated { worktree } => {
                assert!(matches!(worktree.state, WorktreeState::Failed { .. }));
                if what == "create" {
                    assert_eq!(value["worktree_id"], json!(worktree.worktree_id));
                } else {
                    assert_eq!(worktree.worktree_id.0, "wt_2222222222222222");
                }
            }
            other => panic!("{what}: {other:?}"),
        }
        assert!(
            inner
                .ws
                .store
                .git_ops()
                .await
                .unwrap()
                .iter()
                .all(|op| matches!(op.state, GitOpState::Finished { .. }))
        );
        assert!(
            inner
                .ws
                .store
                .worktrees()
                .await
                .unwrap()
                .iter()
                .all(|t| t.op.is_none())
        );
        stop(daemon).await;
    };
    tokio::join!(exercise("commit"), exercise("remove"), exercise("create"));
}

/// A creation that is cancelled before it made anything makes nothing. One
/// that isn't makes a worktree that is Atrium's, and a worktree that git was
/// given long after the folder was made isn't.
#[tokio::test]
async fn a_cancelled_creation_makes_nothing_and_a_late_registration_isnt_ours() {
    let name = "worktrees::tests::\
                a_cancelled_creation_makes_nothing_and_a_late_registration_isnt_ours";
    let Some(dir) = with_git(name).await else {
        return;
    };
    let daemon = start(&dir).await;
    let inner = daemon.inner.clone();
    let (root_id, main) = registered(&inner, &dir.join("main")).await;
    let root = root_record(inner.ws.store.as_ref(), &root_id)
        .await
        .unwrap();
    let workspace = inner.hub().ws.trees[&main].workspace_id.clone();
    let until = Instant::now() + COMMAND_DEADLINE;
    let guard = RootWrite::acquire(&inner, &root_id, None, until)
        .await
        .unwrap();
    let git = guard.git();
    let ctx = |cancel: &CancelToken| context(&root_id, None, &root.path, None, until, cancel);
    let running = CancelToken::default();
    let commit = git.resolve(&ctx(&running), &repo(&root), "dev").await;
    let place = private_folder();
    let path = place.path().canonicalize().unwrap().join("wt/new");
    let mut t = creation(&root_id, path.clone(), &commit.unwrap(), now_ms());

    let cancelled = CancelToken::default();
    cancelled.cancel();
    let made = create::steps(&inner, git, &ctx(&cancelled), &workspace, &root, &mut t).await;
    assert_eq!(made.unwrap_err(), blocks::stopping());
    assert!(!path.parent().unwrap().exists());
    let stored = inner.ws.store.worktrees().await.unwrap();
    assert_eq!(stored.len(), 1, "only the main checkout");

    create::steps(&inner, git, &ctx(&running), &workspace, &root, &mut t)
        .await
        .unwrap();
    let Leaf::Ours(made) = leaf(&t).unwrap() else {
        panic!()
    };
    assert_eq!(registered_here(&root, &t, made), Ok(()));
    let late = registered_here(&root, &t, made - HOUR);
    assert_eq!(late, Err(REPLACED.into()));

    // A read between two of its processes when the removal came: it gets no
    // other, and the user learns why.
    inner.hub().ws.trees.get_mut(&t.worktree_id).unwrap().state = WorktreeState::Removing;
    let read = context(&root_id, Some(&t.worktree_id), &path, None, until, &running);
    let refused = Recorder::new(&inner, None).intent(&read.owner).await;
    assert!(refused.unwrap_err().contains("removed"));
    let error = git_read(&inner)
        .commit_info(&read, &path)
        .await
        .unwrap_err();
    let (code, _) = read_failure(&inner, &t.worktree_id, error);
    assert_eq!(code, ErrorCode::Busy);

    drop((guard, inner));
    daemon.stop(true);
    tokio::time::timeout(COMMAND_DEADLINE, daemon.stopped())
        .await
        .unwrap();
}
