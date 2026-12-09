//! Check runs: the daemon's `RunSink`, trust, automatic runs and the inbox
//! (contract `m2-stage1.md` §3.4, S2, S8, S12, S15).
//!
//! **M2S1-07a's.** A stub until then.

use std::sync::Arc;

use atrium_protocol::wire::DaemonCommand;
use serde_json::Value;

use crate::{Failure, Inner, not_implemented};

/// `RunChecks`, `CancelCheckRun`, `ListCheckRuns`.
pub(crate) async fn command(inner: &Arc<Inner>, command: DaemonCommand) -> Result<Value, Failure> {
    let _ = (inner, command);
    Err(not_implemented("M2S1-07a"))
}
