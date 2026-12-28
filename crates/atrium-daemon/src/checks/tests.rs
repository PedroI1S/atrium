//! What a socket can't reach: the files of the logs, the output that M2S1-07b
//! streams, and a daemon that is kept from answering.
use std::collections::HashSet;
use std::ffi::OsStr;
use std::fs;
use std::io::Read;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::Path;
use std::time::Instant;

use atrium_checks::{RunSink, StartDecision};
use atrium_host::lifecycle::Paths;
use atrium_host::supervise::{CancelToken, ProcessOwner, ProcessRecorder};
use atrium_protocol::limits::{MAX_STREAM_QUEUE_BYTES, STREAM_FRAME_BYTES};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::UnixStream;
use tokio::sync::broadcast::error::TryRecvError;

use super::logs::{Live, Output, remove, sweep};
use super::*;
use crate::conn::Conn;
use crate::{Daemon, Options};

pub(crate) mod gates;
mod starts;
use gates::{Gates, Started};

/// How long a test waits for something that should happen at once, on a machine
/// that may be busy. As in `tests/common`.
pub(crate) const SOON: Duration = Duration::from_secs(60);

/// The same for a daemon that stops. One that waits for work that never ends
/// takes a minute (`workspaces::stop_all`), so this has to stay well below.
pub(crate) const STOPS: Duration = Duration::from_secs(30);

#[track_caller]
pub(crate) fn until(mut check: impl AsyncFnMut() -> bool) -> impl Future<Output = ()> {
    let asked = std::panic::Location::caller();
    async move {
        let held = tokio::time::timeout(SOON, async {
            while !check().await {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        });
        assert!(held.await.is_ok(), "still not so: {asked}");
    }
}

/// Checks get the daemon's `HOME`, so a test that runs one goes again in a
/// child with a temporary one (as `isolated` of the socket tests does). False
/// in the parent, once the child passed.
pub(crate) async fn isolated(test: &str) -> bool {
    const CHILD: &str = "ATRIUM_TEST_ISOLATED";
    if std::env::var_os(CHILD).is_some() {
        return true;
    }
    let home = tempfile::tempdir_in("/tmp").unwrap();
    let output = tokio::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", test, "--nocapture"])
        .env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap())
        .env("HOME", home.path())
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env(CHILD, "1")
        .kill_on_drop(true)
        .output();
    let output = tokio::time::timeout(SOON * 6, output).await;
    let output = output.expect("the isolated test ends").unwrap();
    let shown = |bytes: &[u8]| String::from_utf8_lossy(bytes).into_owned();
    let stdout = shown(&output.stdout);
    assert!(
        output.status.success() && stdout.contains("1 passed"),
        "{stdout}\n{}",
        shown(&output.stderr)
    );
    false
}

/// A daemon with gates in its stores and a scripted agent, and a repository
/// whose `atrium.toml` is trusted. Only for an isolated test.
pub(crate) struct Bench {
    pub(crate) daemon: Daemon,
    pub(crate) gates: Arc<Gates>,
    pub(crate) agents: tokio::sync::mpsc::UnboundedReceiver<Started>,
    pub(crate) main: WorktreeSummary,
    pub(crate) linked: WorktreeSummary,
    temp: tempfile::TempDir,
}

impl Bench {
    /// `@` in `toml` is a folder for what the checks leave.
    pub(crate) async fn new(toml: &str) -> Self {
        assert!(std::env::var_os("ATRIUM_TEST_ISOLATED").is_some());
        let temp = tempfile::tempdir_in("/tmp").unwrap();
        let (mut gates, mut agents) = (None, None);
        let (daemon, main, linked) = project_with(temp.path(), |options| {
            gates = Some(Gates::install(options));
            agents = Some(gates::Agent::install(options));
        })
        .await;
        let bench = Self {
            daemon,
            gates: gates.unwrap(),
            agents: agents.unwrap(),
            main,
            linked,
            temp,
        };
        let toml = toml.replace('@', bench.temp.path().to_str().unwrap());
        fs::write(Path::new(&bench.main.path).join("atrium.toml"), &toml).unwrap();
        let trust = DaemonCommand::TrustConfig {
            workspace_id: bench.main.workspace_id.clone(),
            root_id: bench.main.root_id.clone(),
            sha256: atrium_checks::sha256_hex(toml.as_bytes()),
        };
        workspaces::command(bench.inner(), trust).await.unwrap();
        bench
    }

    pub(crate) fn inner(&self) -> &Arc<Inner> {
        &self.daemon.inner
    }

    fn file(&self, name: &str) -> PathBuf {
        self.temp.path().join(name)
    }

    fn open(&self, name: &str) {
        fs::write(self.file(name), "").unwrap();
    }

    fn lines(&self, name: &str) -> usize {
        let text = fs::read_to_string(self.file(name)).unwrap_or_default();
        text.lines().count()
    }

    /// `RunChecks` of every check in the main checkout.
    fn ask(&self) -> tokio::task::JoinHandle<Result<CheckRunSummary, Failure>> {
        let inner = self.inner().clone();
        let run = DaemonCommand::RunChecks {
            worktree_id: self.main.worktree_id.clone(),
            checks: None,
            thread_id: None,
        };
        tokio::spawn(async move {
            let run = command(&inner, run).await?;
            Ok(serde_json::from_value(run).unwrap())
        })
    }

    async fn run(&self) -> CheckRunSummary {
        self.ask().await.unwrap().unwrap()
    }

    async fn runs(&self) -> Vec<CheckRunSummary> {
        let store = &self.inner().ws.store;
        store.runs(&self.main.worktree_id).await.unwrap()
    }

    /// The run once the store has it as `check` wants.
    async fn when(
        &self,
        run: &CheckRunId,
        check: impl Fn(&CheckRunSummary) -> bool,
    ) -> CheckRunSummary {
        let mut found = None;
        until(async || {
            let runs = self.runs().await.into_iter();
            found = runs.into_iter().find(|r| r.run_id == *run && check(r));
            found.is_some()
        })
        .await;
        found.unwrap()
    }

    async fn ended(&self, run: &CheckRunId) -> (RunOutcome, CheckRunSummary) {
        let ended = |run: &CheckRunSummary| match &run.state {
            CheckRunState::Finished { outcome } => Some(outcome.clone()),
            _ => None,
        };
        let run = self.when(run, |run| ended(run).is_some()).await;
        (ended(&run).unwrap(), run)
    }

    pub(crate) async fn settings(&self, change: impl FnOnce(&mut WorkspaceSettings)) {
        let mut settings = WorkspaceSettings::default();
        change(&mut settings);
        let update = DaemonCommand::UpdateWorkspace {
            workspace_id: self.main.workspace_id.clone(),
            name: None,
            settings: Some(settings),
        };
        workspaces::command(self.inner(), update).await.unwrap();
    }

    /// `StartThread` with the scripted agent.
    pub(crate) fn start(
        &self,
        tree: &WorktreeSummary,
    ) -> tokio::task::JoinHandle<Result<ThreadSummary, Failure>> {
        use atrium_protocol::wire::LocationRequest;
        let inner = self.inner().clone();
        let agent = native(atrium_protocol::policy::Preset::Normal);
        let location = LocationRequest::Existing {
            worktree_id: tree.worktree_id.clone(),
        };
        tokio::spawn(async move {
            let started = crate::sessions::start_in(&inner, agent, None, location).await?;
            Ok(serde_json::from_value(started).unwrap())
        })
    }

    pub(crate) async fn agent(&mut self) -> Started {
        let started = tokio::time::timeout(SOON, self.agents.recv()).await;
        started.expect("an agent starts").unwrap()
    }
}

/// The scripted agent of a `Bench`.
pub(crate) fn native(
    preset: atrium_protocol::policy::Preset,
) -> atrium_protocol::wire::AgentLaunch {
    atrium_protocol::wire::AgentLaunch::Native {
        provider: atrium_protocol::agent::Provider::Claude,
        model: None,
        effort: None,
        preset,
    }
}

/// The shell command of a check that runs until `name` is there. It ends with
/// the test's folder too.
fn waits(name: &str) -> String {
    format!("while test -d @ && ! test -e @/{name}; do sleep 0.02; done")
}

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
    tokio::time::timeout(STOPS, daemon.stopped()).await.unwrap();
}

pub(crate) async fn send(stream: &mut UnixStream, message: Value) {
    let payload = serde_json::to_vec(&message).unwrap();
    let length = payload.len() as u32 + 1;
    stream.write_all(&length.to_be_bytes()).await.unwrap();
    stream.write_all(&[0]).await.unwrap();
    stream.write_all(&payload).await.unwrap();
}

pub(crate) async fn receive(stream: &mut UnixStream) -> ServerMessage {
    tokio::time::timeout(SOON, async {
        let length = stream.read_u32().await.unwrap() as usize;
        let mut frame = vec![0; length];
        stream.read_exact(&mut frame).await.unwrap();
        serde_json::from_slice(&frame[1..]).unwrap()
    })
    .await
    .unwrap()
}

pub(crate) async fn connect(inner: &Inner) -> UnixStream {
    use atrium_protocol::wire::{ClientMessage, ClientRole};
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
    client
}

/// `DeadlineExceeded` means that nothing was started, and nothing starts
/// afterwards either.
#[tokio::test]
async fn past_its_deadline_a_command_starts_nothing() {
    use atrium_protocol::wire::{AgentLaunch, ClientMessage, CommandResult};
    let temp = tempfile::tempdir_in("/tmp").unwrap();
    let (daemon, main, _) = project(temp.path()).await;
    let inner = &daemon.inner;
    let mut client = connect(inner).await;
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

/// What only asks, or would start something, has nothing to wait for once the
/// daemon stops. `Edit` is busy for as long as they would wait.
#[tokio::test]
async fn a_stop_ends_the_waits_for_the_edit() {
    use atrium_protocol::agent::ToolKind;
    use atrium_protocol::policy::{RuleDecision, RuleDraft, RuleMatcher, RuleScope};
    use atrium_protocol::wire::ClientRole;
    let temp = tempfile::tempdir_in("/tmp").unwrap();
    let (daemon, main, _) = project(temp.path()).await;
    let inner = &daemon.inner.clone();
    // For the store its check runs, and it has no channel.
    let mut run = run(&[CheckStatus::Running]);
    run.workspace_id = main.workspace_id.clone();
    run.worktree_id = main.worktree_id.clone();
    inner.ws.store.insert_run(&stored(&run)).await.unwrap();
    // For the runner it hasn't started.
    run.state = CheckRunState::Queued;
    opened(inner, &run, folder(inner, &main).await);
    let sink = super::sink::Sink(Arc::downgrade(inner));
    let conn = Arc::new(Conn::with_limit(1, ClientRole::Dev, 1024));
    let rule = DaemonCommand::CreateRule {
        rule: RuleDraft {
            scope: RuleScope::Workspace {
                workspace_id: main.workspace_id.clone(),
            },
            tool_kind: ToolKind::Execute,
            tool_name: None,
            matcher: RuleMatcher::CommandPrefix {
                argv: vec!["git".into()],
            },
            path_scope: None,
            decision: RuleDecision::Deny,
        },
    };
    let edit = inner.ws.edit(inner).await.unwrap();
    let mut asked = std::pin::pin!(async {
        tokio::join!(
            sink.may_start(&run.run_id, &main.worktree_id, 0, ""),
            crate::commands::run(inner, &conn, rule),
            output(inner, &run.run_id, 0),
        )
    });
    // The sink looks at the folder first. After as many looks from here its
    // own is over too.
    let looks = async {
        for _ in 0..10 {
            folder(inner, &main).await;
        }
    };
    tokio::select! {
        answers = &mut asked => panic!("bypassed Edit: {:?}", (answers.0, answers.1)),
        () = looks => {}
    }
    let stopped = Instant::now();
    daemon.stop(true);
    let (start, rule, output) = asked.await;
    assert!(stopped.elapsed() < atrium_protocol::limits::COMMAND_DEADLINE / 2);
    assert_eq!(start, StartDecision::Hold);
    assert_eq!(rule.unwrap_err().0, ErrorCode::Busy);
    assert_eq!(output.err().unwrap().0, ErrorCode::Busy);
    drop(edit);
    inner.ws.checks.book().open.clear();
    stop(daemon).await;
}

/// `run` as the store takes it, with a configuration that nobody looks at.
fn stored(run: &CheckRunSummary) -> RunRecord {
    RunRecord {
        config: RunConfig {
            sha256: "0".repeat(64),
            checks: vec![],
            prepare: None,
            env: vec![],
            fail_fast: false,
        },
        selected: vec![],
        summary: run.clone(),
    }
}

fn by(until: Instant) -> Decision {
    Decision::new(until)
}

async fn folder(inner: &Inner, tree: &WorktreeSummary) -> Folder {
    let registered = Registered::load(inner, &tree.worktree_id).await.unwrap();
    let soon = Instant::now() + SOON;
    registered
        .look(&CancelToken::default(), soon)
        .await
        .unwrap()
}

/// [`logs::output`] for a client that waits long enough.
async fn output(inner: &Arc<Inner>, run: &CheckRunId, position: u32) -> Result<Output, Failure> {
    logs::output(inner, run, position, Instant::now() + SOON).await
}

/// `run` as an accepted one, which the runner doesn't know.
fn opened(inner: &Inner, run: &CheckRunSummary, folder: Folder) {
    let open = Open {
        run: run.clone(),
        folder,
        task: None,
        cancelled: false,
        superseded_by: None,
        cut: false,
    };
    inner.ws.checks.book().open.insert(run.run_id.clone(), open);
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
    let tree = &main.worktree_id;
    let state = |state| inner.hub().ws.trees.get_mut(tree).unwrap().state = state;
    // After a pause it is asked again for a run that has started, too.
    for at in [
        CheckRunState::Queued,
        CheckRunState::Running { position: 0 },
    ] {
        let ask = async |tree: &WorktreeId, sha256: &str| {
            let mut run = run(&[CheckStatus::Pending]);
            run.state = at.clone();
            run.worktree_id = tree.clone();
            run.config_sha256 = sha256.into();
            let folder = folder(inner, &main).await;
            opened(inner, &run, folder);
            sink.may_start(&run.run_id, tree, 0, sha256).await
        };
        assert_eq!(ask(tree, &sha256).await, StartDecision::Start);
        let other = ask(tree, &"0".repeat(64)).await;
        assert!(matches!(other, StartDecision::Reject { .. }), "{other:?}");
        let gone = ask(&WorktreeId("wt_gone".into()), &sha256).await;
        assert!(matches!(gone, StartDecision::Reject { .. }), "{gone:?}");
        free.store(0, Ordering::Relaxed);
        assert_eq!(ask(tree, &sha256).await, StartDecision::Hold);
        free.store(u64::MAX, Ordering::Relaxed);
        state(WorktreeState::Creating);
        let unready = ask(tree, &sha256).await;
        assert!(matches!(unready, StartDecision::Reject { .. }));
        state(WorktreeState::Ready);
    }
    state(WorktreeState::Creating);
    let refused = enqueue(inner, tree, None, None, CheckTrigger::Manual, &by(soon)).await;
    assert_eq!(refused.unwrap_err().0, ErrorCode::Busy);
    state(WorktreeState::Missing);
    let refused = enqueue(inner, tree, None, None, CheckTrigger::Manual, &by(soon)).await;
    assert_eq!(refused.unwrap_err().0, ErrorCode::Precondition);
    state(WorktreeState::Ready);
    inner.ws.checks.book().open.clear();

    let late = by(Instant::now());
    let late = enqueue(inner, tree, None, None, CheckTrigger::Manual, &late).await;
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
    inner.ws.store.insert_run(&stored(&run)).await.unwrap();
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
    let mode = |path: &Path, mode| {
        fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
    };
    let runs = log.parent().unwrap();
    fs::create_dir_all(runs).unwrap();
    mode(runs, 0o700);
    mode(runs.parent().unwrap(), 0o700);
    let outside = temp.path().join("outside");
    fs::create_dir(&outside).unwrap();
    mode(&outside, 0o700);
    fs::write(outside.join("0.log"), "not a log").unwrap();
    mode(&outside.join("0.log"), 0o600);
    symlink(outside.join("0.log"), &log).unwrap();
    assert_eq!(code(&run.run_id, 0).await, ErrorCode::Precondition);
    // The same file under its own name, and a folder that leads to it.
    fs::remove_file(&log).unwrap();
    fs::hard_link(outside.join("0.log"), &log).unwrap();
    assert_eq!(code(&run.run_id, 0).await, ErrorCode::Precondition);
    fs::remove_file(&log).unwrap();
    fs::remove_dir(runs).unwrap();
    symlink(&outside, runs).unwrap();
    assert_eq!(code(&run.run_id, 0).await, ErrorCode::Precondition);
    fs::remove_file(runs).unwrap();
    fs::create_dir(runs).unwrap();
    mode(runs, 0o700);
    // What others could have written.
    fs::write(&log, "the log").unwrap();
    mode(&log, 0o644);
    assert_eq!(code(&run.run_id, 0).await, ErrorCode::Precondition);
    mode(&log, 0o600);
    mode(runs, 0o770);
    assert_eq!(code(&run.run_id, 0).await, ErrorCode::Precondition);
    mode(runs, 0o700);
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
    let (daemon, main, _) = project(temp.path()).await;
    let inner = &daemon.inner;
    let mut run = run(&[CheckStatus::Passed, CheckStatus::Pending]);
    opened(inner, &run, folder(inner, &main).await);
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

/// `DeadlineExceeded` also holds for a command that the store kept waiting
/// after it had stored something, and for one that was told so a moment
/// before it got to act.
#[tokio::test]
async fn a_run_that_was_stored_too_late_never_starts() {
    if !isolated("checks::tests::a_run_that_was_stored_too_late_never_starts").await {
        return;
    }
    let bench = Bench::new("[checks]\nran = 'echo >> @/ran'").await;
    let stored = bench.gates.after("insert_run");
    let late = bench.ask();
    stored.reached().await;
    // One that acts in time has its own answer, however late it comes.
    let (acted, go) = (Arc::new(Notify::new()), Arc::new(Notify::new()));
    let acting = tokio::spawn({
        let (inner, acted, go) = (bench.inner().clone(), acted.clone(), go.clone());
        async move {
            run_decided(&inner, move |inner, decision| async move {
                decision.act(&inner)?;
                acted.notify_one();
                go.notified().await;
                Ok(json!("acted"))
            })
            .await
        }
    });
    acted.notified().await;
    let refused = tokio::time::timeout(SOON, late).await.unwrap().unwrap();
    assert_eq!(refused.unwrap_err().0, ErrorCode::DeadlineExceeded);
    // Past the other's deadline too: it began before the answer above.
    tokio::time::sleep_until((Instant::now() + COMMAND_DEADLINE / 8).into()).await;
    assert!(!acting.is_finished());
    go.notify_one();
    assert_eq!(acting.await.unwrap().unwrap(), json!("acted"));

    bench.gates.clear("insert_run");
    drop(stored);
    // With one slot, the run that comes after it shows that it had its turn.
    let next = bench.run().await;
    assert_eq!(bench.ended(&next.run_id).await.0, RunOutcome::Passed);
    let runs = bench.runs().await;
    assert_eq!(runs.len(), 2);
    let (outcome, run) = bench.ended(&runs[1].run_id).await;
    assert_eq!(outcome, RunOutcome::Interrupted);
    assert_eq!(run.results[0].status, CheckStatus::Skipped);
    assert_eq!(bench.lines("ran"), 1);
    stop(bench.daemon).await;
}

/// S13: a process whose record the store doesn't take is still ended by the
/// user's cancel, by the daemon's stop, and by itself after a while.
#[tokio::test]
async fn a_check_the_store_doesnt_confirm_can_be_ended() {
    if !isolated("checks::tests::a_check_the_store_doesnt_confirm_can_be_ended").await {
        return;
    }
    let toml = format!(
        "[checks]\nslow = 'echo $$ > @/part; mv @/part @/pid; {}'\nlast = 'echo >> @/last'",
        waits("never")
    );
    let bench = Bench::new(&toml).await;
    let alive = |pid| atrium_host::supervise::identify(pid).unwrap().is_some();
    let started = async || {
        let run = bench.run().await;
        until(async || bench.file("pid").exists()).await;
        let pid = fs::read_to_string(bench.file("pid")).unwrap();
        fs::remove_file(bench.file("pid")).unwrap();
        let pid: u32 = pid.trim().parse().unwrap();
        assert!(alive(pid));
        (run.run_id, pid)
    };
    let held = bench.gates.before("confirm_check");
    let (run, pid) = started().await;
    held.reached().await;
    cancel(bench.inner(), &run).await.unwrap();
    let (outcome, run) = bench.ended(&run).await;
    assert_eq!(outcome, RunOutcome::Cancelled);
    assert_eq!(run.results[0].status, CheckStatus::Cancelled);
    assert_eq!(run.results[1].status, CheckStatus::Skipped);
    assert!(!alive(pid));

    // Nobody ends it: it doesn't wait for the store for ever.
    let (run, pid) = started().await;
    let (outcome, _) = bench.ended(&run).await;
    assert!(matches!(outcome, RunOutcome::Error { .. }), "{outcome:?}");
    assert!(!alive(pid));
    assert!(bench.inner().ws.store.processes().await.unwrap().is_empty());

    let (run, pid) = started().await;
    let store = bench.inner().options.paths.store.clone();
    let temp = bench.temp;
    stop(bench.daemon).await;
    assert!(!alive(pid), "the check outlived its daemon");
    let store = atrium_core::store::SqliteStore::open(&store, Default::default());
    let rows = atrium_core::Store::workspaces(&store.await.unwrap());
    let runs = rows.runs(&bench.main.worktree_id).await.unwrap();
    assert_eq!(runs[0].run_id, run);
    assert_eq!(runs[0].results[0].status, CheckStatus::Cancelled);
    let interrupted = RunOutcome::Interrupted;
    let interrupted = CheckRunState::Finished {
        outcome: interrupted,
    };
    assert_eq!(runs[0].state, interrupted);
    assert!(rows.processes().await.unwrap().is_empty());
    assert!(!temp.path().join("last").exists());
}

/// S13: the process of a check can become another program: a shell replaces
/// itself with its last command, and macOS's `/bin/sh` with another shell. The
/// next daemon kills only what the row names, so the row must follow.
#[tokio::test]
async fn the_row_of_a_check_names_the_program_it_runs_now() {
    use atrium_host::supervise::{identify, kill_recorded};
    if !isolated("checks::tests::the_row_of_a_check_names_the_program_it_runs_now").await {
        return;
    }
    let toml = format!(
        "[checks]\nslow = 'echo $$ > @/part; mv @/part @/pid; {}; exec sleep 600'",
        waits("go")
    );
    let bench = Bench::new(&toml).await;
    let run = bench.run().await.run_id;
    until(async || bench.file("pid").exists()).await;
    let pid = fs::read_to_string(bench.file("pid")).unwrap();
    let pid = pid.trim().parse().unwrap();
    let store = &bench.inner().ws.store;
    let row = async || store.processes().await.unwrap().remove(0).identity;
    until(async || row().await == identify(pid).unwrap()).await;
    let shell = row().await.unwrap();
    bench.open("go");
    until(async || {
        let now = identify(pid).unwrap().unwrap();
        now.executable != shell.executable && row().await == Some(now)
    })
    .await;
    // What recovery does with the row. The one of the shell would not do.
    let now = row().await.unwrap();
    assert_eq!((now.pid, now.start_time), (shell.pid, shell.start_time));
    let killed = tokio::task::spawn_blocking(move || (kill_recorded(&shell), kill_recorded(&now)));
    assert_eq!(
        killed.await.unwrap(),
        (Cleanup::Unverified, Cleanup::Verified)
    );
    assert_eq!(bench.ended(&run).await.0, RunOutcome::Failed);
    assert!(store.processes().await.unwrap().is_empty());
    stop(bench.daemon).await;
}

/// S14: while the end of a run can't be stored, its row counts as running, so
/// no other run starts, and the queue's limit holds for what waits.
#[tokio::test]
async fn ends_that_cant_be_stored_hold_every_start() {
    if !isolated("checks::tests::ends_that_cant_be_stored_hold_every_start").await {
        return;
    }
    let mut bench =
        Bench::new("[checks]\nran = 'echo >> @/ran'\n[checks.policy]\nrun_after = \"turn\"").await;
    let automatic = async |bench: &Bench| {
        bench.settings(|s| s.auto_checks = true).await;
    };
    automatic(&bench).await;
    let main = bench.main.clone();
    let thread = bench.start(&main).await.unwrap().unwrap().thread_id;
    let _agent = bench.agent().await;
    bench.gates.fail("finish_run");
    bench.run().await;
    let state = &bench.inner().ws.checks;
    until(async || !state.book().ends.is_empty()).await;
    // Automatic runs replace each other, but those that ended stay stored.
    let mut accepted = 1;
    let refused = loop {
        let trigger = CheckTrigger::AfterTurn {
            thread_id: thread.clone(),
            incarnation: 1,
            turn: accepted,
        };
        let soon = by(Instant::now() + SOON);
        let tree = &main.worktree_id;
        let thread = Some(thread.clone());
        match enqueue(bench.inner(), tree, None, thread, trigger, &soon).await {
            Ok(_) => accepted += 1,
            Err(refused) => break refused,
        }
        // The end of the one it replaced has been refused.
        until(async || state.book().ends.len() >= accepted as usize - 1).await;
        // This wakes the runner, which asks under the lock that it takes next.
        automatic(&bench).await;
        assert!(accepted < 100);
    };
    assert_eq!(refused.0, ErrorCode::LimitReached);
    let open = bench.inner().ws.store.open_runs().await.unwrap();
    assert!(open.len() <= MAX_QUEUED_RUNS_PER_WORKSPACE + 1);
    assert_eq!(bench.lines("ran"), 1);

    bench.gates.clear("finish_run");
    let store = &bench.inner().ws.store;
    until(async || store.open_runs().await.unwrap().is_empty()).await;
    // The first one, and the only automatic one that nothing replaced.
    assert_eq!(bench.lines("ran"), 2);
    stop(bench.daemon).await;
}

/// S14 counts the old automatic run until its end is durable. Keep all
/// four slots occupied and hold the end so the socket sees any extra row.
#[tokio::test]
async fn a_pending_supersession_does_not_buy_an_extra_place() {
    use atrium_protocol::wire::{ClientMessage, CommandResult};
    if !isolated("checks::tests::a_pending_supersession_does_not_buy_an_extra_place").await {
        return;
    }
    let mut bench = Bench::new(&format!(
        "[checks]\na = 'echo >> @/ran; {}'\n[checks.policy]\nrun_after = \"turn\"",
        waits("go")
    ))
    .await;
    bench
        .settings(|s| {
            s.auto_checks = true;
            s.runner_slots = MAX_RUNNER_SLOTS;
        })
        .await;
    let main = bench.main.clone();
    let thread = bench.start(&main).await.unwrap().unwrap().thread_id;
    let agent = bench.agent().await;
    let store = &bench.inner().ws.store;
    for n in 0..CHECK_RUNS_KEPT_PER_WORKTREE {
        let mut old = run(&[CheckStatus::Passed]);
        old.worktree_id = main.worktree_id.clone();
        old.workspace_id = main.workspace_id.clone();
        old.run_id = CheckRunId(id(n as u32));
        old.seq = store.insert_run(&stored(&old)).await.unwrap();
        store
            .finish_run(&ended(old, RunOutcome::Passed))
            .await
            .unwrap();
    }
    for _ in 0..MAX_RUNNER_SLOTS {
        bench.run().await;
    }
    until(async || bench.lines("ran") == MAX_RUNNER_SLOTS as usize).await;
    for _ in 1..MAX_QUEUED_RUNS_PER_WORKSPACE {
        bench.run().await;
    }
    let auto = async |turn| {
        let trigger = CheckTrigger::AfterTurn {
            thread_id: thread.clone(),
            incarnation: 1,
            turn,
        };
        enqueue(
            bench.inner(),
            &main.worktree_id,
            None,
            Some(thread.clone()),
            trigger,
            &by(Instant::now() + SOON),
        )
        .await
    };
    auto(1).await.unwrap();
    let held = bench.gates.before("finish_run");
    let next = auto(2).await;
    let mut client = connect(bench.inner()).await;
    let command = DaemonCommand::ListCheckRuns {
        worktree_id: main.worktree_id.clone(),
    };
    send(
        &mut client,
        json!(ClientMessage::Command {
            request_id: 1,
            command
        }),
    )
    .await;
    let ServerMessage::Response {
        result: CommandResult::Ok { value },
        ..
    } = receive(&mut client).await
    else {
        panic!("expected a run list")
    };
    let list: CheckRunList = serde_json::from_value(value).unwrap();
    assert_eq!(list.runs.len(), 56);
    assert_eq!(next.unwrap_err().0, ErrorCode::LimitReached);
    drop(held);
    drop(agent);
    stop(bench.daemon).await;
}

/// S12: the list can show a flag later than the store has cleared it. The
/// verdict that cleared it is the one that corrects the list.
#[tokio::test]
async fn a_flag_that_was_cleared_before_it_was_shown_goes_again() {
    if !isolated("checks::tests::a_flag_that_was_cleared_before_it_was_shown_goes_again").await {
        return;
    }
    let toml = format!(
        "[checks]\nbad = '{}; test -e @/good'\n[checks.policy]\nrun_after = \"turn\"",
        waits("go")
    );
    let mut bench = Bench::new(&toml).await;
    // The first run keeps its slot until the list shows its end.
    let two = |s: &mut WorkspaceSettings| (s.auto_checks, s.runner_slots) = (true, 2);
    bench.settings(two).await;
    let main = bench.main.clone();
    let thread = bench.start(&main).await.unwrap().unwrap().thread_id;
    let mut agent = bench.agent().await;
    agent.named().await;
    agent.turn(1).await;
    let running = |run: &CheckRunSummary| run.results[0].status == CheckStatus::Running;
    until(async || bench.runs().await.first().is_some_and(running)).await;
    // The store has flagged the thread, and the list doesn't show it yet.
    let shown = bench.gates.after("thread");
    bench.open("go");
    shown.reached().await;
    let failed = bench.runs().await.remove(0);
    assert_eq!(bench.ended(&failed.run_id).await.0, RunOutcome::Failed);
    bench.open("good");
    let newer = bench.run().await.run_id;
    assert_eq!(bench.ended(&newer).await.0, RunOutcome::Passed);
    let inner = bench.inner();
    until(async || !inner.ws.checks.book().open.contains_key(&newer)).await;
    bench.gates.clear("thread");
    drop(shown);
    // The late one is done once this one has its turn.
    drop(inner.refresh.lock().await);
    let flag = || inner.hub().thread(&thread).unwrap().checks_failed.clone();
    until(async || flag().is_none()).await;
    let stored = inner.store.thread(&thread).await.unwrap().unwrap();
    assert_eq!(stored.checks_failed, None);
    drop(agent);
    stop(bench.daemon).await;
}

#[tokio::test]
async fn a_log_lookup_waits_without_edit_and_only_until_its_deadline() {
    if !isolated("checks::tests::a_log_lookup_waits_without_edit_and_only_until_its_deadline").await
    {
        return;
    }
    let bench = Bench::new("[checks]\na = 'true'").await;
    let inner = bench.inner();
    // One tree, so the second read is necessarily the recheck after Edit.
    inner.hub().ws.trees.remove(&bench.linked.worktree_id);
    let mut run = run(&[CheckStatus::Running]);
    run.workspace_id = bench.main.workspace_id.clone();
    run.worktree_id = bench.main.worktree_id.clone();
    inner.ws.store.insert_run(&stored(&run)).await.unwrap();
    let first = bench.gates.after("runs");
    let lookup = tokio::spawn({
        let inner = inner.clone();
        let id = run.run_id.clone();
        async move { output(&inner, &id, 0).await }
    });
    first.reached().await;
    let second = bench.gates.before("runs");
    drop(first);
    second.reached().await;
    let available = {
        let mut edit = std::pin::pin!(inner.ws.edit(inner));
        std::future::poll_fn(|cx| std::task::Poll::Ready(edit.as_mut().poll(cx).is_ready())).await
    };
    assert!(available, "lookup kept Edit while waiting for the store");
    drop(second);
    assert_eq!(
        lookup.await.unwrap().err().unwrap().0,
        ErrorCode::Precondition
    );
    let held = bench.gates.before("runs");
    let expired = logs::output(inner, &run.run_id, 0, Instant::now());
    let refused = tokio::select! {
        result = expired => result.err().unwrap(),
        () = held.reached() => panic!("started a read past the deadline"),
    };
    assert_eq!(refused.0, ErrorCode::DeadlineExceeded);
    drop(held);
    stop(bench.daemon).await;
}

/// S15: a check's output is live until its result is stored, and can be
/// followed from its start: no moment shows neither.
#[tokio::test]
async fn output_is_live_exactly_while_the_store_says_running() {
    if !isolated("checks::tests::output_is_live_exactly_while_the_store_says_running").await {
        return;
    }
    let bench = Bench::new(&format!("[checks]\na = '{}; echo out'", waits("go"))).await;
    let inner = bench.inner();
    let running = |run: &CheckRunSummary| run.results[0].status == CheckStatus::Running;
    // The first update says that the run started, the second that the check
    // did. Look between the second's row and its channel.
    let start = bench.gates.before("update_run");
    let run = bench.run().await.run_id;
    start.reached().await;
    let early = output(inner, &run, 0).await;
    assert_eq!(early.err().unwrap().0, ErrorCode::Precondition);
    let stored = bench.gates.after("update_run");
    drop(start);
    stored.reached().await;
    if !running(&bench.runs().await[0]) {
        // That was the first update.
        let second = bench.gates.after("update_run");
        drop(stored);
        second.reached().await;
        look_between(&bench, &run, second).await;
    } else {
        look_between(&bench, &run, stored).await;
    }
    bench.gates.clear("update_run");

    let Ok(Output::Live(mut live)) = output(inner, &run, 0).await else {
        panic!("the check is running");
    };
    let end = bench.gates.before("update_run");
    bench.open("go");
    end.reached().await;
    assert_eq!(&live.recv().await.unwrap()[..], b"out\n");
    assert_eq!(live.try_recv(), Err(TryRecvError::Empty));
    assert!(matches!(output(inner, &run, 0).await, Ok(Output::Live(_))));
    bench.gates.clear("update_run");
    drop(end);
    let closed = tokio::time::timeout(SOON, live.recv()).await.unwrap();
    assert!(closed.is_err());
    let Ok(Output::Stored { mut log, result }) = output(inner, &run, 0).await else {
        panic!("the check is done");
    };
    let mut text = String::new();
    log.read_to_string(&mut text).unwrap();
    assert_eq!(
        (text.as_str(), result.status),
        ("out\n", CheckStatus::Passed)
    );
    stop(bench.daemon).await;
}

/// The row says `Running`, and `record` hasn't opened the channel.
async fn look_between(bench: &Bench, run: &CheckRunId, stored: gates::Held) {
    assert_eq!(
        bench.runs().await[0].results[0].status,
        CheckStatus::Running
    );
    let read = bench.gates.after("runs");
    let looking = tokio::spawn({
        let (inner, run) = (bench.inner().clone(), run.clone());
        async move { output(&inner, &run, 0).await.map(|_| ()) }
    });
    read.reached().await;
    bench.gates.clear("runs");
    drop(read);
    drop(stored);
    let found = tokio::time::timeout(SOON, looking).await.unwrap().unwrap();
    assert_eq!(found, Ok(()));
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
