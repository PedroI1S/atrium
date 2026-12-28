use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use atrium_client::{Client, ClientOptions, ConnectionState, StartDaemon};
use atrium_daemon::NO_PATH_EXTRAS_ENV;
use atrium_host::lifecycle::{InstanceLock, Paths, default_paths, secure_dir, spawn_detached_wait};
use atrium_host::supervise::{ProcessIdentity, identify, kill_recorded};
use atrium_protocol::PROTOCOL_VERSION;
use atrium_protocol::wire::{ClientMessage, ClientRole, FrameKind, ServerMessage};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::UnixListener;
use tokio::sync::Notify;
use tokio::time::timeout;

fn temp_home(prefix: &str) -> tempfile::TempDir {
    let dir = tempfile::Builder::new()
        .prefix(prefix)
        .tempdir()
        .expect("tempdir");
    std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700)).expect("chmod");
    dir
}

fn paths_for(root: &Path) -> Paths {
    Paths {
        runtime_dir: root.to_path_buf(),
        data_dir: root.to_path_buf(),
        socket: root.join("daemon.sock"),
        lock: root.join("daemon.lock"),
        store: root.join("atrium.db"),
        snapshots_dir: root.join("snapshots"),
        logs_dir: root.join("logs"),
        app_identity: root.join("app-identity.json"),
    }
}

/// How long a test waits for something that is bound to happen, on a machine
/// that may be busy.
const SOON: Duration = Duration::from_secs(60);

/// What every `atriumd` here gets. It then doesn't ask the login shell for
/// `PATH`, which alone may take 2 s, and one that should have refused and
/// didn't finds no provider to run.
const DAEMON_ENV: [(&str, &str); 2] = [(NO_PATH_EXTRAS_ENV, "1"), ("PATH", "/usr/bin:/bin")];

/// Runs an `atriumd` that has to refuse. One that is still there after `SOON`
/// is killed.
fn run_atriumd(home: &Path) -> std::process::Output {
    let mut child = Command::new(env!("CARGO_BIN_EXE_atriumd"))
        .env("ATRIUM_HOME", home)
        .env("HOME", home)
        .envs(DAEMON_ENV)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("run atriumd");
    let end = Instant::now() + SOON;
    while child.try_wait().expect("wait for atriumd").is_none() {
        if Instant::now() >= end {
            let _ = child.kill();
            let output = child.wait_with_output().expect("reap atriumd");
            panic!("atriumd didn't refuse, it kept running: {output:?}");
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    child.wait_with_output().expect("atriumd's output")
}

/// Whether `process` is the daemon of `paths`, a home that only one test has:
/// it wrote its own identity into the lock file, or it listens on the socket.
fn is_daemon_of(paths: &Paths, process: &ProcessIdentity) -> bool {
    let holds_lock = std::fs::read(&paths.lock)
        .ok()
        .and_then(|lock| serde_json::from_slice::<ProcessIdentity>(&lock).ok())
        .is_some_and(|holder| holder == *process);
    // The socket names only a pid, so look again whose it is.
    holds_lock
        || (listener(&paths.socket).is_ok_and(|pid| pid == Some(process.pid))
            && matches!(identify(process.pid), Ok(Some(now)) if now == *process))
}

/// The pid of the process that listens on `socket`. Not for a thread that runs
/// async code.
fn listener(socket: &Path) -> std::io::Result<Option<u32>> {
    let peer = tokio::runtime::Builder::new_current_thread()
        .enable_io()
        .build()?
        .block_on(tokio::net::UnixStream::connect(socket))?
        .peer_cred()?;
    Ok(peer.pid().and_then(|pid| u32::try_from(pid).ok()))
}

/// The daemons that a test's start hook starts. All of them should refuse; one
/// that didn't is killed when this drops, which first waits for a hook that is
/// still running. So drop it before the lock that the daemons must meet.
///
/// Only a process that is shown to be the daemon of the test's own home is
/// killed. A pid alone shows nothing: it may be another program's by now.
#[derive(Default)]
struct Daemons(Arc<Mutex<Started>>);

#[derive(Default)]
struct Started {
    /// The test is over: the hook starts nothing more.
    over: bool,
    running: Vec<ProcessIdentity>,
}

impl Daemons {
    /// Starts `program` with `args`, and waits until it listens or ends.
    fn hook(&self, program: &'static str, args: Vec<String>, paths: &Paths) -> StartDaemon {
        let started = self.0.clone();
        let log = paths.logs_dir.join("atriumd.log");
        let paths = paths.clone();
        Arc::new(move || {
            let mut started = started.lock().unwrap_or_else(PoisonError::into_inner);
            if started.over {
                return Err(std::io::Error::other("the test is over"));
            }
            let pid = spawn_detached_wait(Path::new(program), &args, &log, &paths.socket, SOON)?;
            // It didn't refuse, or not yet: a slow one may still be `env`. So
            // look until it is the daemon of this home, or has ended. If it is
            // neither for so long, it is left alone.
            let end = Instant::now() + SOON;
            loop {
                match identify(pid) {
                    Ok(None) => break,
                    Ok(Some(process)) if is_daemon_of(&paths, &process) => {
                        started.running.push(process);
                        break;
                    }
                    _ if Instant::now() >= end => break,
                    _ => std::thread::sleep(Duration::from_millis(10)),
                }
            }
            Ok(())
        })
    }

    fn hook_for(&self, home: &Path, paths: &Paths) -> StartDaemon {
        let args = [("ATRIUM_HOME", home), ("HOME", home)]
            .map(|(name, value)| format!("{name}={}", value.display()))
            .into_iter()
            .chain(DAEMON_ENV.map(|(name, value)| format!("{name}={value}")))
            .chain([env!("CARGO_BIN_EXE_atriumd").to_string()])
            .collect();
        self.hook("env", args, paths)
    }
}

impl Drop for Daemons {
    fn drop(&mut self) {
        let mut started = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        started.over = true;
        for process in started.running.drain(..) {
            let _ = kill_recorded(&process);
        }
    }
}

async fn wait_for_failed(client: &Client) -> String {
    let mut rx = client.connection();
    timeout(SOON, async {
        loop {
            let state = rx.borrow_and_update().clone();
            if let ConnectionState::Failed { message } = state {
                return message;
            }
            rx.changed().await.expect("connection watch open");
        }
    })
    .await
    .expect("client reaches ConnectionState::Failed in time")
}

#[tokio::test]
async fn loose_0755_logs_dir_refusal_reaches_stderr_and_client() {
    let home = temp_home("atrium-n9-0755-");
    let paths = paths_for(home.path());
    std::fs::create_dir(&paths.logs_dir).expect("create logs dir");
    std::fs::set_permissions(&paths.logs_dir, std::fs::Permissions::from_mode(0o755))
        .expect("chmod 0755");

    let out = run_atriumd(home.path());
    assert!(
        !out.status.success(),
        "atriumd must refuse 0755 logs dir and exit non-zero"
    );
    let stderr = String::from_utf8_lossy(&out.stderr);
    let lines: Vec<&str> = stderr.lines().collect();
    assert_eq!(
        lines.len(),
        1,
        "expected one line on stderr, got: {stderr:?}"
    );
    assert!(
        stderr.contains(&paths.logs_dir.display().to_string()),
        "stderr must name the folder: {stderr}"
    );
    assert!(
        stderr.contains("0755") && stderr.contains("expected 0700"),
        "stderr must name mode and expected mode: {stderr}"
    );

    let daemons = Daemons::default();
    let client = Client::start(ClientOptions {
        socket: paths.socket.clone(),
        name: "n9-test".into(),
        role: ClientRole::Dev,
        start_daemon: Some(daemons.hook_for(home.path(), &paths)),
    });
    let message = wait_for_failed(&client).await;
    assert!(
        message.contains(&paths.logs_dir.display().to_string())
            && message.contains("0755")
            && message.contains("expected 0700"),
        "client failure must carry refusal reason, got: {message}"
    );
    client.shutdown();
}

#[tokio::test]
async fn symlinked_logs_dir_refusal_reaches_stderr_and_client() {
    let home = temp_home("atrium-n9-sym-");
    let paths = paths_for(home.path());
    let target = home.path().join("real-logs");
    secure_dir(&target).expect("create target 0700");
    std::os::unix::fs::symlink(&target, &paths.logs_dir).expect("symlink logs");

    let out = run_atriumd(home.path());
    assert!(
        !out.status.success(),
        "atriumd must refuse symlinked logs dir"
    );
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(stderr.lines().count(), 1, "one line on stderr: {stderr:?}");
    assert!(
        stderr.contains(&paths.logs_dir.display().to_string())
            && stderr.contains("symlink")
            && stderr.contains("expected"),
        "stderr must name folder, symlink, and expected: {stderr}"
    );

    let daemons = Daemons::default();
    let client = Client::start(ClientOptions {
        socket: paths.socket.clone(),
        name: "n9-sym-test".into(),
        role: ClientRole::Dev,
        start_daemon: Some(daemons.hook_for(home.path(), &paths)),
    });
    let message = wait_for_failed(&client).await;
    assert!(
        message.contains("symlink") && message.contains(&paths.logs_dir.display().to_string()),
        "client failure must carry symlink refusal, got: {message}"
    );
    client.shutdown();
}

#[tokio::test]
async fn held_instance_lock_refusal_reaches_stderr_and_client_keeps_retrying() {
    let home = temp_home("atrium-n9-lock-");
    let paths = paths_for(home.path());
    secure_dir(&paths.runtime_dir).expect("runtime dir");
    secure_dir(&paths.logs_dir).expect("logs dir");
    let lock = InstanceLock::acquire(&paths).expect("hold instance lock");

    let out = run_atriumd(home.path());
    assert!(
        !out.status.success(),
        "atriumd must refuse when lock is held"
    );
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(stderr.lines().count(), 1, "one line on stderr: {stderr:?}");
    assert!(
        stderr.contains("already running") && stderr.contains(&std::process::id().to_string()),
        "stderr must name already running and holder pid: {stderr}"
    );

    let refused = Arc::new(Notify::new());
    let refused_signal = Arc::clone(&refused);
    let daemons = Daemons::default();
    let inner = daemons.hook_for(home.path(), &paths);
    let hook: StartDaemon = Arc::new(move || {
        let res = inner();
        assert!(res.is_err(), "start_hook must see AlreadyRunning error");
        refused_signal.notify_one();
        res
    });

    let client = Client::start(ClientOptions {
        socket: paths.socket.clone(),
        name: "n9-lock-test".into(),
        role: ClientRole::Dev,
        start_daemon: Some(hook),
    });

    timeout(SOON, refused.notified())
        .await
        .expect("start_hook runs and sees refusal");

    let mut rx = client.connection();
    timeout(SOON, async {
        loop {
            let state = rx.borrow_and_update().clone();
            assert!(
                !matches!(state, ConnectionState::Failed { .. }),
                "held instance lock must not park client in Failed: {state:?}"
            );
            if matches!(state, ConnectionState::Connecting { attempt } if attempt >= 3) {
                break;
            }
            rx.changed().await.expect("connection watch open");
        }
    })
    .await
    .expect("client keeps retrying in Connecting");

    client.shutdown();
    drop(daemons);
    drop(lock);
}

#[tokio::test]
async fn held_instance_lock_connects_once_socket_appears() {
    let home = temp_home("atrium-n9-lock-race-");
    let paths = paths_for(home.path());
    secure_dir(&paths.runtime_dir).expect("runtime dir");
    secure_dir(&paths.logs_dir).expect("logs dir");
    let lock = InstanceLock::acquire(&paths).expect("hold instance lock");

    let refused = Arc::new(Notify::new());
    let refused_signal = Arc::clone(&refused);
    let daemons = Daemons::default();
    let inner = daemons.hook_for(home.path(), &paths);
    let hook: StartDaemon = Arc::new(move || {
        let res = inner();
        if res.is_err() {
            refused_signal.notify_one();
        }
        res
    });

    let client = Client::start(ClientOptions {
        socket: paths.socket.clone(),
        name: "n9-lock-race-test".into(),
        role: ClientRole::Dev,
        start_daemon: Some(hook),
    });

    // Wait for the first start attempt to fail with "another daemon is already running".
    timeout(SOON, refused.notified())
        .await
        .expect("start_hook sees refused start");

    assert!(
        !matches!(
            *client.connection().borrow(),
            ConnectionState::Failed { .. }
        ),
        "client must not park in Failed after raced start"
    );

    // The lock holder now binds the socket shortly after the refused start.
    let listener = UnixListener::bind(&paths.socket).expect("bind socket while holding lock");
    let accept_task = tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.expect("accept client");
        let len = stream.read_u32().await.expect("hello len");
        let kind = stream.read_u8().await.expect("hello kind");
        assert_eq!(kind, FrameKind::Control as u8);
        let mut buf = vec![0u8; len as usize - 1];
        stream.read_exact(&mut buf).await.expect("hello body");
        let msg: ClientMessage = serde_json::from_slice(&buf).expect("parse hello");
        assert!(matches!(msg, ClientMessage::Hello { .. }));

        let welcome = ServerMessage::Welcome {
            protocol_version: PROTOCOL_VERSION,
            daemon_version: "test".into(),
            daemon_pid: std::process::id(),
            role: ClientRole::Dev,
        };
        let payload = serde_json::to_vec(&welcome).expect("encode welcome");
        stream
            .write_u32(u32::try_from(payload.len() + 1).expect("len u32"))
            .await
            .expect("write welcome len");
        stream
            .write_u8(FrameKind::Control as u8)
            .await
            .expect("write welcome kind");
        stream
            .write_all(&payload)
            .await
            .expect("write welcome body");
        stream.flush().await.expect("flush welcome");
        // Keep stream open until client shuts down.
        let mut discard = [0u8; 16];
        let _ = stream.read(&mut discard).await;
    });

    let mut rx = client.connection();
    timeout(SOON, async {
        loop {
            let state = rx.borrow_and_update().clone();
            if let ConnectionState::Failed { message } = state {
                panic!("client unexpectedly entered Failed: {message}");
            }
            if matches!(state, ConnectionState::Connected { .. }) {
                break;
            }
            rx.changed().await.expect("connection watch open");
        }
    })
    .await
    .expect("client reaches Connected once socket appears");

    client.shutdown();
    let _ = accept_task.await;
    drop(daemons);
    drop(lock);
}

/// What an ending daemon leaves for a moment: its lock is held and its socket
/// file is there, but nobody listens. The real `atriumd` started then ends
/// because of the lock, and the client starts one again soon after.
///
/// "Soon" is counted in the client's attempts, whose waits are its own
/// (`the_start_hook_runs_again_soon_and_ever_later` in atrium-client): without
/// the sooner starts, the next one comes with attempt 21.
#[tokio::test]
async fn a_daemon_that_met_an_ending_one_is_soon_started_again() {
    let home = temp_home("atrium-ending-");
    let paths = paths_for(home.path());
    secure_dir(&paths.runtime_dir).expect("runtime dir");
    secure_dir(&paths.logs_dir).expect("logs dir");
    let lock = InstanceLock::acquire(&paths).expect("hold instance lock");
    drop(UnixListener::bind(&paths.socket).expect("bind the old socket"));

    let (started, mut starts) = tokio::sync::mpsc::unbounded_channel();
    let daemons = Daemons::default();
    let inner = daemons.hook_for(home.path(), &paths);
    let first = std::sync::Once::new();
    let connection = Arc::new(OnceLock::<tokio::sync::watch::Receiver<ConnectionState>>::new());
    let seen = connection.clone();
    // Only the first call starts a real daemon: the lock is still held then,
    // so none is left running. The client waits for the hook, so its state is
    // that of the attempt that called it. The hook may run before the test has
    // the connection, and then waits for it.
    let hook: StartDaemon = Arc::new(move || {
        let mut answer = Ok(());
        first.call_once(|| answer = inner());
        let _ = started.send(seen.wait().borrow().clone());
        answer
    });
    let client = Client::start(ClientOptions {
        socket: paths.socket.clone(),
        name: "ending-test".into(),
        role: ClientRole::Dev,
        start_daemon: Some(hook),
    });
    let _ = connection.set(client.connection());

    timeout(SOON, starts.recv())
        .await
        .expect("the hook runs")
        .expect("hook alive");
    let log = paths.logs_dir.join("atriumd.log");
    timeout(SOON, async {
        while !std::fs::read_to_string(&log).is_ok_and(|log| log.contains("already running")) {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the new daemon ends because of the lock");
    drop(lock);
    let again = timeout(SOON, starts.recv())
        .await
        .expect("the hook runs again")
        .expect("hook alive");
    assert!(
        matches!(again, ConnectionState::Connecting { attempt } if attempt < 20),
        "the hook runs again soon, not at {again:?}"
    );
    assert!(
        !matches!(
            *client.connection().borrow(),
            ConnectionState::Failed { .. }
        ),
        "the client keeps trying"
    );
    client.shutdown();
}

#[tokio::test]
async fn default_paths_0755_logs_dir_refuses_open_private_log_and_falls_back_to_stderr_pipe() {
    if std::env::var_os("ATRIUM_N9_SUBPROCESS").as_deref()
        == Some(std::ffi::OsStr::new("pipe-fallback"))
    {
        let paths = default_paths().expect("default_paths with ATRIUM_HOME");
        let daemons = Daemons::default();
        let hook = daemons.hook(env!("CARGO_BIN_EXE_atriumd"), Vec::new(), &paths);
        let client = Client::start(ClientOptions {
            socket: paths.socket.clone(),
            name: "n9-pipe-fallback-test".into(),
            role: ClientRole::Dev,
            start_daemon: Some(hook),
        });
        let message = wait_for_failed(&client).await;
        assert!(
            message.contains(&paths.logs_dir.display().to_string())
                && message.contains("0755")
                && message.contains("expected 0700"),
            "client failure must carry piped stderr refusal, got: {message}"
        );
        assert!(
            !paths.logs_dir.join("atriumd.log").exists(),
            "open_private_log must refuse 0755 logs_dir without creating atriumd.log"
        );
        client.shutdown();
        return;
    }

    let home = temp_home("atrium-n9-pipe-");
    let logs_dir = home.path().join("logs");
    std::fs::create_dir(&logs_dir).expect("create logs dir");
    std::fs::set_permissions(&logs_dir, std::fs::Permissions::from_mode(0o755))
        .expect("chmod 0755");

    let status = Command::new(std::env::current_exe().expect("current_exe"))
        .arg("--exact")
        .arg("default_paths_0755_logs_dir_refuses_open_private_log_and_falls_back_to_stderr_pipe")
        .env("ATRIUM_N9_SUBPROCESS", "pipe-fallback")
        .env("ATRIUM_HOME", home.path())
        .env("HOME", home.path())
        .envs(DAEMON_ENV)
        .status()
        .expect("run pipe-fallback subtest");
    assert!(status.success(), "pipe-fallback subtest failed: {status}");
}
