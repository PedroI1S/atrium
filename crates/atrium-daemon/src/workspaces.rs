//! Workspaces and roots, `SubscribeWorkspaces`, worktree threads' locations,
//! and M2 stage 1 recovery (contract `m2-stage1.md` §3.4, S2, S13, S14).
//!
//! **M2S1-07a's.** The call sites in `lib.rs`, `commands.rs` and `server.rs`
//! are the contract skeleton's; everything here is a stub until then.

use std::sync::Arc;

use atrium_protocol::wire::{DaemonCommand, LocationRequest};
use serde_json::Value;

use crate::conn::Conn;
use crate::{Failure, Inner, StartError, not_implemented};

const TASK: &str = "M2S1-07a";

/// `AddWorkspace`, `UpdateWorkspace`, `AddRoot`, `RemoveRoot`,
/// `RemoveWorkspace`, `GetConfig`, `TrustConfig`.
pub(crate) async fn command(inner: &Arc<Inner>, command: DaemonCommand) -> Result<Value, Failure> {
    let _ = (inner, command);
    Err(not_implemented(TASK))
}

/// `ClientMessage::SubscribeWorkspaces` (§3.4): answers, then streams the
/// snapshot under the hub's lock, then `WorkspacesSynced`.
pub(crate) fn subscribe(inner: &Arc<Inner>, conn: &Arc<Conn>, request_id: u64) {
    let _ = inner;
    let (code, message) = not_implemented(TASK);
    conn.err(request_id, code, message);
}

/// `StartThread` with a location other than Home: resolves (or creates) the
/// worktree, then starts the thread there (`sessions.rs`).
pub(crate) async fn start_in(
    inner: &Arc<Inner>,
    location: LocationRequest,
) -> Result<Value, Failure> {
    let _ = (inner, location);
    Err(not_implemented(TASK))
}

/// At start, after M1's recovery and before any client is accepted:
/// processes, operations, worktree intents, lock files, orphan logs,
/// discovery (M2S1-07a requirement 6). A no-op until then.
pub(crate) async fn recover(inner: &Arc<Inner>) -> Result<(), StartError> {
    let _ = inner;
    Ok(())
}
