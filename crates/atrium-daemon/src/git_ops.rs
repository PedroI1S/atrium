//! Commit, push, pull requests and merges as asynchronous operations
//! (contract `m2-stage1.md` §3.4, S3–S6, S13, S14).
//!
//! **M2S1-07a's.** A stub until then.

use std::sync::Arc;

use atrium_protocol::wire::DaemonCommand;
use serde_json::Value;

use crate::{Failure, Inner, not_implemented};

/// `Commit`, `PreparePush`, `Push`, `CreatePullRequest`, `PrepareMerge`,
/// `Merge`, `CancelGitOperation`.
pub(crate) async fn command(inner: &Arc<Inner>, command: DaemonCommand) -> Result<Value, Failure> {
    let _ = (inner, command);
    Err(not_implemented("M2S1-07a"))
}
