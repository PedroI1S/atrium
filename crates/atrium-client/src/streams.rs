//! A stream belongs to a particular generation of a window. Its local
//! token is the open request number, unique even across reconnects.
use crate::{CommandError, WindowHandle};
use atrium_protocol::{
    limits::{
        MAX_STREAM_QUEUE_BYTES, MAX_STREAMS_PER_CONNECTION, STREAM_FRAME_BYTES,
        TERMINAL_INPUT_QUEUE_BYTES,
    },
    terminal::{StreamEnd, TerminalId},
    wire::{DaemonCommand, ErrorCode},
};
use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex, PoisonError};
use tokio::sync::{Notify, mpsc, oneshot};

#[derive(Debug, PartialEq, Eq)]
pub enum StreamEvent {
    Data(Vec<u8>),
    InputDropped(u64),
    Closed(StreamEnd),
}

pub struct Stream {
    window: WindowHandle,
    token: u64,
    rx: mpsc::UnboundedReceiver<StreamEvent>,
}

impl Stream {
    pub fn token(&self) -> u64 {
        self.token
    }
    pub async fn recv(&mut self) -> Option<StreamEvent> {
        let item = self.recv_unacked().await?;
        self.window.ack_stream(self.token, 1);
        Some(item)
    }
    /// A bridge acknowledges after the webview has consumed these bytes.
    pub async fn recv_unacked(&mut self) -> Option<StreamEvent> {
        self.rx.recv().await
    }
}

impl Drop for Stream {
    fn drop(&mut self) {
        let _ = self.window.detach_stream(self.token);
    }
}

pub(crate) fn invalid(message: &str) -> CommandError {
    CommandError::Rejected {
        code: ErrorCode::Invalid,
        message: message.into(),
    }
}

impl WindowHandle {
    pub async fn open_stream(&self, command: DaemonCommand) -> Result<Stream, CommandError> {
        let terminal = match &command {
            DaemonCommand::AttachTerminal { terminal_id, .. } => Some(terminal_id.clone()),
            DaemonCommand::OpenCheckOutput { .. } => None,
            _ => return Err(invalid("expected a stream command")),
        };
        let (tx, rx) = mpsc::unbounded_channel();
        let (reply, answer) = oneshot::channel();
        let token = self.shared.with(|s| {
            s.open_stream(
                &self.label,
                self.generation,
                command,
                reply,
                Route {
                    generation: self.generation,
                    terminal,
                    tx,
                    outstanding: VecDeque::new(),
                    bytes: 0,
                },
            )
        })?;
        // Dropping the future also closes the receiver. A late response is
        // detached by the reader, before it can forward the first byte.
        let stream = Stream {
            window: self.clone(),
            token,
            rx,
        };
        answer.await.unwrap_or(Err(CommandError::UnknownOutcome))?;
        Ok(stream)
    }
    pub fn stream_input(&self, token: u64, bytes: &[u8]) -> Result<(), CommandError> {
        self.shared
            .with(|s| s.stream_input(self.generation, token, bytes))
    }
    pub fn detach_stream(&self, token: u64) -> Result<(), CommandError> {
        self.shared
            .with(|s| s.detach_stream(self.generation, token))
    }
    pub fn ack_stream(&self, token: u64, count: usize) {
        self.shared
            .with(|s| s.streams.ack(self.generation, token, count));
    }
}

pub(crate) struct Route {
    pub generation: u64,
    pub terminal: Option<TerminalId>,
    pub tx: mpsc::UnboundedSender<StreamEvent>,
    outstanding: VecDeque<usize>,
    bytes: usize,
}

#[derive(Default)]
pub(crate) struct Streams {
    // At most MAX_STREAMS_PER_CONNECTION entries. The key is connection-local.
    pub routes: HashMap<u32, (u64, Route)>,
    pub input: Option<Arc<Inputs>>,
}

impl Streams {
    pub fn owned(&self, generation: u64, token: u64) -> Result<u32, CommandError> {
        self.routes
            .iter()
            .find_map(|(&id, (key, r))| (*key == token && r.generation == generation).then_some(id))
            .ok_or_else(|| invalid("no such stream in this window"))
    }
    fn ack(&mut self, generation: u64, token: u64, count: usize) {
        if let Ok(id) = self.owned(generation, token)
            && let Some((_, r)) = self.routes.get_mut(&id)
        {
            for size in r.outstanding.drain(..count.min(r.outstanding.len())) {
                r.bytes -= size;
            }
        }
    }
    /// Charge even empty frames for queue overhead. A stalled webview must
    /// never block the connection reader or bypass the byte limit.
    pub fn deliver(&mut self, id: u32, event: StreamEvent) -> bool {
        let Some((_, r)) = self.routes.get_mut(&id) else {
            return true;
        };
        if matches!(event, StreamEvent::Closed(_)) {
            let _ = r.tx.send(event);
            self.routes.remove(&id);
            return true;
        }
        let size = match &event {
            StreamEvent::Data(data) => data.len().max(64),
            _ => 64,
        };
        if r.bytes + size > MAX_STREAM_QUEUE_BYTES {
            let _ = r.tx.send(StreamEvent::Closed(StreamEnd::Lagged));
            self.routes.remove(&id);
            return false;
        }
        r.bytes += size;
        r.outstanding.push_back(size);
        r.tx.send(event).is_ok()
    }
}

/// Terminal input accepted and not yet written (S10). One buffer per stream,
/// however many single keystrokes fill it, so the limit in bytes also bounds
/// the memory. Attachments to the same terminal share its budget.
struct Buffer {
    id: u32,
    terminal: TerminalId,
    bytes: VecDeque<u8>,
}

#[derive(Default)]
pub(crate) struct Inputs {
    buffers: Mutex<VecDeque<Buffer>>,
    pub ready: Notify,
}

/// Whose input a control frame must follow.
pub(crate) enum Drain {
    Stream(u32),
    Terminal(TerminalId),
}

impl Inputs {
    /// Queues what fits. `InputFull` says how many bytes at the end were not.
    pub fn push(&self, id: u32, terminal: &TerminalId, bytes: &[u8]) -> Result<(), CommandError> {
        if bytes.is_empty() {
            return Ok(());
        }
        let mut buffers = self.buffers.lock().unwrap_or_else(PoisonError::into_inner);
        let used: usize = buffers
            .iter()
            .filter(|b| &b.terminal == terminal)
            .map(|b| b.bytes.len())
            .sum();
        let accepted = bytes.len().min(TERMINAL_INPUT_QUEUE_BYTES - used);
        if accepted != 0 {
            if let Some(b) = buffers.iter_mut().find(|b| b.id == id) {
                b.bytes.extend(&bytes[..accepted]);
            } else {
                if buffers.len() >= MAX_STREAMS_PER_CONNECTION {
                    return Err(CommandError::InputFull {
                        unaccepted: bytes.len(),
                    });
                }
                buffers.push_back(Buffer {
                    id,
                    terminal: terminal.clone(),
                    bytes: VecDeque::from(bytes[..accepted].to_vec()),
                });
            }
            self.ready.notify_one();
        }
        if accepted == bytes.len() {
            Ok(())
        } else {
            Err(CommandError::InputFull {
                unaccepted: bytes.len() - accepted,
            })
        }
    }

    /// The next frame, or with `drain` only one that a detach or a close has
    /// to follow. A stream with more to send goes behind the others, so a
    /// long paste doesn't hold up another terminal's keys. The socket writer
    /// is the only caller, and the lock is never held across a write.
    pub fn pop(&self, drain: Option<&Drain>) -> Option<Vec<u8>> {
        let mut buffers = self.buffers.lock().unwrap_or_else(PoisonError::into_inner);
        let pos = buffers.iter().position(|b| match drain {
            None => true,
            Some(Drain::Stream(id)) => b.id == *id,
            Some(Drain::Terminal(t)) => &b.terminal == t,
        })?;
        let mut b = buffers.remove(pos)?;
        let n = b.bytes.len().min(STREAM_FRAME_BYTES);
        let frame = crate::codec::stream(b.id, &b.bytes.make_contiguous()[..n]);
        b.bytes.drain(..n);
        if !b.bytes.is_empty() {
            buffers.push_back(b);
        }
        Some(frame)
    }
}
