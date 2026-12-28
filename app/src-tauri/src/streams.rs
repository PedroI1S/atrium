//! The webview supplies a channel for one attachment. Resolve its owner
//! from the calling window on every invoke, including detach and ack.
use atrium_client::{CommandError, StreamEvent, WindowHandle};
use atrium_protocol::wire::DaemonCommand;
use tauri::ipc::{Channel, InvokeResponseBody};

use crate::bridge::{Bridge, CommandFailure, deadline};

impl Bridge {
    fn caller(&self, label: &str) -> Result<WindowHandle, CommandFailure> {
        self.client()
            .window(label)
            .ok_or_else(|| CommandError::NotConnected.into())
    }
    pub async fn open_stream(
        &self,
        label: &str,
        command: DaemonCommand,
        channel: Channel<InvokeResponseBody>,
    ) -> Result<u64, CommandFailure> {
        let window = self.caller(label)?;
        let mut stream = tokio::time::timeout(deadline(&command), window.open_stream(command))
            .await
            .map_err(|_| CommandError::UnknownOutcome)??;
        let token = stream.token();
        tokio::spawn(async move {
            while let Some(event) = stream.recv_unacked().await {
                let body = match event {
                    StreamEvent::Data(bytes) => InvokeResponseBody::Raw(bytes),
                    StreamEvent::InputDropped(bytes) => InvokeResponseBody::Json(
                        serde_json::json!({"type":"stream_input_dropped","bytes":bytes})
                            .to_string(),
                    ),
                    StreamEvent::Closed(reason) => InvokeResponseBody::Json(
                        serde_json::json!({"type":"stream_closed","reason":reason}).to_string(),
                    ),
                };
                if channel.send(body).is_err() {
                    break;
                }
            }
        });
        Ok(token)
    }
    pub fn input(&self, label: &str, token: u64, bytes: &[u8]) -> Result<(), CommandFailure> {
        self.caller(label)?
            .stream_input(token, bytes)
            .map_err(Into::into)
    }
    pub fn detach_stream(&self, label: &str, token: u64) -> Result<(), CommandFailure> {
        self.caller(label)?.detach_stream(token).map_err(Into::into)
    }
}
