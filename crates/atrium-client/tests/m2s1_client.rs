//! M2 stage 1 test stubs (contract `docs/contracts/m2-stage1.md`): Client transport (the bridge's tests are `app/src-tauri/tests/m2s1_bridge.rs`).
//!
//! The orchestrator wrote these stubs; their bodies are M2S1-09's, which
//! un-ignores each one as it implements it (contract §8).

mod support;
use atrium_client::{CheckedPeer, Client, ConnectionState, StreamEvent};
use atrium_protocol::{
    PROTOCOL_VERSION,
    terminal::StreamEnd,
    wire::{ClientMessage, ClientRole, DaemonCommand, ServerMessage},
};
use serde_json::json;
use std::sync::Arc;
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
    assert!(
        h.stream_input(
            a.token(),
            &vec![0; atrium_protocol::limits::STREAM_FRAME_BYTES + 1]
        )
        .is_err()
    );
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
    p.data(9, &vec![0; atrium_protocol::limits::STREAM_FRAME_BYTES + 1])
        .await;
    soon(
        c.connection()
            .wait_for(|s| matches!(s, ConnectionState::Failed { .. })),
    )
    .await
    .unwrap();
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
        p.send(answer).await;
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
        Arc::new(|_| Err("/outside/atriumd".into())),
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
    p.send(ServerMessage::WorkspaceRemoved {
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
                assert!(matches!(&*state.unwrap(), ConnectionState::Failed{ message } if message.contains("size"))),
            _ = next_update(&mut w) => panic!("oversize update reached the window"),
        }
    }).await;
    p.eof().await;
}
