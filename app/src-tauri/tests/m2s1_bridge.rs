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
        };
        old.expect_marker("daemon.sock").await;
        old
    }
    fn bridge(&self) -> Bridge {
        Bridge::start_for_install(
            ClientOptions {
                role: ClientRole::App,
                name: "app".into(),
                socket: self.dir.path().join("daemon.sock"),
                start_daemon: None,
            },
            self.dir.path().join("daemon.lock"),
            self.install.clone(),
        )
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
    let lock = fs::File::create("daemon.lock").unwrap();
    lock.try_lock().unwrap();
    serde_json::to_writer(&lock, &id).unwrap();
    let listener = tokio::net::UnixListener::bind("daemon.sock").unwrap();
    for replace in [None, Some(StopMode::WhenIdle)] {
        let mut p = Peer(soon(listener.accept()).await.unwrap().0);
        #[cfg(target_os = "linux")]
        atrium_host::peer::verify_app_peer(
            &p.0,
            &serde_json::from_slice(&fs::read("app.json").unwrap()).unwrap(),
        )
        .unwrap();
        if matches!(script.as_str(), "wrong-lock" | "other-pid")
            || (replace.is_some() && script == "unsafe-again")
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
        assert!(
            matches!(p.read().await,ClientMessage::Hello{role:ClientRole::App,replace:r,..} if r==replace)
        );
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
            protocol_version: if script == "unsafe-again" {
                4
            } else {
                script.parse().unwrap()
            },
            daemon_version: "old".into(),
            daemon_pid: id.pid,
            message: "old".into(),
            running_turns: 0,
        })
        .await;
        p.eof().await;
    }
    tokio::time::sleep(Duration::from_millis(120)).await;
    fs::write("releasing", b"").unwrap();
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
