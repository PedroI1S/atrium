//! Worktrees: refresh, creation, removal, base, diffs and commit info
//! (contract `m2-stage1.md` §3.4, S7, S9, S18).
//!
//! **M2S1-07a's.** A stub until then.

use std::sync::Arc;

use atrium_protocol::wire::DaemonCommand;
use serde_json::Value;

use crate::{Failure, Inner, not_implemented};

/// `RefreshWorktree`, `CreateWorktree`, `RemoveWorktree`, `SetWorktreeBase`,
/// `GetDiff`, `GetFileDiff`, `GetCommitInfo`.
pub(crate) async fn command(inner: &Arc<Inner>, command: DaemonCommand) -> Result<Value, Failure> {
    let _ = (inner, command);
    Err(not_implemented("M2S1-07a"))
}

// Stage B owns these hooks and the state behind them.
#[derive(Default)]
pub(crate) struct State {}
pub(crate) async fn recover(_inner: &Arc<Inner>) -> Result<(), crate::StartError> {
    Ok(())
}
pub(crate) async fn recover_locks(_inner: &Arc<Inner>) -> Result<(), crate::StartError> {
    Ok(())
}
pub(crate) async fn stop_all(_inner: &Arc<Inner>) {}

/// B supplies the same creation path to C's sessions::start_in.
/// Return the durable Creating summary. C must wait for Ready outside
/// the command reader and recheck under Edit before launching.
#[allow(dead_code)]
pub(crate) async fn create_for_session(
    _inner: &Arc<Inner>,
    _workspace: atrium_protocol::workspace::WorkspaceId,
    _root: atrium_protocol::workspace::RootId,
    _name: String,
    _base: Option<String>,
) -> Result<atrium_protocol::workspace::WorktreeSummary, Failure> {
    Err(not_implemented("M2S1-07a"))
}
