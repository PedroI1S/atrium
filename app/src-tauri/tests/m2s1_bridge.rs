//! M2 stage 1 test stubs (contract `docs/contracts/m2-stage1.md`): Bridge, streams and upgrade (`app/src-tauri`).
//!
//! The orchestrator wrote these stubs; their bodies are M2S1-09's, which
//! un-ignores each one as it implements it (contract §8).

#[path = "../../../crates/atrium-client/tests/support/mod.rs"]
mod support;
use atrium_app::bridge::Bridge;
use atrium_client::{ClientOptions, ConnectionState};
use atrium_host::peer::DaemonInstall;
use atrium_protocol::wire::{ClientMessage, ClientRole, DaemonCommand, ServerMessage, StopMode};
use serde_json::{Value, json};
use std::{
    fs,
    os::unix::fs::PermissionsExt,
    path::PathBuf,
    process::{Child, Command},
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};
use support::*;
use tauri::ipc::{Channel, InvokeResponseBody};
use tokio::{io::AsyncReadExt, sync::mpsc};

async fn windows() -> (Bridge, Peer) {
    let d = Daemon::new();
    let b = Bridge::start(d.options(ClientRole::Dev));
    b.attach("main", |_| true);
    b.attach("view-b", |_| true);
    let mut p = d.welcome().await;
    p.send(ServerMessage::WorkspacesSynced).await;
    (b, p)
}

async fn open(
    b: &Bridge,
    p: &mut Peer,
    label: &str,
    id: u32,
) -> (u64, mpsc::UnboundedReceiver<InvokeResponseBody>) {
    let (tx, rx) = mpsc::unbounded_channel();
    let channel = Channel::new(move |frame| {
        tx.send(frame).unwrap();
        Ok(())
    });
    let (result, ()) = tokio::join!(
        soon(b.open_stream(label, terminal(), channel)),
        p.opened(id)
    );
    (result.unwrap(), rx)
}

const COMMIT: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
struct Old {
    dir: tempfile::TempDir,
    exe: PathBuf,
    child: Child,
    install: DaemonInstall,
    /// How often the app wanted to start a daemon: it connected again and
    /// found nobody. The clients of this daemon hold clones, so the count of
    /// references tells whether one is left.
    starts: Arc<AtomicUsize>,
}
impl Drop for Old {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let until = std::time::Instant::now() + Duration::from_secs(5);
        while matches!(self.child.try_wait(), Ok(None)) {
            assert!(std::time::Instant::now() < until, "fixture did not exit");
            std::thread::sleep(Duration::from_millis(2));
        }
    }
}
impl Old {
    async fn start(script: &str, stable: bool) -> Self {
        let dir = tempfile::tempdir_in("/tmp").unwrap();
        let root = dir.path().canonicalize().unwrap();
        fs::set_permissions(&root, fs::Permissions::from_mode(0o700)).unwrap();
        let (install, folder) = if stable {
            fs::write(root.join(".atrium-install-root"), b"").unwrap();
            let folder = root.join(COMMIT);
            fs::create_dir(&folder).unwrap();
            fs::set_permissions(&folder, fs::Permissions::from_mode(0o755)).unwrap();
            (DaemonInstall::Stable { root: root.clone() }, folder)
        } else {
            (DaemonInstall::Dev { dir: root.clone() }, root.clone())
        };
        let exe = folder.join("atriumd");
        // Serialize copy through exec. A concurrent fork could inherit the
        // writable copy descriptor and cause ETXTBSY in this child.
        static LAUNCH: std::sync::Mutex<()> = std::sync::Mutex::new(());
        let child = {
            let _guard = LAUNCH.lock().unwrap();
            fs::copy(std::env::current_exe().unwrap(), &exe).unwrap();
            fs::set_permissions(&exe, fs::Permissions::from_mode(0o755)).unwrap();
            #[cfg(target_os = "linux")]
            fs::write(
                root.join("app.json"),
                serde_json::to_vec(&atrium_host::peer::current_app_identity().unwrap()).unwrap(),
            )
            .unwrap();
            let mut cmd = Command::new(&exe);
            cmd.env_clear()
                .env("S16_SCRIPT", script)
                .current_dir(&root)
                .args(["--exact", "old_daemon_fixture"]);
            atrium_host::process::test_support::spawn_with_default_stop_signals(&mut cmd, true)
                .unwrap()
        };
        let mut old = Self {
            dir,
            exe,
            child,
            install,
            starts: Arc::default(),
        };
        old.expect_marker("daemon.sock").await;
        old
    }
    fn bridge(&self) -> Bridge {
        let starts = self.starts.clone();
        Bridge::start_for_install(
            ClientOptions {
                role: ClientRole::App,
                name: "app".into(),
                socket: self.dir.path().join("daemon.sock"),
                start_daemon: Some(Arc::new(move || {
                    starts.fetch_add(1, Ordering::SeqCst);
                    Ok(())
                })),
            },
            self.lock(),
            self.install.clone(),
        )
    }
    fn lock(&self) -> PathBuf {
        self.dir.path().join("daemon.lock")
    }
    #[cfg(target_os = "linux")]
    fn identity(&self) -> atrium_host::supervise::ProcessIdentity {
        atrium_host::supervise::identify(self.child.id())
            .unwrap()
            .unwrap()
    }
    fn write_lock(&self, id: &atrium_host::supervise::ProcessIdentity) {
        fs::write(self.lock(), serde_json::to_vec(id).unwrap()).unwrap();
    }
    fn starts(&self) -> usize {
        self.starts.load(Ordering::SeqCst)
    }
    /// The app connected again, and found nobody.
    async fn reconnected(&self) {
        until(|| self.starts() > 0).await;
    }
    async fn kill(&mut self) {
        self.child.kill().unwrap();
        self.status().await;
    }
    fn alive(&mut self) {
        assert!(self.child.try_wait().unwrap().is_none());
    }
    async fn incompatible(&self, b: &Bridge) {
        assert!(
            matches!(settled(b.client()).await,ConnectionState::Incompatible{daemon_pid,..} if daemon_pid==self.child.id())
        );
    }
    async fn expect_marker(&mut self, marker: &str) {
        soon(async {
            while !self.dir.path().join(marker).exists() {
                assert!(self.child.try_wait().unwrap().is_none());
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await;
        assert!(self.child.try_wait().unwrap().is_none());
    }

    async fn status(&mut self) -> std::process::ExitStatus {
        soon(async {
            loop {
                if let Some(status) = self.child.try_wait().unwrap() {
                    return status;
                }
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
    }
}

async fn until(mut met: impl FnMut() -> bool) {
    soon(async {
        while !met() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await;
}

/// The scripted daemon, in its own process. `S16_SCRIPT` is the protocol of
/// an older daemon that stops when asked, or one of:
/// - `refused`: expects no `Hello` at all;
/// - `turns-<n>`: protocol 4 with n running turns. Asked to stop, it goes on
///   until the file `finish` exists;
/// - `unlocks`: protocol 2. After its refusal it gives the lock up, stays
///   alive, and expects no `Hello` on the next connection;
/// - `ends`: has given its lock up already. It closes the first connection
///   without an answer, and exits;
/// - `ends-greeting`: the same, but it gives the lock up after `Hello`, and
///   welcomes the app before it closes;
/// - `leaves`: protocol 4. It exits by itself when the replacement connects;
/// - `answers-late`, `leaves-late`: protocol 4. Asked to stop, it writes
///   `asked` and waits for the file `answer`. Then it gives the lock up,
///   answers or doesn't, and exits;
/// - `declines-late`: the same, but it hangs up, and keeps the lock until the
///   file `finish` exists.
#[tokio::test]
async fn old_daemon_fixture() {
    let Ok(script) = std::env::var("S16_SCRIPT") else {
        return;
    };
    #[cfg(target_os = "linux")]
    {
        let root = std::env::current_dir().unwrap();
        let expected = if root.join(".atrium-install-root").exists() {
            DaemonInstall::Stable { root }
        } else {
            DaemonInstall::Dev { dir: root }
        };
        assert_eq!(atrium_host::peer::own_install().unwrap(), expected);
    }
    let mut id = atrium_host::supervise::identify(std::process::id())
        .unwrap()
        .unwrap();
    if script == "wrong-lock" {
        id.start_time += 1;
    } else if script == "other-pid" {
        id.pid += 1;
    }
    let turns = script
        .strip_prefix("turns-")
        .map(|turns| turns.parse::<u32>().unwrap());
    let lock = fs::File::create("daemon.lock").unwrap();
    lock.try_lock().unwrap();
    serde_json::to_writer(&lock, &id).unwrap();
    if script == "ends" {
        lock.unlock().unwrap();
    }
    let listener = tokio::net::UnixListener::bind("daemon.sock").unwrap();
    if script.starts_with("ends") {
        let mut p = Peer(soon(listener.accept()).await.unwrap().0);
        if script == "ends-greeting" {
            assert!(matches!(p.read().await, ClientMessage::Hello { .. }));
            lock.unlock().unwrap();
            p.send(ServerMessage::Welcome {
                protocol_version: atrium_protocol::PROTOCOL_VERSION,
                daemon_version: "current".into(),
                daemon_pid: id.pid,
                role: ClientRole::App,
            })
            .await;
        }
        // Long enough for the app to be in its check.
        tokio::time::sleep(Duration::from_millis(20)).await;
        // Only macOS's interim rule doesn't look at the lock.
        #[cfg(target_os = "linux")]
        assert_eq!(
            p.0.try_read(&mut [0]).unwrap_err().kind(),
            std::io::ErrorKind::WouldBlock,
            "a daemon that failed the check was sent something"
        );
        return;
    }
    for replace in [None, Some(StopMode::WhenIdle)] {
        let mut p = Peer(soon(listener.accept()).await.unwrap().0);
        #[cfg(target_os = "linux")]
        atrium_host::peer::verify_app_peer(
            &p.0,
            &serde_json::from_slice(&fs::read("app.json").unwrap()).unwrap(),
        )
        .unwrap();
        if matches!(script.as_str(), "wrong-lock" | "other-pid" | "refused")
            || (replace.is_some() && matches!(script.as_str(), "unsafe-again" | "unlocks"))
        {
            p.eof().await;
            fs::write("refused", b"").unwrap();
            // Keep the process alive until the parent asserts no signal.
            tokio::time::sleep(Duration::from_secs(10)).await;
            return;
        }
        if replace.is_some() {
            fs::write("replacement", b"").unwrap();
        }
        let ClientMessage::Hello {
            role: ClientRole::App,
            replace: asked,
            ..
        } = p.read().await
        else {
            panic!()
        };
        assert_eq!(asked.is_some(), replace.is_some());
        if turns.is_none() {
            assert_eq!(asked, replace);
        }
        let late = script.ends_with("-late");
        if replace.is_some() && late {
            fs::write("asked", b"").unwrap();
            until(|| std::path::Path::new("answer").exists()).await;
            if script == "declines-late" {
                drop(p);
                until(|| std::path::Path::new("finish").exists()).await;
                return;
            }
        }
        if replace.is_some() && (late || script == "leaves") {
            // The lock before the answer, so that whoever sees the connection
            // end also sees the lock free.
            release(lock);
            if script == "answers-late" {
                p.send(ServerMessage::Incompatible {
                    protocol_version: 4,
                    daemon_version: "old".into(),
                    daemon_pid: id.pid,
                    message: "old".into(),
                    running_turns: 0,
                })
                .await;
            }
            return;
        }
        if script == "lock-during-hello" {
            id.start_time += 1;
            fs::write("daemon.lock", serde_json::to_vec(&id).unwrap()).unwrap();
        }
        if script == "welcome" || script == "lock-during-hello" {
            let greeting = ServerMessage::Welcome {
                protocol_version: atrium_protocol::PROTOCOL_VERSION,
                daemon_version: "current".into(),
                daemon_pid: if cfg!(target_os = "macos") {
                    id.pid + 1
                } else {
                    id.pid
                },
                role: ClientRole::App,
            };
            if script == "lock-during-hello" {
                p.refused(greeting).await;
                p.eof().await;
                fs::write("refused", b"").unwrap();
                tokio::time::sleep(Duration::from_secs(10)).await;
                return;
            }
            p.send(greeting).await;
            let ClientMessage::SubscribeInbox { request_id } = p.read().await else {
                panic!()
            };
            p.ok(request_id, json!({"threads":[],"inbox":[]})).await;
            fs::write("subscribed", b"").unwrap();
            p.eof().await;
            return;
        }
        p.send(ServerMessage::Incompatible {
            protocol_version: match script.as_str() {
                "unsafe-again" | "leaves" => 4,
                _ if late => 4,
                "unlocks" => 2,
                _ if turns.is_some() => 4,
                protocol => protocol.parse().unwrap(),
            },
            daemon_version: "old".into(),
            daemon_pid: id.pid,
            message: "old".into(),
            running_turns: turns.unwrap_or(0),
        })
        .await;
        p.eof().await;
        if script == "unlocks" && replace.is_none() {
            lock.unlock().unwrap();
            fs::write("unlocked", b"").unwrap();
        }
    }
    if turns.is_some() {
        until(|| std::path::Path::new("finish").exists()).await;
    }
    tokio::time::sleep(Duration::from_millis(120)).await;
    fs::write("releasing", b"").unwrap();
    release(lock);
}

/// Like a daemon that stops: the socket goes while the lock is still held,
/// so nobody who sees the lock free connects to a process that is leaving.
fn release(lock: fs::File) {
    fs::remove_file("daemon.sock").unwrap();
    drop(lock);
}

async fn app_handshake() {
    let mut old = Old::start("welcome", false).await;
    let b = old.bridge();
    assert!(matches!(
        settled(b.client()).await,
        ConnectionState::Connected { .. }
    ));
    old.expect_marker("subscribed").await;
    b.client().shutdown();
    assert!(old.status().await.success());
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn s16_verified_welcome_allows_subscription() {
    app_handshake().await;
}

async fn replacement() {
    let mut old = Old::start("4", cfg!(target_os = "linux")).await;
    let b = old.bridge();
    old.incompatible(&b).await;
    soon(b.replace(StopMode::WhenIdle)).await.unwrap();
    assert!(old.dir.path().join("releasing").exists());
    assert!(old.status().await.success());
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn s16_lock_changed_after_incompatible_prevents_replacement() {
    let mut old = Old::start("4", true).await;
    let b = old.bridge();
    old.incompatible(&b).await;
    let mut changed = atrium_host::supervise::identify(old.child.id())
        .unwrap()
        .unwrap();
    changed.start_time += 1;
    fs::write(
        old.dir.path().join("daemon.lock"),
        serde_json::to_vec(&changed).unwrap(),
    )
    .unwrap();
    assert!(soon(b.replace(StopMode::WhenIdle)).await.is_err());
    assert!(!old.dir.path().join("replacement").exists());
    assert!(old.child.try_wait().unwrap().is_none());
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn s16_lock_changed_while_waiting_for_welcome_blocks_subscriptions() {
    let mut old = Old::start("lock-during-hello", false).await;
    let b = old.bridge();
    assert_eq!(
        settled(b.client()).await,
        ConnectionState::Failed {
            message: atrium_client::unverified(&old.exe),
        }
    );
    old.expect_marker("refused").await;
}

/// S16, #79: the daemon exits while the app checks it, at the first check and
/// at the one after the greeting. The app doesn't stop at a refusal.
/// `s16_a_free_lock_signals_nobody_and_accepts_nobody` is the same free lock
/// with a process that lives.
#[tokio::test]
async fn s16_a_daemon_that_exits_while_it_is_checked_is_tried_again() {
    for script in ["ends", "ends-greeting"] {
        let mut old = Old::start(script, false).await;
        let b = old.bridge();
        let mut states = b.client().connection();
        tokio::select! {
            () = old.reconnected() => {}
            state = states.wait_for(|s| matches!(s, ConnectionState::Failed { .. })) => {
                panic!("{script}: {:?}", *state.unwrap());
            }
        }
        assert!(old.status().await.success(), "{script}");
    }
}

/// S16, replacing: the old process has exited. Nothing is signalled,
/// whoever holds the lock, and the app connects again.
#[tokio::test]
async fn s16_replacing_a_daemon_that_has_exited_connects_again() {
    enum Holder {
        Nobody,
        /// A child of the dead daemon can keep its lock a moment longer.
        TheDead,
        Another,
    }
    let mut scripts = vec![("4", false), ("2", false)];
    if cfg!(target_os = "linux") {
        scripts.extend([("4", true), ("2", true)]);
    }
    for (script, stable) in scripts {
        for holder in [Holder::Nobody, Holder::TheDead, Holder::Another] {
            let mut old = Old::start(script, stable).await;
            let b = old.bridge();
            old.incompatible(&b).await;
            old.kill().await;
            let lock = fs::File::open(old.lock()).unwrap();
            if !matches!(holder, Holder::Nobody) {
                lock.try_lock().unwrap();
            }
            if matches!(holder, Holder::Another) {
                let me = atrium_host::supervise::identify(std::process::id());
                old.write_lock(&me.unwrap().unwrap());
            }
            assert_eq!(old.starts(), 0);
            soon(b.replace(StopMode::WhenIdle)).await.unwrap();
            old.reconnected().await;
            assert!(!b.awaits_exit());
        }
    }
}

/// S16, replacing: "already gone" doesn't vouch for what answers next. A
/// process that took the socket and the lock passes the whole check or gets
/// no `Hello`.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn s16_whoever_answers_after_a_dead_daemon_is_checked_from_the_beginning() {
    let mut old = Old::start("4", true).await;
    let b = old.bridge();
    old.incompatible(&b).await;
    old.kill().await;
    let socket = old.dir.path().join("daemon.sock");
    fs::remove_file(&socket).unwrap();
    let listener = tokio::net::UnixListener::bind(&socket).unwrap();
    let lock = fs::File::open(old.lock()).unwrap();
    lock.try_lock().unwrap();
    let me = atrium_host::supervise::identify(std::process::id());
    old.write_lock(&me.unwrap().unwrap());
    soon(b.replace(StopMode::Now)).await.unwrap();
    Peer(soon(listener.accept()).await.unwrap().0).eof().await;
    let mut states = b.client().connection();
    let state = soon(states.wait_for(|s| matches!(s, ConnectionState::Failed { .. })))
        .await
        .unwrap()
        .clone();
    let root = old.dir.path().canonicalize().unwrap();
    assert_eq!(
        state,
        ConnectionState::Failed {
            message: atrium_client::unverified(&root)
        }
    );
    assert_eq!(old.starts(), 0);
}

/// S16, replacing: the old process lives but gave its lock up. That is no
/// reason to signal it, nor to accept it again.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn s16_a_free_lock_signals_nobody_and_accepts_nobody() {
    let mut old = Old::start("unlocks", false).await;
    let b = old.bridge();
    old.incompatible(&b).await;
    old.expect_marker("unlocked").await;
    soon(b.replace(StopMode::Now)).await.unwrap();
    // The fixture writes this after it saw a connection without a `Hello`.
    old.expect_marker("refused").await;
    let mut states = b.client().connection();
    let state = soon(states.wait_for(|s| matches!(s, ConnectionState::Failed { .. })))
        .await
        .unwrap()
        .clone();
    assert_eq!(
        state,
        ConnectionState::Failed {
            message: atrium_client::unverified(&old.exe)
        }
    );
    old.alive();
}

/// S16, replacing: the old process lives and the lock isn't proven to be
/// its own. For protocol 2 this is the last check before the signal.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn s16_a_live_daemon_without_its_lock_is_never_stopped() {
    for script in ["2", "4"] {
        for doubt in ["another start", "another pid", "garbage", "missing"] {
            let mut old = Old::start(script, false).await;
            let b = old.bridge();
            old.incompatible(&b).await;
            let mut id = old.identity();
            match doubt {
                "another start" => {
                    id.start_time += 1;
                    old.write_lock(&id);
                }
                "another pid" => {
                    id.pid += 1;
                    old.write_lock(&id);
                }
                "garbage" => fs::write(old.lock(), b"{").unwrap(),
                _ => fs::remove_file(old.lock()).unwrap(),
            }
            assert_eq!(
                soon(b.replace(StopMode::Now)).await.unwrap_err(),
                atrium_client::unverified(&old.exe),
                "{script}, {doubt}"
            );
            assert!(!old.dir.path().join("replacement").exists());
            assert!(!b.awaits_exit());
            assert_eq!(old.starts(), 0);
            old.alive();
        }
    }
}

/// The daemon stops by itself between the decision and the request.
#[tokio::test]
async fn s16_a_daemon_that_exits_while_being_asked_is_gone() {
    let mut old = Old::start("leaves", false).await;
    let b = old.bridge();
    old.incompatible(&b).await;
    soon(b.replace(StopMode::WhenIdle)).await.unwrap();
    old.reconnected().await;
    assert!(old.status().await.success());
}

/// S16: "The app waits for the lock to be released", also when a turn takes
/// longer than the call may. The call answers, the wait goes on, and the app
/// connects without another click.
#[tokio::test]
async fn s16_a_long_turn_outlasts_the_call_and_the_app_still_connects() {
    for (script, mode, waits_quietly) in [
        ("turns-1", StopMode::WhenIdle, true),
        ("turns-1", StopMode::Now, false),
        ("turns-0", StopMode::WhenIdle, false),
    ] {
        let mut old = Old::start(script, false).await;
        let b = old.bridge();
        old.incompatible(&b).await;
        let answer = soon(b.replace_within(mode, Duration::from_millis(100))).await;
        match answer {
            Ok(()) => assert!(waits_quietly, "{script}"),
            Err(message) => assert!(
                !waits_quietly && message.contains("still running"),
                "{script}: {message}"
            ),
        }
        assert!(b.awaits_exit());
        assert_eq!(old.starts(), 0);
        old.alive();
        fs::write(old.dir.path().join("finish"), b"").unwrap();
        old.reconnected().await;
        until(|| !b.awaits_exit()).await;
        assert!(old.status().await.success());
    }
}

/// A wait that outlasts the call is cancelled by a reconnect and by the app
/// closing, and leaves no task behind.
#[tokio::test]
async fn s16_the_wait_for_an_old_daemon_is_cancelled() {
    for by in ["reconnect", "shutdown", "drop"] {
        let mut old = Old::start("turns-1", false).await;
        let b = old.bridge();
        old.incompatible(&b).await;
        soon(b.replace_within(StopMode::WhenIdle, Duration::from_millis(50)))
            .await
            .unwrap();
        assert!(b.awaits_exit(), "{by}");
        match by {
            "reconnect" => {
                b.client().reconnect();
                until(|| !b.awaits_exit()).await;
            }
            "shutdown" => {
                b.client().shutdown();
                until(|| !b.awaits_exit()).await;
            }
            _ => {
                assert!(Arc::strong_count(&old.starts) > 1);
                drop(b);
                until(|| Arc::strong_count(&old.starts) == 1).await;
                old.alive();
                continue;
            }
        }
        old.alive();
        if by != "reconnect" {
            fs::write(old.dir.path().join("finish"), b"").unwrap();
            assert!(old.status().await.success());
            assert_eq!(old.starts(), 0, "{by}: a cancelled wait connected again");
        }
    }
}

/// "Interrupt and restart now", while "Restart when idle" is still waiting:
/// the first call ends quietly. The second one fails, but the daemon still
/// stops as the first one asked, and the app connects without another click.
#[tokio::test]
async fn s16_a_newer_replacement_that_fails_leaves_the_wait_before_it() {
    let mut old = Old::start("turns-1", false).await;
    let b = old.bridge();
    old.incompatible(&b).await;
    let (first, ()) = tokio::join!(
        soon(b.replace_within(StopMode::WhenIdle, Duration::from_secs(60))),
        async {
            until(|| b.awaits_exit()).await;
            fs::write(old.lock(), b"{").unwrap();
            assert!(soon(b.replace(StopMode::Now)).await.is_err());
        }
    );
    first.unwrap();
    assert!(b.awaits_exit());
    assert_eq!(old.starts(), 0);
    old.alive();
    fs::write(old.dir.path().join("finish"), b"").unwrap();
    old.reconnected().await;
    until(|| !b.awaits_exit()).await;
    assert!(old.status().await.success());
}

/// A window reconnects while a replacement is at work, and that newer
/// connection is refused. The refusal is the newer connection's, and only the
/// user may retry it: the older daemon's exit neither connects again nor
/// starts a daemon, and the superseded call has no error to report.
async fn newer_connection_stays(script: &str, asked: &str, answer: &str) {
    let mut old = Old::start(script, false).await;
    let b = old.bridge();
    old.incompatible(&b).await;
    let mut states = b.client().connection();
    let (replaced, ()) = tokio::join!(
        soon(b.replace_within(StopMode::WhenIdle, Duration::from_secs(60))),
        async {
            old.expect_marker(asked).await;
            if asked == "replacement" {
                until(|| b.awaits_exit()).await;
            }
            // Refused on every system, whatever rule the check follows.
            let open = fs::Permissions::from_mode(0o755);
            fs::set_permissions(old.dir.path(), open).unwrap();
            b.client().reconnect();
            let refused = |s: &ConnectionState| matches!(s, ConnectionState::Failed { .. });
            drop(soon(states.wait_for(refused)).await.unwrap());
            let private = fs::Permissions::from_mode(0o700);
            fs::set_permissions(old.dir.path(), private).unwrap();
            fs::write(old.dir.path().join(answer), b"").unwrap();
        }
    );
    assert_eq!(replaced, Ok(()));
    // At once: a wait that only ends at its next look is too much.
    assert!(!b.awaits_exit());
    fs::write(old.dir.path().join("finish"), b"").unwrap();
    assert!(old.status().await.success());
    let quiet = tokio::time::timeout(Duration::from_millis(200), states.changed()).await;
    assert!(quiet.is_err(), "the newer connection was replaced");
    assert!(matches!(*states.borrow(), ConnectionState::Failed { .. }));
    assert_eq!(old.starts(), 0);
    assert!(!b.awaits_exit());

    // The user isn't stuck: asking again connects.
    b.client().reconnect();
    old.reconnected().await;
}

#[tokio::test]
async fn s16_a_newer_connection_stays_when_the_old_daemon_answers() {
    newer_connection_stays("answers-late", "asked", "answer").await;
}

#[tokio::test]
async fn s16_a_newer_connection_stays_when_the_old_daemon_leaves() {
    newer_connection_stays("leaves-late", "asked", "answer").await;
}

/// The request failed, but nobody is waiting for its error any more.
#[tokio::test]
async fn s16_a_newer_connection_stays_when_the_old_daemon_declines() {
    newer_connection_stays("declines-late", "asked", "answer").await;
}

/// The wait has begun already, and its next look at the connection ends it.
/// A change after its last look, when it has seen the exit, is tested in
/// `upgrade.rs` (`a_wait_that_saw_the_exit_leaves_a_newer_connection_alone`).
#[tokio::test]
async fn s16_a_newer_connection_stays_when_the_wait_ends() {
    newer_connection_stays("turns-1", "replacement", "finish").await;
}

/// S16's "On failure: no command is sent", on the app's first connection: a
/// daemon that holds its lock, runs from a place the app doesn't accept or
/// from a file others can write, and is an `atriumd` in every other way.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn s16_an_unverified_daemon_gets_no_hello_from_the_app() {
    for stable in [false, true] {
        for writable in [false, true] {
            let mut old = Old::start("refused", stable).await;
            let elsewhere = tempfile::tempdir_in("/tmp").unwrap();
            let root = elsewhere.path().canonicalize().unwrap();
            if writable {
                fs::set_permissions(&old.exe, fs::Permissions::from_mode(0o775)).unwrap();
            } else if stable {
                old.install = DaemonInstall::Stable { root };
            } else {
                old.install = DaemonInstall::Dev { dir: root };
            }
            let expected = match &old.install {
                DaemonInstall::Dev { dir } => dir.join("atriumd"),
                DaemonInstall::Stable { root } => root.clone(),
            };
            let b = old.bridge();
            assert_eq!(
                settled(b.client()).await,
                ConnectionState::Failed {
                    message: format!("Atrium couldn't verify its daemon ({})", expected.display())
                }
            );
            old.expect_marker("refused").await;
            assert!(soon(b.replace(StopMode::Now)).await.is_err());
            assert_eq!(old.starts(), 0);
            old.alive();
        }
    }
}

/// Release builds don't read `ATRIUM_DAEMON`.
#[cfg(debug_assertions)]
#[test]
fn daemon_override_fixture() {
    let Some(root) = std::env::var_os("ATRIUM_OVERRIDE_TEST").map(PathBuf::from) else {
        return;
    };
    let paths = atrium_host::lifecycle::Paths {
        data_dir: root.clone(),
        logs_dir: root.clone(),
        runtime_dir: root.clone(),
        socket: root.join("daemon.sock"),
        lock: root.join("daemon.lock"),
        app_identity: root.join("app.json"),
        store: root.join("atrium.db"),
        snapshots_dir: root.clone(),
    };
    let started = atrium_app::bridge::start_daemon_hook(&paths)();
    if atrium_app::bridge::daemon_check_active() {
        let error = started.unwrap_err();
        assert_eq!(error.kind(), std::io::ErrorKind::InvalidInput);
        let message = error.to_string();
        assert!(message.contains("ATRIUM_DAEMON"), "{message}");
        assert!(message.contains("other-atriumd"), "{message}");
        assert!(!root.join("started").exists());
    } else {
        started.unwrap();
    }
    fs::write(root.join("checked"), b"").unwrap();
}

/// With the check active, a daemon from `ATRIUM_DAEMON` would be started and
/// then refused. It isn't started. In a child, which has its own environment.
#[cfg(debug_assertions)]
#[test]
fn atrium_daemon_is_refused_up_front_when_the_check_is_active() {
    let dir = tempfile::tempdir_in("/tmp").unwrap();
    fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700)).unwrap();
    let daemon = dir.path().join("other-atriumd");
    fs::write(&daemon, b"#!/bin/sh\n: > \"${0%/*}/started\"\nsleep 1\n").unwrap();
    fs::set_permissions(&daemon, fs::Permissions::from_mode(0o755)).unwrap();
    let output = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "daemon_override_fixture"])
        .env("HOME", dir.path())
        .env("ATRIUM_OVERRIDE_TEST", dir.path())
        .env("ATRIUM_DAEMON", &daemon)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stdout)
    );
    assert!(dir.path().join("checked").exists());
}

/// Requirement 1: output only to the window that attached; input accepted only from it.
#[tokio::test]
async fn req1_stream_routed_to_the_attaching_window_only() {
    let (bridge, mut p) = windows().await;
    let (a, mut first) = open(&bridge, &mut p, "main", 1).await;
    let (b, mut second) = open(&bridge, &mut p, "view-b", 2).await;
    p.data(2, b"second").await;
    p.data(1, b"first").await;
    assert!(
        matches!(soon(first.recv()).await,Some(InvokeResponseBody::Raw(bytes)) if bytes==b"first")
    );
    assert!(
        matches!(soon(second.recv()).await,Some(InvokeResponseBody::Raw(bytes)) if bytes==b"second")
    );
    assert!(bridge.input("view-b", a, b"x").is_err());
    assert!(bridge.input("main", b, b"x").is_err());
    assert!(bridge.detach_stream("view-b", a).is_err());
    for command in [terminal(), DaemonCommand::DetachStream { stream_id: 1 }] {
        assert!(soon(bridge.client().command(command)).await.is_err());
    }
    bridge.input("main", a, b"ok").unwrap();
    let mut frame = [0; 11];
    soon(p.0.read_exact(&mut frame)).await.unwrap();
    assert_eq!(&frame, b"\x00\x00\x00\x07\x01\x00\x00\x00\x01ok");
    bridge.attach("main", |_| true);
    assert!(bridge.input("main", a, b"x").is_err());
    assert!(matches!(
        p.read().await,
        ClientMessage::Command {
            command: DaemonCommand::DetachStream { stream_id: 1 },
            ..
        }
    ));
}

/// Requirement 2.
#[tokio::test]
async fn req2_terminal_survives_needs_resync() {
    let (bridge, mut p) = windows().await;
    let (token, mut frames) = open(&bridge, &mut p, "main", 11).await;
    let h = bridge.client().window("main").unwrap();
    let text = "x".repeat(1024 * 1024);
    for _ in 0..19 {
        p.send(ServerMessage::WorkspaceRemoved {
            workspace_id: atrium_protocol::workspace::WorkspaceId(text.clone()),
        })
        .await;
    }
    p.data(11, b"still attached").await;
    assert!(
        matches!(soon(frames.recv()).await,Some(InvokeResponseBody::Raw(bytes)) if bytes==b"still attached")
    );
    assert!(h.resyncs() > 0 && h.needs_resync());
    bridge.input("main", token, b"x").unwrap();
    // Resume acknowledgements and verify that recovery didn't reattach.
    h.ack(u64::MAX);
    assert!(!h.needs_resync());
    p.data(11, b"after recovery").await;
    assert!(
        matches!(soon(frames.recv()).await, Some(InvokeResponseBody::Raw(bytes)) if bytes == b"after recovery")
    );
    bridge.input("main", token, b"y").unwrap();
}

/// Requirement 3: stream bytes over the Tauri channel, not JSON.
#[tokio::test]
async fn req3_binary_data_over_the_channel() {
    let (bridge, mut p) = windows().await;
    let (_, mut frames) = open(&bridge, &mut p, "main", 5).await;
    let bytes = vec![0xff; atrium_protocol::limits::STREAM_FRAME_BYTES];
    p.data(5, &bytes).await;
    p.send(ServerMessage::StreamClosed {
        stream_id: 5,
        reason: atrium_protocol::terminal::StreamEnd::OutputEnded,
    })
    .await;
    assert!(matches!(soon(frames.recv()).await,Some(InvokeResponseBody::Raw(data)) if data==bytes));
    assert!(
        matches!(soon(frames.recv()).await,Some(InvokeResponseBody::Json(text)) if text.contains("output_ended"))
    );
}

#[tokio::test]
async fn bridge_reports_the_unaccepted_input_suffix() {
    let (b, mut p) = windows().await;
    let (token, _rx) = open(&b, &mut p, "main", 4).await;
    let error = b
        .input(
            "main",
            token,
            &vec![1; atrium_protocol::limits::TERMINAL_INPUT_QUEUE_BYTES + 17],
        )
        .unwrap_err();
    let failure = serde_json::to_value(error).unwrap();
    assert_eq!(failure["unaccepted"], 17);
    assert_eq!(failure["code"], "busy");
}

#[tokio::test]
async fn webview_must_ack_to_release_its_output_budget() {
    use atrium_protocol::limits::{MAX_STREAM_QUEUE_BYTES, STREAM_FRAME_BYTES};
    let (b, mut p) = windows().await;
    let (token, mut rx) = open(&b, &mut p, "main", 4).await;
    let data = vec![1; STREAM_FRAME_BYTES];
    for _ in 0..MAX_STREAM_QUEUE_BYTES / STREAM_FRAME_BYTES {
        p.data(4, &data).await;
        assert!(
            matches!(soon(rx.recv()).await,Some(InvokeResponseBody::Raw(bytes)) if bytes==data)
        );
    }
    b.client().window("main").unwrap().ack_stream(token, 1);
    p.data(4, &data).await;
    assert!(matches!(soon(rx.recv()).await,Some(InvokeResponseBody::Raw(bytes)) if bytes==data));
    p.data(4, b"x").await;
    assert!(
        matches!(soon(rx.recv()).await,Some(InvokeResponseBody::Json(text)) if text.contains("lagged"))
    );
    assert!(matches!(
        p.read().await,
        ClientMessage::Command {
            command: DaemonCommand::DetachStream { stream_id: 4 },
            ..
        }
    ));
}

#[tokio::test]
async fn detach_revokes_input_before_the_forwarding_task_runs_again() {
    let (bridge, mut p) = windows().await;
    let (token, _frames) = open(&bridge, &mut p, "main", 3).await;
    bridge.detach("main");
    assert!(bridge.input("main", token, b"late").is_err());
    assert!(matches!(
        p.read().await,
        ClientMessage::Command {
            command: DaemonCommand::DetachStream { stream_id: 3 },
            ..
        }
    ));
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn s16_replacement_checks_the_fresh_peer_before_hello() {
    let mut old = Old::start("unsafe-again", true).await;
    let b = old.bridge();
    old.incompatible(&b).await;
    fs::set_permissions(&old.exe, fs::Permissions::from_mode(0o775)).unwrap();
    assert!(
        soon(b.replace(StopMode::WhenIdle))
            .await
            .unwrap_err()
            .contains("couldn't verify")
    );
    old.expect_marker("refused").await;
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn s16_protocol_2_never_signals_a_stable_daemon() {
    let mut old = Old::start("2", true).await;
    let b = old.bridge();
    old.incompatible(&b).await;
    assert!(soon(b.replace(StopMode::Now)).await.is_err());
    assert!(old.child.try_wait().unwrap().is_none());
}

/// Requirement 4: every new bridge command is in `lib.rs`'s handler list and the capability file.
#[tokio::test]
async fn req4_commands_are_registered() {
    let lib = include_str!("../src/lib.rs");
    let handler = lib
        .split_once("tauri::generate_handler![")
        .unwrap()
        .1
        .split_once(']')
        .unwrap()
        .0;
    let capability: Value =
        serde_json::from_str(include_str!("../capabilities/default.json")).unwrap();
    assert_eq!(capability["windows"], json!(["main", "view-*"]));
    assert!(
        capability["permissions"]
            .as_array()
            .unwrap()
            .contains(&json!("core:default"))
    );
    for name in [
        "bridge_open_stream",
        "bridge_stream_input",
        "bridge_detach_stream",
        "bridge_stream_ack",
        "daemon_check_active",
        "daemon_command",
        "replace_daemon",
    ] {
        assert!(handler.split(',').any(|s| s.trim() == name), "{name}");
    }
}

/// §3.4.
#[tokio::test]
async fn workspace_updates_reach_every_window() {
    let d = Daemon::new();
    let bridge = Bridge::start(d.options(ClientRole::Dev));
    let (tx, mut rx) = mpsc::unbounded_channel();
    for label in ["main", "view-b"] {
        let tx = tx.clone();
        bridge.attach(label, move |frame: String| {
            if frame.contains("workspaces_synced") {
                tx.send(label).unwrap();
            }
            true
        });
    }
    let mut p = d.welcome().await;
    p.send(ServerMessage::WorkspacesSynced).await;
    let mut labels = [
        soon(rx.recv()).await.unwrap(),
        soon(rx.recv()).await.unwrap(),
    ];
    labels.sort();
    assert_eq!(labels, ["main", "view-b"]);
}

/// S16: an older protocol >= 3 daemon is replaced with `Hello { replace }` on a fresh verified connection; the app waits for the lock; no pid signal is sent.
#[tokio::test]
#[cfg_attr(target_os = "macos", ignore = "M2S1-18")]
async fn s16_replace_through_upgrade_path() {
    replacement().await;
}

/// S16: Linux signals through the pidfd (`VerifiedDaemon::signal`); macOS sends nothing and names the daemon.
#[tokio::test]
#[cfg_attr(target_os = "macos", ignore = "M2S1-18")]
async fn s16_protocol_2_daemon_replacement() {
    #[cfg(target_os = "macos")]
    macos_quit_message().await;
    #[cfg(target_os = "linux")]
    for (mode, sig) in [(StopMode::Now, 2), (StopMode::WhenIdle, 15)] {
        use std::os::unix::process::ExitStatusExt;
        let mut old = Old::start("2", false).await;
        let b = old.bridge();
        old.incompatible(&b).await;
        soon(b.replace(mode)).await.unwrap();
        assert_eq!(old.status().await.signal(), Some(sig));
    }
}

/// S16: the window says "Atrium couldn't verify its daemon (<path>)".
#[tokio::test]
#[cfg_attr(target_os = "macos", ignore = "M2S1-18")]
async fn s16_failed_check_names_the_path() {
    for script in ["wrong-lock", "other-pid"] {
        let mut old = Old::start(script, false).await;
        let b = old.bridge();
        assert_eq!(
            settled(b.client()).await,
            ConnectionState::Failed {
                message: format!("Atrium couldn't verify its daemon ({})", old.exe.display())
            }
        );
        old.expect_marker("refused").await;
        assert!(soon(b.replace(StopMode::Now)).await.is_err());
        assert!(old.child.try_wait().unwrap().is_none());
    }
}

/// S16, the interim rule: only `Unsupported` connects; any other error is refused. Removed by M2S1-18.
#[cfg(target_os = "macos")]
#[tokio::test]
async fn s16_interim_macos_connects_without_a_check() {
    app_handshake().await;
    assert!(!atrium_app::upgrade::interim(
        &atrium_host::peer::PeerError::Inspect("failure".into())
    ));
}

/// S16, the interim rule: `Hello { replace }` is sent on a fresh connection. Removed by M2S1-18.
#[cfg(target_os = "macos")]
#[tokio::test]
async fn s16_interim_macos_replaces_protocol_3_without_a_check() {
    replacement().await;
}

/// S16, the interim rule: no pid signal; the window names the daemon. Removed by M2S1-18.
#[cfg(target_os = "macos")]
#[tokio::test]
async fn s16_interim_macos_sends_nothing_to_protocol_2() {
    macos_quit_message().await;
}

#[cfg(target_os = "macos")]
async fn macos_quit_message() {
    let mut old = Old::start("2", false).await;
    let b = old.bridge();
    old.incompatible(&b).await;
    let message = soon(b.replace(StopMode::Now)).await.unwrap_err();
    assert!(
        message.contains("quit")
            && message.contains(&old.child.id().to_string())
            && message.contains("atriumd")
    );
    assert!(old.child.try_wait().unwrap().is_none());
    assert!(!old.dir.path().join("replacement").exists());
    // The user quits it. The app connects without another click.
    assert!(b.awaits_exit());
    assert_eq!(old.starts(), 0);
    old.kill().await;
    old.reconnected().await;
}

/// S16: the Security page's value is `daemon_check_active()`.
#[tokio::test]
async fn s16_bridge_reports_whether_the_check_is_active() {
    assert_eq!(
        atrium_app::bridge::daemon_check_active(),
        atrium_host::peer::daemon_check_active()
    );
    assert_eq!(
        atrium_app::bridge::daemon_check_active(),
        cfg!(target_os = "linux")
    );
}
