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

// Stage C owns these hooks and the state behind them.
#[derive(Default)]
pub(crate) struct State {}
pub(crate) async fn recover(_inner: &Arc<Inner>) -> Result<(), crate::StartError> {
    Ok(())
}
pub(crate) async fn sweep_logs(_inner: &Arc<Inner>) -> Result<(), crate::StartError> {
    Ok(())
}
pub(crate) fn unlink_logs(_inner: &Inner, _dirs: Vec<std::path::PathBuf>) {}
pub(crate) fn settings_changed(_inner: &Inner, _ws: &atrium_core::WorkspaceRecord) {}
pub(crate) fn wake(_inner: &Inner) {}
pub(crate) async fn stop_all(_inner: &Arc<Inner>) {}

/// After discovery, before the socket opens. C can restore the newest
/// run summaries here and install the runner's storage wakeup.
pub(crate) async fn ready(_inner: &Arc<Inner>) -> Result<(), crate::StartError> {
    Ok(())
}

/// Called under the hub lock. Pure decision only, no I/O or locks.
pub(crate) fn should_notify(
    _feed: &crate::hub::WorkspaceFeed,
    _previous: &atrium_protocol::thread::ThreadSummary,
    _next: &atrium_protocol::thread::ThreadSummary,
    _focused: bool,
    _last_ms: Option<u64>,
    _now_ms: u64,
) -> bool {
    false
}
