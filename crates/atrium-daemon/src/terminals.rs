//! Terminals: open, resize, close, natural exit, recovery (contract
//! `m2-stage1.md` §3.4, S10, S13).
//!
//! **M2S1-07b's.** The call sites in `lib.rs` and `commands.rs` are the
//! contract skeleton's; everything here is a stub until then.

use std::sync::Arc;

use atrium_protocol::wire::DaemonCommand;
use serde_json::Value;

use crate::{Failure, Inner, StartError, not_implemented};

/// `OpenTerminal`, `ResizeTerminal`, `CloseTerminal`.
pub(crate) async fn command(inner: &Arc<Inner>, command: DaemonCommand) -> Result<Value, Failure> {
    let _ = (inner, command);
    Err(not_implemented("M2S1-07b"))
}

/// At start, after `workspaces::recover`: terminal records left `Running`
/// end `DaemonRestarted`. A no-op until then.
pub(crate) async fn recover(inner: &Arc<Inner>) -> Result<(), StartError> {
    let _ = inner;
    Ok(())
}

/// When the daemon stops: closes every terminal (`Pty::close`), ending them
/// `DaemonStopped`. A no-op until then.
pub(crate) async fn stop_all(inner: &Arc<Inner>) {
    let _ = inner;
}
