//! Byte streams over `FrameKind::Stream` in both directions, and the lane
//! schedule (contract `m2-stage1.md` §3.4, S14).
//!
//! **M2S1-07b's.** A stub until then.

use std::sync::Arc;

use atrium_protocol::wire::DaemonCommand;
use serde_json::Value;

use crate::conn::Conn;
use crate::{Failure, Inner, not_implemented};

/// `OpenCheckOutput`, `AttachTerminal`, `DetachStream`.
pub(crate) async fn command(
    inner: &Arc<Inner>,
    conn: &Arc<Conn>,
    command: DaemonCommand,
) -> Result<Value, Failure> {
    let _ = (inner, conn, command);
    Err(not_implemented("M2S1-07b"))
}
