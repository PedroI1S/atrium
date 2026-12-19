//! What a socket can't reach: the files of the logs, the output that M2S1-07b
//! streams, and a daemon that is kept from answering.
use std::collections::HashSet;
use std::ffi::OsStr;
use std::fs;
use std::io::Read;
use std::os::unix::fs::symlink;
use std::path::Path;

use atrium_checks::{RunSink, StartDecision};
use atrium_host::lifecycle::Paths;
use atrium_host::supervise::{ProcessOwner, ProcessRecorder};
use atrium_protocol::limits::{MAX_STREAM_QUEUE_BYTES, STREAM_FRAME_BYTES};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::UnixStream;
use tokio::sync::broadcast::error::TryRecvError;

use super::logs::{Live, Output, output, remove, sweep};
use super::*;
use crate::{Daemon, Options};

/// How long something may take that should happen at once.
pub(crate) const SOON: Duration = Duration::from_secs(20);

/// A daemon in `dir`, and the main and the linked worktree of a repository
/// that is registered in it.
pub(crate) async fn project(dir: &Path) -> (Daemon, WorktreeSummary, WorktreeSummary) {
    project_with(dir, |_| {}).await
}

async fn project_with(
    dir: &Path,
    change: impl FnOnce(&mut Options),
) -> (Daemon, WorktreeSummary, WorktreeSummary) {
    let paths = Paths {
        runtime_dir: dir.join("run"),
        data_dir: dir.join("data"),
        socket: dir.join("run/d.sock"),
        lock: dir.join("run/lock"),
        store: dir.join("data/db"),
        snapshots_dir: dir.join("data/snapshots"),
        logs_dir: dir.join("data/logs"),
        app_identity: dir.join("data/app"),
    };
    let home = dir.join("home");
    let root = home.join("main");
    fs::create_dir_all(&root).unwrap();
    let root = root.canonicalize().unwrap();
    git(&root, &["init", "-b", "dev"]);
    git(&root, &["commit", "--allow-empty", "-m", "base"]);
    git(&root, &["worktree", "add", "-b", "agent", "../linked"]);
    let mut options = Options::new(paths, home);
    options.unit_paths_runner = None;
    options.dev_socket = true;
    change(&mut options);
    let daemon = Daemon::start(options).await.unwrap();
    let add = DaemonCommand::AddWorkspace {
        name: None,
        roots: vec![root.to_str().unwrap().into()],
    };
    workspaces::command(&daemon.inner, add).await.unwrap();
    let tree = |kind| {
        let hub = daemon.inner.hub();
        let found = hub.ws.trees.values().find(|tree| tree.kind == kind);
        found.unwrap().clone()
    };
    let (main, linked) = (tree(WorktreeKind::Main), tree(WorktreeKind::Discovered));
    (daemon, main, linked)
}

pub(crate) fn git(dir: &Path, args: &[&str]) {
    let output = std::process::Command::new("git")
        .env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap())
        .env("HOME", dir)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_AUTHOR_NAME", "Test")
        .env("GIT_AUTHOR_EMAIL", "test@example.invalid")
        .env("GIT_COMMITTER_NAME", "Test")
        .env("GIT_COMMITTER_EMAIL", "test@example.invalid")
        .current_dir(dir)
        .args(args)
        .output()
        .unwrap();
    assert!(output.status.success(), "{args:?} {output:?}");
}

pub(crate) async fn stop(daemon: Daemon) {
    daemon.stop(true);
    tokio::time::timeout(SOON, daemon.stopped()).await.unwrap();
}

async fn send(stream: &mut UnixStream, message: Value) {
    let payload = serde_json::to_vec(&message).unwrap();
    let length = payload.len() as u32 + 1;
    stream.write_all(&length.to_be_bytes()).await.unwrap();
    stream.write_all(&[0]).await.unwrap();
    stream.write_all(&payload).await.unwrap();
}

async fn receive(stream: &mut UnixStream) -> ServerMessage {
    tokio::time::timeout(SOON, async {
        let length = stream.read_u32().await.unwrap() as usize;
        let mut frame = vec![0; length];
        stream.read_exact(&mut frame).await.unwrap();
        serde_json::from_slice(&frame[1..]).unwrap()
    })
    .await
    .unwrap()
}

/// `DeadlineExceeded` means that nothing was started, and nothing starts
/// afterwards either.
#[tokio::test]
async fn past_its_deadline_a_command_starts_nothing() {
    use atrium_protocol::wire::{AgentLaunch, ClientMessage, ClientRole, CommandResult};
    let temp = tempfile::tempdir_in("/tmp").unwrap();
    let (daemon, main, _) = project(temp.path()).await;
    let inner = &daemon.inner;
    let mut client = UnixStream::connect(&inner.options.paths.socket)
        .await
        .unwrap();
    let hello = ClientMessage::Hello {
        protocol_version: atrium_protocol::PROTOCOL_VERSION,
        client_name: "test".into(),
        role: ClientRole::Dev,
        replace: None,
    };
    send(&mut client, json!(hello)).await;
    assert!(matches!(
        receive(&mut client).await,
        ServerMessage::Welcome { .. }
    ));
    let held = inner.ws.edit(inner).await.unwrap();
    let commands = [
        DaemonCommand::RunChecks {
            worktree_id: main.worktree_id.clone(),
            checks: None,
            thread_id: None,
        },
        DaemonCommand::StartThread {
            agent: AgentLaunch::Fake {
                tokens_per_second: 100,
                chunk_chars: 8,
                duration_ms: 10,
                tool_call_every_ms: 0,
                approval_at_ms: None,
                question_at_ms: None,
            },
            message: None,
            location: atrium_protocol::wire::LocationRequest::Existing {
                worktree_id: main.worktree_id.clone(),
            },
        },
    ];
    for (n, command) in commands.into_iter().enumerate() {
        let command = ClientMessage::Command {
            request_id: n as u64 + 1,
            command,
        };
        send(&mut client, json!(command)).await;
    }
    for _ in 0..2 {
        let answer = receive(&mut client).await;
        assert!(
            matches!(
                &answer,
                ServerMessage::Response {
                    result: CommandResult::Err {
                        code: ErrorCode::DeadlineExceeded,
                        ..
                    },
                    ..
                }
            ),
            "{answer:?}"
        );
    }
    drop(held);
    // The thread was stored before it could wait: it goes again.
    let tree = main.worktree_id.clone();
    tokio::time::timeout(SOON, async {
        while !inner.hub().members(&tree).is_empty() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    assert!(inner.sessions().is_empty());
    assert!(inner.ws.store.run_ids().await.unwrap().is_empty());
    stop(daemon).await;
}

/// The runner's question right before a start, where a command's own checks
/// would answer first: nothing runs past its deadline, with other bytes than
/// the trusted ones, outside a known worktree or without room for its rows.
#[tokio::test]
async fn a_run_starts_only_while_everything_still_holds() {
    let temp = tempfile::tempdir_in("/tmp").unwrap();
    let free = Arc::new(std::sync::atomic::AtomicU64::new(u64::MAX));
    let (daemon, main, _) = project_with(temp.path(), |options| {
        let free = free.clone();
        options.store.free_space = Arc::new(move || free.load(Ordering::Relaxed));
    })
    .await;
    let inner = &daemon.inner;
    let root = Path::new(&main.path);
    fs::write(root.join("atrium.toml"), "[checks]\na = 'true'\n").unwrap();
    let soon = Instant::now() + SOON;
    let (edit, loaded) =
        workspaces::config::current(inner, &main.workspace_id, &main.root_id, soon)
            .await
            .unwrap();
    drop(edit);
    let sha256 = loaded.file.sha256.unwrap();
    let trust = DaemonCommand::TrustConfig {
        workspace_id: main.workspace_id.clone(),
        root_id: main.root_id.clone(),
        sha256: sha256.clone(),
    };
    workspaces::command(inner, trust).await.unwrap();

    let sink = super::sink::Sink(Arc::downgrade(inner));
    let run = CheckRunId("run_00000000000000000000000000000000".into());
    let tree = &main.worktree_id;
    let ask = async |tree: &WorktreeId, sha256: &str| sink.may_start(&run, tree, 0, sha256).await;
    assert_eq!(ask(tree, &sha256).await, StartDecision::Start);
    let other = ask(tree, &"0".repeat(64)).await;
    assert!(matches!(other, StartDecision::Reject { .. }), "{other:?}");
    let gone = ask(&WorktreeId("wt_gone".into()), &sha256).await;
    assert!(matches!(gone, StartDecision::Reject { .. }), "{gone:?}");
    free.store(0, Ordering::Relaxed);
    assert_eq!(ask(tree, &sha256).await, StartDecision::Hold);
    free.store(u64::MAX, Ordering::Relaxed);
    let state = |state| inner.hub().ws.trees.get_mut(tree).unwrap().state = state;
    state(WorktreeState::Creating);
    let unready = ask(tree, &sha256).await;
    assert!(matches!(unready, StartDecision::Reject { .. }));
    let refused = enqueue(inner, tree, None, None, CheckTrigger::Manual, soon).await;
    assert_eq!(refused.unwrap_err().0, ErrorCode::Precondition);
    state(WorktreeState::Ready);

    let late = enqueue(
        inner,
        tree,
        None,
        None,
        CheckTrigger::Manual,
        Instant::now(),
    )
    .await;
    assert_eq!(late.unwrap_err().0, ErrorCode::DeadlineExceeded);
    assert!(inner.ws.store.run_ids().await.unwrap().is_empty());
    stop(daemon).await;
}

/// What M2S1-07b opens for `OpenCheckOutput`.
#[tokio::test]
async fn stored_output_is_the_checks_own_file_or_refused() {
    let temp = tempfile::tempdir_in("/tmp").unwrap();
    let (daemon, main, _) = project(temp.path()).await;
    let inner = &daemon.inner;
    let mut run = run(&[CheckStatus::Pending, CheckStatus::Pending]);
    run.workspace_id = main.workspace_id.clone();
    run.worktree_id = main.worktree_id.clone();
    run.state = CheckRunState::Queued;
    let record = RunRecord {
        config: RunConfig {
            sha256: "0".repeat(64),
            checks: vec![],
            prepare: None,
            env: vec![],
            fail_fast: false,
        },
        selected: vec![],
        summary: run.clone(),
    };
    inner.ws.store.insert_run(&record).await.unwrap();
    let code = async |id: &CheckRunId, position| match output(inner, id, position).await {
        Ok(_) => panic!("there is no output"),
        Err((code, _)) => code,
    };
    assert_eq!(code(&run.run_id, 0).await, ErrorCode::Precondition);
    run.results[0].status = CheckStatus::Passed;
    run.results[0].dropped_bytes = 7;
    let run = interrupted(run);
    inner.ws.store.finish_run(&run).await.unwrap();
    assert_eq!(code(&run.run_id, 1).await, ErrorCode::Precondition);
    assert_eq!(code(&run.run_id, 2).await, ErrorCode::Invalid);
    assert_eq!(
        code(&CheckRunId("../x".into()), 0).await,
        ErrorCode::Invalid
    );
    assert_eq!(code(&CheckRunId(id(9)), 0).await, ErrorCode::UnknownTarget);
    // Lost, replaced by a link, and there.
    assert_eq!(code(&run.run_id, 0).await, ErrorCode::Precondition);
    let log = logs_dir(inner).unwrap().join(&run.run_id.0).join("0.log");
    fs::create_dir_all(log.parent().unwrap()).unwrap();
    let outside = temp.path().join("outside");
    fs::write(&outside, "not a log").unwrap();
    symlink(&outside, &log).unwrap();
    assert_eq!(code(&run.run_id, 0).await, ErrorCode::Precondition);
    fs::remove_file(&log).unwrap();
    fs::write(&log, "the log").unwrap();
    let Ok(Output::Stored { mut log, result }) = output(inner, &run.run_id, 0).await else {
        panic!("a stored log");
    };
    // Open, it outlives pruning.
    remove(&logs_dir(inner).unwrap(), OsStr::new(&run.run_id.0)).unwrap();
    let mut text = String::new();
    log.read_to_string(&mut text).unwrap();
    assert_eq!((text.as_str(), result.dropped_bytes), ("the log", 7));
    stop(daemon).await;
}

fn id(n: u32) -> String {
    format!("run_{n:016x}")
}

#[test]
fn the_sweep_removes_only_unknown_runs_and_follows_no_link() {
    let temp = tempfile::tempdir().unwrap();
    let base = temp.path().join("checks");
    let nothing = HashSet::new();
    sweep(&base, &nothing).unwrap();
    let outside = temp.path().join("outside");
    fs::create_dir(&outside).unwrap();
    fs::write(outside.join("0.log"), "keep").unwrap();
    for name in [&id(1), &id(2), "notes", "run_1"] {
        fs::create_dir_all(base.join(name)).unwrap();
        fs::write(base.join(name).join("0.log"), "log").unwrap();
    }
    symlink(&outside, base.join(id(1)).join("link")).unwrap();
    symlink(&outside, base.join(id(3))).unwrap();
    sweep(&base, &HashSet::from([CheckRunId(id(2))])).unwrap();
    let mut left: Vec<_> = fs::read_dir(&base)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    left.sort();
    assert_eq!(left, ["notes".to_owned(), id(2), "run_1".to_owned()]);
    assert_eq!(fs::read(outside.join("0.log")).unwrap(), b"keep");

    remove(&base, OsStr::new("..")).unwrap();
    remove(&base, OsStr::new(&id(9))).unwrap();
    assert!(outside.exists());

    // `checks` itself is a link: nothing behind it is touched.
    let linked = temp.path().join("linked");
    symlink(&base, &linked).unwrap();
    assert!(sweep(&linked, &nothing).is_err());
    assert!(remove(&linked, OsStr::new(&id(2))).is_err());
    assert!(base.join(id(2)).exists());
}

fn run(statuses: &[CheckStatus]) -> CheckRunSummary {
    CheckRunSummary {
        run_id: CheckRunId(id(1)),
        seq: 1,
        workspace_id: WorkspaceId("ws_0000000000000001".into()),
        worktree_id: WorktreeId("wt_0000000000000001".into()),
        thread_id: None,
        trigger: CheckTrigger::Manual,
        state: CheckRunState::Running { position: 0 },
        results: statuses
            .iter()
            .map(|status| CheckResult {
                name: "check".into(),
                status: status.clone(),
                duration_ms: None,
                output_bytes: 0,
                dropped_bytes: 0,
                log_error: false,
            })
            .collect(),
        complete: true,
        config_sha256: "0".repeat(64),
        slot: Some(0),
        changed_during_run: None,
        cleanup: None,
        queued_at_ms: 1,
        started_at_ms: Some(1),
        finished_at_ms: None,
    }
}

/// A check that a stop kept from starting isn't an error of its run.
#[tokio::test]
async fn a_run_whose_next_check_meets_a_stop_is_interrupted() {
    let temp = tempfile::tempdir_in("/tmp").unwrap();
    let (daemon, _, _) = project(temp.path()).await;
    let inner = &daemon.inner;
    let mut run = run(&[CheckStatus::Passed, CheckStatus::Pending]);
    let open = Open {
        run: run.clone(),
        cancelled: false,
        stopped: false,
    };
    inner.ws.checks.book().open.insert(run.run_id.clone(), open);
    run.state = CheckRunState::Finished {
        outcome: RunOutcome::Error {
            message: "couldn't start".into(),
        },
    };
    assert_eq!(super::sink::honest(inner, run.clone()).state, run.state);
    inner.request_stop(true);
    let owner = ProcessOwner::CheckRun {
        worktree: run.worktree_id.clone(),
        run: run.run_id.clone(),
        slot: 0,
    };
    let recorder = super::sink::Recorder::new(inner);
    assert!(recorder.intent(&owner).await.is_err());
    let interrupted = CheckRunState::Finished {
        outcome: RunOutcome::Interrupted,
    };
    assert_eq!(super::sink::honest(inner, run).state, interrupted);
    stop(daemon).await;
}

#[test]
fn live_output_is_one_checks_bounded_and_closed_at_its_end() {
    use CheckStatus::*;
    let live = Live::default();
    let first = run(&[Running, Pending]);
    live.follow(&first);
    live.push(&first.run_id, 0, b"before anybody follows");
    let mut output = live.subscribe(&first.run_id, 0).expect("it runs");
    assert!(live.subscribe(&first.run_id, 1).is_none());
    live.push(&first.run_id, 0, &vec![b'x'; STREAM_FRAME_BYTES + 1]);
    live.push(&first.run_id, 1, b"another check's");
    assert_eq!(output.try_recv().unwrap().len(), STREAM_FRAME_BYTES);
    assert_eq!(output.try_recv().unwrap().len(), 1);
    assert_eq!(output.try_recv(), Err(TryRecvError::Empty));

    live.push(&first.run_id, 0, b"last");
    live.follow(&run(&[Passed, Running]));
    // What was sent is still delivered, then the stream ends.
    assert_eq!(&output.try_recv().unwrap()[..], b"last");
    assert_eq!(output.try_recv(), Err(TryRecvError::Closed));

    let mut slow = live.subscribe(&first.run_id, 1).expect("it runs");
    for _ in 0..=MAX_STREAM_QUEUE_BYTES / STREAM_FRAME_BYTES {
        live.push(&first.run_id, 1, &[0; STREAM_FRAME_BYTES]);
    }
    assert!(matches!(slow.try_recv(), Err(TryRecvError::Lagged(_))));

    live.follow(&interrupted(run(&[Passed, Running])));
    assert!(live.subscribe(&first.run_id, 1).is_none());
}

#[test]
fn an_interrupted_run_claims_no_result_it_didnt_have() {
    use CheckStatus::*;
    let run = interrupted(run(&[Passed, Running, Pending]));
    let statuses: Vec<_> = run
        .results
        .into_iter()
        .map(|result| result.status)
        .collect();
    assert_eq!(statuses, [Passed, Cancelled, Skipped]);
    assert_eq!(
        run.state,
        CheckRunState::Finished {
            outcome: RunOutcome::Interrupted
        }
    );
    assert!(run.finished_at_ms.is_some());
}
