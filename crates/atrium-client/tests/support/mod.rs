//! Small protocol-3 peer shared by client and app integration tests.
use atrium_client::{Client, ClientOptions, ConnectionState};
use atrium_protocol::{
    PROTOCOL_VERSION,
    wire::{ClientMessage, ClientRole, CommandResult, DaemonCommand, ServerMessage},
};
use serde_json::{Value, json};
use std::{fs, os::unix::fs::PermissionsExt, path::PathBuf, time::Duration};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{UnixListener, UnixStream},
};

pub async fn soon<T>(future: impl Future<Output = T>) -> T {
    tokio::time::timeout(Duration::from_secs(10), future)
        .await
        .expect("scripted peer timed out")
}
pub struct Daemon {
    pub dir: tempfile::TempDir,
    pub socket: PathBuf,
    pub listener: UnixListener,
}
impl Daemon {
    pub fn new() -> Self {
        let dir = tempfile::tempdir_in("/tmp").unwrap();
        fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700)).unwrap();
        let socket = dir.path().join("daemon.sock");
        let listener = UnixListener::bind(&socket).unwrap();
        Self {
            dir,
            socket,
            listener,
        }
    }
    pub fn options(&self, role: ClientRole) -> ClientOptions {
        assert_eq!(self.socket.parent(), Some(self.dir.path()));
        ClientOptions {
            role,
            socket: self.socket.clone(),
            name: "script".into(),
            start_daemon: None,
        }
    }
    pub async fn accept(&self) -> Peer {
        Peer(soon(self.listener.accept()).await.unwrap().0)
    }
    pub async fn welcome(&self) -> Peer {
        let (mut p, request_id) = self.subscribe().await;
        p.ok(request_id, json!({})).await;
        p
    }
    pub async fn subscribe(&self) -> (Peer, u64) {
        let mut p = self.accept().await;
        assert!(matches!(
            p.read().await,
            ClientMessage::Hello {
                role: ClientRole::Dev,
                replace: None,
                ..
            }
        ));
        p.send(ServerMessage::Welcome {
            daemon_pid: 1,
            daemon_version: "current".into(),
            protocol_version: PROTOCOL_VERSION,
            role: ClientRole::Dev,
        })
        .await;
        let ClientMessage::SubscribeInbox { request_id } = p.read().await else {
            panic!()
        };
        p.ok(request_id, json!({"threads":[],"inbox":[]})).await;
        let ClientMessage::SubscribeWorkspaces { request_id } = p.read().await else {
            panic!()
        };
        (p, request_id)
    }
}
pub struct Peer(pub UnixStream);
impl Peer {
    pub async fn read(&mut self) -> ClientMessage {
        let len = soon(self.0.read_u32()).await.unwrap();
        assert_eq!(soon(self.0.read_u8()).await.unwrap(), 0);
        let mut bytes = vec![0; len as usize - 1];
        soon(self.0.read_exact(&mut bytes)).await.unwrap();
        serde_json::from_slice(&bytes).unwrap()
    }
    pub async fn send(&mut self, message: ServerMessage) {
        let bytes = serde_json::to_vec(&message).unwrap();
        self.frame(0, &bytes).await
    }
    pub async fn frame(&mut self, kind: u8, bytes: &[u8]) {
        self.write_frame(kind, bytes).await.unwrap();
    }
    /// Sends a frame the client must refuse. It can close as soon as it has
    /// read the length, before the body is written, so a closed connection
    /// is not an error here (and only here). Returns whether that happened.
    pub async fn refused_frame(&mut self, kind: u8, bytes: &[u8]) -> bool {
        let Err(error) = self.write_frame(kind, bytes).await else {
            return false;
        };
        assert!(
            matches!(
                error.kind(),
                std::io::ErrorKind::BrokenPipe | std::io::ErrorKind::ConnectionReset
            ),
            "{error}"
        );
        true
    }
    pub async fn refused(&mut self, message: ServerMessage) {
        self.refused_frame(0, &serde_json::to_vec(&message).unwrap())
            .await;
    }
    async fn write_frame(&mut self, kind: u8, bytes: &[u8]) -> std::io::Result<()> {
        let mut out = (bytes.len() as u32 + 1).to_be_bytes().to_vec();
        out.push(kind);
        out.extend_from_slice(bytes);
        soon(self.0.write_all(&out)).await
    }
    pub async fn data(&mut self, id: u32, bytes: &[u8]) {
        self.frame(1, &[&id.to_be_bytes()[..], bytes].concat())
            .await
    }
    pub async fn ok(&mut self, request_id: u64, value: Value) {
        self.send(ServerMessage::Response {
            request_id,
            result: CommandResult::Ok { value },
        })
        .await
    }
    pub async fn opened(&mut self, id: u32) {
        let ClientMessage::Command {
            request_id,
            command,
        } = self.read().await
        else {
            panic!()
        };
        assert!(matches!(
            command,
            DaemonCommand::AttachTerminal { .. } | DaemonCommand::OpenCheckOutput { .. }
        ));
        self.ok(request_id, json!({"stream_id":id})).await
    }
    pub async fn eof(&mut self) {
        assert_eq!(soon(self.0.read(&mut [0])).await.unwrap(), 0)
    }
}
pub async fn settled(client: &Client) -> ConnectionState {
    soon(
        client
            .connection()
            .wait_for(|s| !matches!(s, ConnectionState::Connecting { .. })),
    )
    .await
    .unwrap()
    .clone()
}
pub fn terminal() -> DaemonCommand {
    DaemonCommand::AttachTerminal {
        terminal_id: atrium_protocol::terminal::TerminalId("term_1234567890123456".into()),
        cols: 80,
        rows: 24,
    }
}
