//! M2 stage 1 test stubs (contract `docs/contracts/m2-stage1.md`): Client transport (the bridge's tests are `app/src-tauri/tests/m2s1_bridge.rs`).
//!
//! The orchestrator wrote these stubs; their bodies are M2S1-09's, which
//! un-ignores each one as it implements it (contract §8).

mod support;
use atrium_client::{
    CheckError, CheckedPeer, Client, ConnectionState, ConnectionVersion, StreamEvent,
};
use atrium_protocol::{
    PROTOCOL_VERSION,
    terminal::StreamEnd,
    wire::{ClientMessage, ClientRole, DaemonCommand, ServerMessage, StopMode},
};
use serde_json::json;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicU32, Ordering},
};
use support::*;

/// §3.4: binary stream frames, `StreamClosed` and `StreamInputDropped` are delivered per stream id.
#[tokio::test]
async fn stream_frames_reach_the_subscriber_of_their_stream() {
    let d = Daemon::new();
    let c = Client::start(d.options(ClientRole::Dev));
    let w = c.open_window("a");
    let h = w.handle();
    h.subscribe_workspaces();
    let mut p = d.welcome().await;
    let (a, ()) = tokio::join!(soon(h.open_stream(terminal())), p.opened(7));
    let mut a = a.unwrap();
    let check = DaemonCommand::OpenCheckOutput {
        run_id: atrium_protocol::checks::CheckRunId("run_1".into()),
        position: 1,
    };
    let (b, ()) = tokio::join!(soon(h.open_stream(check)), p.opened(9));
    let mut b = b.unwrap();
    assert!(h.stream_input(b.token(), b"x").is_err());
    // Input larger than one frame is covered by the paste test below.
    p.data(99, b"ignored").await;
    p.data(9, b"check").await;
    p.data(7, &[255, 0]).await;
    p.send(ServerMessage::StreamInputDropped {
        stream_id: 7,
        bytes: 12,
    })
    .await;
    p.send(ServerMessage::StreamClosed {
        stream_id: 7,
        reason: StreamEnd::TerminalExited,
    })
    .await;
    p.data(7, b"late").await;
    assert_eq!(soon(a.recv()).await, Some(StreamEvent::Data(vec![255, 0])));
    assert_eq!(soon(a.recv()).await, Some(StreamEvent::InputDropped(12)));
    assert_eq!(
        soon(a.recv()).await,
        Some(StreamEvent::Closed(StreamEnd::TerminalExited))
    );
    assert_eq!(soon(a.recv()).await, None);
    assert!(h.stream_input(a.token(), b"x").is_err());
    assert_eq!(
        soon(b.recv()).await,
        Some(StreamEvent::Data(b"check".to_vec()))
    );
    let mut body = 9u32.to_be_bytes().to_vec();
    body.extend(vec![0; atrium_protocol::limits::STREAM_FRAME_BYTES + 1]);
    p.refused_frame(1, &body).await;
    // More than any socket buffer holds: whatever its size, this write ends
    // only because the client closed, so the peer always meets the error
    // that macOS's small buffers gave the frame above.
    assert!(p.refused_frame(1, &vec![0; 8 * 1024 * 1024]).await);
    assert!(
        matches!(&*soon(c.connection().wait_for(|s| matches!(s, ConnectionState::Failed { .. }))).await.unwrap(),
        ConnectionState::Failed {message} if message.contains("invalid stream length"))
    );
}

/// §3.4: `SubscribeWorkspaces`'s snapshot, `WorkspacesSynced`, then updates.
#[tokio::test]
async fn workspace_updates_are_delivered() {
    let d = Daemon::new();
    let c = Client::start(d.options(ClientRole::Dev));
    let mut w = c.open_window("a");
    w.handle().subscribe_workspaces();
    let mut p = d.welcome().await;
    let updated = ServerMessage::TerminalUpdated {
        terminal: serde_json::from_value(json!({
            "terminal_id":"term_1","worktree_id":"wt_1",
            "state":{"type":"running"},"created_at_ms":1
        }))
        .unwrap(),
    };
    let removed = ServerMessage::WorkspaceRemoved {
        workspace_id: atrium_protocol::workspace::WorkspaceId("gone".into()),
    };
    for msg in [updated.clone(), ServerMessage::WorkspacesSynced, removed] {
        p.send(msg.clone()).await;
        assert_eq!(next_update(&mut w).await, msg);
    }
    // A late window must get the current snapshot, without another subscription.
    let mut late = c.open_window("late");
    late.handle().subscribe_workspaces();
    assert_eq!(next_update(&mut late).await, updated);
    assert_eq!(
        next_update(&mut late).await,
        ServerMessage::WorkspacesSynced
    );
}

async fn next_update(w: &mut atrium_client::Window) -> ServerMessage {
    soon(async {
        loop {
            let item = w.recv().await.unwrap();
            w.handle().ack(item.seq);
            if let Ok(update) = serde_json::from_str(&item.json) {
                return update;
            }
        }
    })
    .await
}

/// S16: a `Welcome` or `Incompatible` whose `daemon_pid` differs from the verified peer drops the connection; no command is sent and nothing is signalled.
#[tokio::test]
#[cfg_attr(target_os = "macos", ignore = "M2S1-18")]
async fn s16_fabricated_handshake_pid_is_dropped() {
    for answer in [
        ServerMessage::Welcome {
            role: ClientRole::App,
            protocol_version: PROTOCOL_VERSION,
            daemon_pid: 9001,
            daemon_version: "v".into(),
        },
        ServerMessage::Incompatible {
            protocol_version: 2,
            daemon_pid: 9001,
            daemon_version: "v".into(),
            running_turns: 0,
            message: "replace me".into(),
        },
        // Even an answer that would be tried again from the right peer.
        ServerMessage::Incompatible {
            protocol_version: PROTOCOL_VERSION,
            daemon_pid: 9001,
            daemon_version: "v".into(),
            running_turns: 0,
            message: "too many clients".into(),
        },
    ] {
        let d = Daemon::new();
        let c = Client::start_checked(
            d.options(ClientRole::App),
            Arc::new(|_| {
                Ok(CheckedPeer {
                    pid: Some(42),
                    executable: "/safe/atriumd".into(),
                })
            }),
        );
        let mut p = d.accept().await;
        assert!(matches!(
            p.read().await,
            ClientMessage::Hello { replace: None, .. }
        ));
        p.refused(answer).await;
        assert_eq!(
            settled(&c).await,
            ConnectionState::Failed {
                message: "Atrium couldn't verify its daemon (/safe/atriumd)".into()
            }
        );
        p.eof().await;
    }
}

/// S16: the lock file only corroborates; one naming another process never stands in for a failed check.
#[tokio::test]
#[cfg_attr(target_os = "macos", ignore = "M2S1-18")]
async fn s16_lock_file_naming_another_process_doesnt_help() {
    let d = Daemon::new();
    std::fs::write(
        d.dir.path().join("daemon.lock"),
        serde_json::to_vec(&json!({"pid":1,"start_time":2,"pgid":1,"executable":"/safe/atriumd"}))
            .unwrap(),
    )
    .unwrap();
    let c = Client::start_checked(
        d.options(ClientRole::App),
        Arc::new(|_| Err(CheckError::Refused("/outside/atriumd".into()))),
    );
    let mut p = d.accept().await;
    p.eof().await;
    assert_eq!(
        settled(&c).await,
        ConnectionState::Failed {
            message: "Atrium couldn't verify its daemon (/outside/atriumd)".into()
        }
    );
}

/// S16: on a failed check no command is sent and `Incompatible` isn't acted on.
#[tokio::test]
#[cfg_attr(target_os = "macos", ignore = "M2S1-18")]
async fn s16_unverified_daemon_gets_no_command() {
    let d = Daemon::new();
    let c = Client::start(d.options(ClientRole::App));
    let mut peer = d.accept().await;
    peer.eof().await;
    assert_eq!(
        settled(&c).await,
        ConnectionState::Failed {
            message: atrium_client::unverified(&d.socket)
        }
    );
    assert_eq!(
        soon(c.command(DaemonCommand::ListThreads)).await,
        Err(atrium_client::CommandError::NotConnected)
    );
}

#[tokio::test]
async fn a_slow_stream_closes_once_and_does_not_stall_a_sibling() {
    use atrium_protocol::limits::{MAX_STREAM_QUEUE_BYTES, STREAM_FRAME_BYTES};
    let d = Daemon::new();
    let c = Client::start(d.options(ClientRole::Dev));
    let w = c.open_window("a");
    let h = w.handle();
    h.subscribe_workspaces();
    let mut p = d.welcome().await;
    let (slow, ()) = tokio::join!(soon(h.open_stream(terminal())), p.opened(5));
    let (fast, ()) = tokio::join!(soon(h.open_stream(terminal())), p.opened(6));
    let (mut slow, mut fast) = (slow.unwrap(), fast.unwrap());
    let frame = vec![0x80; STREAM_FRAME_BYTES];
    let capacity = MAX_STREAM_QUEUE_BYTES / STREAM_FRAME_BYTES;
    for _ in 0..=capacity {
        p.data(5, &frame).await;
        p.data(6, &frame).await;
        assert!(matches!(soon(fast.recv()).await, Some(StreamEvent::Data(bytes)) if bytes==frame));
    }
    let ClientMessage::Command {
        request_id,
        command: DaemonCommand::DetachStream { stream_id: 5 },
    } = p.read().await
    else {
        panic!("expected detach")
    };
    p.ok(request_id, json!({})).await;
    for _ in 0..capacity {
        assert!(
            matches!(soon(slow.recv_unacked()).await, Some(StreamEvent::Data(bytes)) if bytes==frame)
        );
    }
    assert_eq!(
        soon(slow.recv()).await,
        Some(StreamEvent::Closed(StreamEnd::Lagged))
    );
    assert_eq!(soon(slow.recv()).await, None);
    h.stream_input(fast.token(), b"ok").unwrap();
}

#[tokio::test]
async fn reconnect_cannot_retarget_a_token_even_when_the_wire_id_repeats() {
    let d = Daemon::new();
    let c = Client::start(d.options(ClientRole::Dev));
    let w = c.open_window("a");
    let h = w.handle();
    h.subscribe_workspaces();
    let mut p = d.welcome().await;
    let (old, ()) = tokio::join!(soon(h.open_stream(terminal())), p.opened(1));
    let mut old = old.unwrap();
    drop(p);
    assert!(matches!(
        soon(old.recv()).await,
        Some(StreamEvent::Closed(StreamEnd::Error { .. }))
    ));
    let mut p = d.welcome().await;
    let (new, ()) = tokio::join!(soon(h.open_stream(terminal())), p.opened(1));
    let mut new = new.unwrap();
    assert_ne!(old.token(), new.token());
    assert!(h.stream_input(old.token(), b"wrong").is_err());
    assert!(h.detach_stream(old.token()).is_err());
    p.data(1, b"new").await;
    assert_eq!(
        soon(new.recv()).await,
        Some(StreamEvent::Data(b"new".to_vec()))
    );
}

#[tokio::test]
async fn a_late_open_for_a_replaced_window_is_detached() {
    let d = Daemon::new();
    let c = Client::start(d.options(ClientRole::Dev));
    let w = c.open_window("a");
    let h = w.handle();
    h.subscribe_workspaces();
    let mut p = d.welcome().await;
    let missed = async {
        let ClientMessage::Command { request_id, .. } = p.read().await else {
            panic!()
        };
        let _replacement = c.open_window("a");
        p.ok(request_id, json!({"stream_id":8})).await;
        assert!(matches!(
            p.read().await,
            ClientMessage::Command {
                command: DaemonCommand::DetachStream { stream_id: 8 },
                ..
            }
        ));
    };
    let (result, ()) = tokio::join!(soon(h.open_stream(terminal())), missed);
    assert!(result.is_err());
}

#[tokio::test]
async fn s14_oversized_workspace_update_is_a_protocol_failure() {
    let d = Daemon::new();
    let c = Client::start(d.options(ClientRole::Dev));
    let w = c.open_window("a");
    w.handle().subscribe_workspaces();
    let mut p = d.welcome().await;
    p.refused(ServerMessage::WorkspaceRemoved {
        workspace_id: atrium_protocol::workspace::WorkspaceId(
            "x".repeat(atrium_protocol::limits::MAX_RESPONSE_BYTES),
        ),
    })
    .await;
    soon(async {
        let mut states = c.connection();
        let mut w = w;
        tokio::select! {
            state = states.wait_for(|s|matches!(s, ConnectionState::Failed{..})) =>
                assert!(matches!(&*state.unwrap(), ConnectionState::Failed{ message } if message.contains("control message size limit"))),
            _ = next_update(&mut w) => panic!("oversize update reached the window"),
        }
    }).await;
    p.eof().await;
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn s16_linux_requires_a_pid_even_when_the_checker_returns_ok() {
    let d = Daemon::new();
    let c = Client::start_checked(
        d.options(ClientRole::App),
        Arc::new(|_| {
            Ok(CheckedPeer {
                pid: None,
                executable: "/safe/atriumd".into(),
            })
        }),
    );
    d.accept().await.eof().await;
    assert_eq!(
        settled(&c).await,
        ConnectionState::Failed {
            message: atrium_client::unverified(std::path::Path::new("/safe/atriumd"))
        }
    );
}

/// A daemon that is exiting can still accept, and close before the client has
/// asked who is there (#76). That is nobody listening, not a refusal.
#[tokio::test]
async fn a_daemon_that_closes_before_it_is_named_is_tried_again() {
    for role in [ClientRole::App, ClientRole::Dev] {
        let d = Daemon::new();
        let c = Client::start_checked(
            d.options(role.clone()),
            Arc::new(|_| {
                Ok(CheckedPeer {
                    pid: Some(42),
                    executable: "/safe/atriumd".into(),
                })
            }),
        );
        let mut connection = c.connection();
        for _ in 0..4 {
            tokio::select! {
                peer = d.accept() => drop(peer),
                state = connection.wait_for(|s| matches!(s, ConnectionState::Failed { .. })) => {
                    panic!("{role:?}: {:?}", *state.unwrap());
                }
            }
        }
        let mut p = d.accept().await;
        assert!(matches!(p.read().await, ClientMessage::Hello { .. }));
        p.send(ServerMessage::Welcome {
            daemon_pid: 42,
            daemon_version: "current".into(),
            protocol_version: PROTOCOL_VERSION,
            role,
        })
        .await;
        assert!(matches!(
            settled(&c).await,
            ConnectionState::Connected { .. }
        ));
    }
}

fn passes() -> Result<CheckedPeer, CheckError> {
    Ok(CheckedPeer {
        pid: Some(42),
        executable: "/safe/atriumd".into(),
    })
}

/// A client whose checks answer `script`, one after another, and then pass.
/// Also returns how often it wanted to start a daemon.
fn scripted(d: &Daemon, script: Vec<Result<CheckedPeer, CheckError>>) -> (Client, Arc<AtomicU32>) {
    let starts = Arc::new(AtomicU32::new(0));
    let counted = starts.clone();
    let mut options = d.options(ClientRole::App);
    options.start_daemon = Some(Arc::new(move || {
        counted.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }));
    let script = Mutex::new(script.into_iter());
    let check = move |_: &_| script.lock().unwrap().next().unwrap_or_else(passes);
    (Client::start_checked(options, Arc::new(check)), starts)
}

/// What a daemon can answer to `Hello`, from the process that passes.
fn greetings() -> [ServerMessage; 2] {
    [
        ServerMessage::Welcome {
            role: ClientRole::App,
            protocol_version: PROTOCOL_VERSION,
            daemon_pid: 42,
            daemon_version: "current".into(),
        },
        ServerMessage::Incompatible {
            protocol_version: 2,
            daemon_pid: 42,
            daemon_version: "old".into(),
            running_turns: 0,
            message: "old".into(),
        },
    ]
}

async fn greet(p: &mut Peer, greeting: ServerMessage) {
    assert!(matches!(
        p.read().await,
        ClientMessage::Hello { replace: None, .. }
    ));
    p.send(greeting).await;
}

/// S16, #79: a daemon that is proven to have gone while it was checked is
/// nobody listening. The next one is checked from the beginning.
#[tokio::test]
async fn a_daemon_that_is_gone_when_checked_is_tried_again() {
    let [welcome, incompatible] = greetings();
    // `None`: it goes during the first check, before `Hello`.
    for greeting in [None, Some(welcome.clone()), Some(incompatible)] {
        let d = Daemon::new();
        let mut script = vec![Err(CheckError::Gone)];
        if greeting.is_some() {
            script.insert(0, passes());
        }
        let (c, starts) = scripted(&d, script);
        let mut p = d.accept().await;
        if let Some(greeting) = greeting {
            greet(&mut p, greeting).await;
        }
        // It gets nothing more, not even a subscription.
        p.eof().await;
        let mut next = d.accept().await;
        greet(&mut next, welcome.clone()).await;
        assert!(matches!(
            next.read().await,
            ClientMessage::SubscribeInbox { .. }
        ));
        assert!(matches!(
            settled(&c).await,
            ConnectionState::Connected { .. }
        ));
        assert_eq!(starts.load(Ordering::SeqCst), 1);
    }
}

/// S16: a refusal is final at both checks, also when the peer closes after
/// it. Nobody is started and nobody else is asked.
#[tokio::test]
async fn a_refusal_by_the_check_is_never_tried_again() {
    let [welcome, incompatible] = greetings();
    let full = refusal(PROTOCOL_VERSION, "too many clients");
    for greeting in [None, Some(welcome), Some(incompatible), Some(full)] {
        let d = Daemon::new();
        let mut script = vec![Err(CheckError::Refused("/outside/atriumd".into()))];
        if greeting.is_some() {
            script.insert(0, passes());
        }
        let (c, starts) = scripted(&d, script);
        let mut p = d.accept().await;
        if let Some(greeting) = greeting {
            greet(&mut p, greeting).await;
        }
        p.eof().await;
        drop(p);
        let refused = ConnectionState::Failed {
            message: "Atrium couldn't verify its daemon (/outside/atriumd)".into(),
        };
        assert_eq!(settled(&c).await, refused);
        let quiet = std::time::Duration::from_millis(200);
        assert!(
            tokio::time::timeout(quiet, d.listener.accept())
                .await
                .is_err(),
            "a refusal was tried again"
        );
        assert_eq!(c.connection_now().0, refused);
        assert_eq!(starts.load(Ordering::SeqCst), 0);
    }
}

/// A daemon that always goes during a check is met with the usual backoff,
/// whichever check it is.
#[tokio::test]
async fn a_daemon_that_always_goes_during_its_check_is_not_hammered() {
    let [welcome, _] = greetings();
    for greeting in [None, Some(welcome)] {
        let d = Daemon::new();
        let gone = || Err(CheckError::Gone);
        let script = (0..20)
            .flat_map(|_| match greeting {
                None => vec![gone()],
                Some(_) => vec![passes(), gone()],
            })
            .collect();
        let since = std::time::Instant::now();
        let (_c, _) = scripted(&d, script);
        for _ in 0..5 {
            let mut p = d.accept().await;
            if let Some(greeting) = greeting.clone() {
                greet(&mut p, greeting).await;
            }
            p.eof().await;
        }
        // 50, 100, 200 and 400 ms.
        assert!(since.elapsed() >= std::time::Duration::from_millis(750));
    }
}

/// `Incompatible` from the process that passes.
fn refusal(protocol_version: u32, message: &str) -> ServerMessage {
    ServerMessage::Incompatible {
        protocol_version,
        daemon_pid: 42,
        daemon_version: "v".into(),
        running_turns: 0,
        message: message.into(),
    }
}

/// #60: a full daemon says so to the app too, sometimes at once. The app
/// waits a little longer each time, and gets in once a place frees.
#[tokio::test]
async fn a_full_daemon_is_tried_again_with_backoff_until_a_place_frees() {
    let [welcome, _] = greetings();
    let d = Daemon::new();
    let since = std::time::Instant::now();
    let (c, starts) = scripted(&d, vec![]);
    for _ in 0..4 {
        let mut p = d.accept().await;
        greet(&mut p, refusal(PROTOCOL_VERSION, "too many clients")).await;
        p.eof().await;
    }
    let mut p = d.accept().await;
    // 50, 100, 200 and 400 ms.
    assert!(since.elapsed() >= std::time::Duration::from_millis(750));
    greet(&mut p, welcome).await;
    assert!(matches!(
        settled(&c).await,
        ConnectionState::Connected { .. }
    ));
    // As after any failed attempt: on the first, and next on the fifth.
    assert_eq!(starts.load(Ordering::SeqCst), 1);
}

/// Only the app, and only at a full daemon of its own version, is let in
/// later. Every other refusal is final.
#[tokio::test]
async fn every_other_incompatible_answer_is_never_tried_again() {
    for (role, version, message) in [
        (ClientRole::App, PROTOCOL_VERSION + 1, "too many clients"),
        (ClientRole::App, PROTOCOL_VERSION, "unverified client"),
        (ClientRole::Dev, PROTOCOL_VERSION, "too many clients"),
    ] {
        let d = Daemon::new();
        let c = Client::start_checked(d.options(role.clone()), Arc::new(|_| passes()));
        let mut p = d.accept().await;
        greet(&mut p, refusal(version, message)).await;
        p.eof().await;
        let quiet = std::time::Duration::from_millis(200);
        assert!(
            tokio::time::timeout(quiet, d.listener.accept())
                .await
                .is_err(),
            "{role:?}, {version}, {message}: tried again"
        );
        assert!(matches!(
            settled(&c).await,
            ConnectionState::Incompatible { protocol_version, message: said, .. }
                if protocol_version == version && said == message
        ));
    }
}

/// A full daemon refuses before it reads `Hello`, so it wasn't asked to stop.
#[tokio::test]
async fn a_full_daemon_is_never_reported_as_replaced() {
    let other = PROTOCOL_VERSION + 1;
    let d = Daemon::new();
    for (message, done) in [
        ("protocol version mismatch", Ok(())),
        (
            "too many clients",
            Err(atrium_client::unverified(&d.socket)),
        ),
    ] {
        let options = d.options(ClientRole::App);
        let (answer, ()) = tokio::join!(
            soon(atrium_client::replace_hello(
                &options,
                Arc::new(|_| passes()),
                StopMode::WhenIdle,
                other,
                42,
            )),
            async {
                let mut p = d.accept().await;
                assert!(matches!(
                    p.read().await,
                    ClientMessage::Hello {
                        replace: Some(StopMode::WhenIdle),
                        ..
                    }
                ));
                p.send(refusal(other, message)).await;
            }
        );
        assert_eq!(answer, done, "{message}");
    }
}

/// A request to stop isn't repeated: whoever asked decides what became of the
/// older daemon. It is never reported as done.
#[tokio::test]
async fn a_replacement_that_meets_a_daemon_that_has_gone_is_an_error() {
    let d = Daemon::new();
    let options = d.options(ClientRole::App);
    let (answer, ()) = tokio::join!(
        soon(atrium_client::replace_hello(
            &options,
            Arc::new(|_| Err(CheckError::Gone)),
            StopMode::WhenIdle,
            PROTOCOL_VERSION + 1,
            42,
        )),
        async { d.accept().await.eof().await }
    );
    assert_eq!(answer, Err(atrium_client::unverified(&d.socket)));
}

/// Replacing an older daemon asks to connect again because of a refusal it
/// saw earlier. If the connection has moved on by then, the request neither
/// cuts the newer attempt short nor retries the newer refusal, even one that
/// reads the same.
#[tokio::test]
async fn a_reconnect_meant_for_an_earlier_refusal_is_ignored() {
    let d = Daemon::new();
    let c = Client::start(d.options(ClientRole::Dev));
    let window = c.open_window("a");
    // `Daemon::welcome` expects it.
    window.handle().subscribe_workspaces();
    let refuse = async |meanwhile: Option<ConnectionVersion>| {
        let mut p = d.accept().await;
        assert!(matches!(p.read().await, ClientMessage::Hello { .. }));
        if let Some(version) = meanwhile {
            c.reconnect_from(version);
        }
        p.send(ServerMessage::Incompatible {
            protocol_version: 2,
            daemon_version: "old".into(),
            daemon_pid: 1,
            message: "old".into(),
            running_turns: 0,
        })
        .await;
        p.eof().await;
        settled(&c).await;
        c.connection_now()
    };
    let (first, earlier) = refuse(None).await;
    assert!(matches!(first, ConnectionState::Incompatible { .. }));

    // Once right behind the newer request, and once in its handshake.
    c.reconnect();
    c.reconnect_from(earlier);
    let (second, current) = refuse(Some(earlier)).await;
    assert_eq!(first, second);
    assert_ne!(earlier, current);

    c.reconnect_from(earlier);
    let quiet = std::time::Duration::from_millis(200);
    assert!(
        tokio::time::timeout(quiet, d.listener.accept())
            .await
            .is_err(),
        "a newer refusal was retried"
    );
    assert_eq!(c.connection_now(), (second, current));

    c.reconnect_from(current);
    let _peer = d.welcome().await;
    assert!(matches!(
        settled(&c).await,
        ConnectionState::Connected { .. }
    ));
}

#[tokio::test]
async fn workspace_refusal_preserves_inbox_and_threads_and_retries_on_reconnect() {
    use atrium_protocol::wire::{CommandResult, ErrorCode, ThreadId};
    let d = Daemon::new();
    let c = Client::start(d.options(ClientRole::Dev));
    let mut w = c.open_window("a");
    let h = w.handle();
    h.show_inbox(true);
    h.subscribe_workspaces();
    let (mut p, request_id) = d.subscribe().await;
    p.send(ServerMessage::Response {
        request_id,
        result: CommandResult::Err {
            code: ErrorCode::Internal,
            message: "not implemented yet".into(),
        },
    })
    .await;
    p.send(ServerMessage::InboxUpdated { items: vec![] }).await;
    let thread_id = ThreadId("thread".into());
    h.view(thread_id.clone());
    let ClientMessage::Subscribe { request_id, .. } = p.read().await else {
        panic!()
    };
    p.ok(request_id, json!({"replay_until":null})).await;
    p.send(ServerMessage::ReplayDone {
        thread_id,
        last: None,
    })
    .await;
    let mut inbox = false;
    let mut reset = false;
    soon(async {
        loop {
            let item = w.recv().await.unwrap();
            h.ack(item.seq);
            let value: serde_json::Value = serde_json::from_str(&item.json).unwrap();
            match value["type"].as_str().unwrap() {
                "inbox_updated" => inbox = true,
                "workspaces_reset" => reset = true,
                "workspaces_synced" => panic!("refused subscription was marked synced"),
                "snapshot" => break,
                _ => {}
            }
        }
    })
    .await;
    assert!(inbox && reset && matches!(settled(&c).await, ConnectionState::Connected { .. }));
    drop(p);
    let mut p = d.welcome().await;
    p.send(ServerMessage::WorkspacesSynced).await;
    assert_eq!(next_update(&mut w).await, ServerMessage::WorkspacesSynced);
}

#[tokio::test]
async fn malformed_workspace_success_fails_the_connection() {
    let d = Daemon::new();
    let c = Client::start(d.options(ClientRole::Dev));
    let w = c.open_window("a");
    w.handle().subscribe_workspaces();
    let (mut p, request_id) = d.subscribe().await;
    p.refused(ServerMessage::Response {
        request_id,
        result: atrium_protocol::wire::CommandResult::Ok {
            value: json!({"unexpected":true}),
        },
    })
    .await;
    assert!(
        matches!(&*soon(c.connection().wait_for(|s| matches!(s, ConnectionState::Failed { .. }))).await.unwrap(),
        ConnectionState::Failed {message} if message.contains("malformed"))
    );
}

async fn attached(
    h: &atrium_client::WindowHandle,
    p: &mut Peer,
    id: u32,
    name: &str,
) -> atrium_client::Stream {
    let cmd = DaemonCommand::AttachTerminal {
        terminal_id: atrium_protocol::terminal::TerminalId(name.into()),
        cols: 80,
        rows: 24,
    };
    let (stream, ()) = tokio::join!(soon(h.open_stream(cmd)), p.opened(id));
    stream.unwrap()
}

async fn read_input(p: &mut Peer, id: u32) -> Vec<u8> {
    use tokio::io::AsyncReadExt;
    let len = soon(p.0.read_u32()).await.unwrap() as usize;
    assert!((6..=5 + atrium_protocol::limits::STREAM_FRAME_BYTES).contains(&len));
    assert_eq!(soon(p.0.read_u8()).await.unwrap(), 1);
    assert_eq!(soon(p.0.read_u32()).await.unwrap(), id);
    let mut data = vec![0; len - 5];
    soon(p.0.read_exact(&mut data)).await.unwrap();
    data
}

#[tokio::test]
async fn terminal_paste_is_split_in_order_and_reports_the_exact_unaccepted_tail() {
    use atrium_protocol::limits::TERMINAL_INPUT_QUEUE_BYTES as LIMIT;
    let d = Daemon::new();
    let c = Client::start(d.options(ClientRole::Dev));
    let w = c.open_window("a");
    let h = w.handle();
    h.subscribe_workspaces();
    let mut p = d.welcome().await;
    let a = attached(&h, &mut p, 1, "a").await;
    let same = attached(&h, &mut p, 2, "a").await;
    let b = attached(&h, &mut p, 3, "b").await;
    // No await until all input is queued on this current-thread runtime.
    for _ in 0..2000 {
        h.stream_input(a.token(), b"k").unwrap();
    }
    let paste: Vec<_> = (0..LIMIT - 2000 + 13).map(|i| (i % 251) as u8).collect();
    let err = h.stream_input(a.token(), &paste).unwrap_err();
    assert!(err.to_string().contains("13 bytes"), "{err}");
    assert!(h.stream_input(same.token(), b"x").is_err());
    h.stream_input(b.token(), b"other").unwrap();
    // The other terminal's key follows the paste's first frame, not its last.
    let mut got = read_input(&mut p, 1).await;
    assert_eq!(read_input(&mut p, 3).await, b"other");
    while got.len() < LIMIT {
        got.extend(read_input(&mut p, 1).await);
    }
    assert_eq!(
        got,
        [vec![b'k'; 2000], paste[..paste.len() - 13].to_vec()].concat()
    );
    // What was written makes room again, for every attachment.
    h.stream_input(same.token(), b"x").unwrap();
    assert_eq!(read_input(&mut p, 2).await, b"x");
}

#[tokio::test]
async fn detach_drains_only_its_own_accepted_input() {
    let d = Daemon::new();
    let c = Client::start(d.options(ClientRole::Dev));
    let w = c.open_window("a");
    let h = w.handle();
    h.subscribe_workspaces();
    let mut p = d.welcome().await;
    let a = attached(&h, &mut p, 1, "a").await;
    let b = attached(&h, &mut p, 2, "b").await;
    h.stream_input(b.token(), b"other").unwrap();
    h.stream_input(a.token(), b"exit\n").unwrap();
    h.detach_stream(a.token()).unwrap();
    assert_eq!(read_input(&mut p, 1).await, b"exit\n");
    assert!(matches!(
        p.read().await,
        ClientMessage::Command {
            command: DaemonCommand::DetachStream { stream_id: 1 },
            ..
        }
    ));
    assert_eq!(read_input(&mut p, 2).await, b"other");
}

#[tokio::test]
async fn close_terminal_follows_accepted_input() {
    let d = Daemon::new();
    let c = Client::start(d.options(ClientRole::Dev));
    let w = c.open_window("a");
    let h = w.handle();
    h.subscribe_workspaces();
    let mut p = d.welcome().await;
    let a = attached(&h, &mut p, 1, "a").await;
    h.stream_input(a.token(), b"exit\n").unwrap();
    let close = c.command(DaemonCommand::CloseTerminal {
        terminal_id: atrium_protocol::terminal::TerminalId("a".into()),
    });
    let (answer, ()) = tokio::join!(biased; soon(close),async {
        assert_eq!(read_input(&mut p,1).await,b"exit\n");
        let ClientMessage::Command{request_id, command:DaemonCommand::CloseTerminal{..}} = p.read().await else {panic!()};
        p.ok(request_id,json!({})).await;
    });
    answer.unwrap();
}

#[tokio::test]
async fn stream_limit_counts_open_and_pending_attachments() {
    use atrium_protocol::limits::MAX_STREAMS_PER_CONNECTION as LIMIT;
    let d = Daemon::new();
    let c = Client::start(d.options(ClientRole::Dev));
    let w = c.open_window("a");
    let h = w.handle();
    h.subscribe_workspaces();
    let mut p = d.welcome().await;
    let mut streams = vec![];
    for id in 1..LIMIT {
        streams.push(attached(&h, &mut p, id as u32, "a").await);
    }
    let last = h.open_stream(terminal());
    let (stream, ()) = tokio::join!(biased;soon(last),async {
        let ClientMessage::Command{request_id,..}=p.read().await else {panic!()};
        assert!(matches!(soon(h.open_stream(terminal())).await,Err(atrium_client::CommandError::Rejected{code:atrium_protocol::wire::ErrorCode::LimitReached,..})));
        p.ok(request_id,json!({"stream_id":LIMIT})).await;
    });
    let _last = stream.unwrap();
    assert!(matches!(
        soon(h.open_stream(terminal())).await,
        Err(atrium_client::CommandError::Rejected {
            code: atrium_protocol::wire::ErrorCode::LimitReached,
            ..
        })
    ));
}
