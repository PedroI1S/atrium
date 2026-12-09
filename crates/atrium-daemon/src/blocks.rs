//! Safety blocks: recording, what each stops, acknowledgment (contract
//! `m2-stage1.md` S13).
//!
//! **M2S1-07a's.** A stub until then.

use std::sync::Arc;

use atrium_protocol::wire::DaemonCommand;
use serde_json::Value;

use crate::{Failure, Inner, not_implemented};

/// `AcknowledgeBlock`.
pub(crate) async fn command(inner: &Arc<Inner>, command: DaemonCommand) -> Result<Value, Failure> {
    let _ = (inner, command);
    Err(not_implemented("M2S1-07a"))
}
