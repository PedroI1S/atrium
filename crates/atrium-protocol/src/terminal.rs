//! Terminals and byte streams (M2 stage 1 contract §3.3, §3.4, S10).
//!
//! **Contract (`docs/contracts/m2-stage1.md`).** Workers implement against
//! these types and never edit them; changes go through
//! `docs/agents/change-requests.md`.

use serde::{Deserialize, Serialize};

use crate::thread::{Cleanup, ThreadId};
use crate::workspace::WorktreeId;

/// `term_` + 16 lowercase hex digits.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(specta::Type))]
#[serde(transparent)]
pub struct TerminalId(pub String);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(specta::Type))]
pub struct TerminalSummary {
    pub terminal_id: TerminalId,
    pub worktree_id: WorktreeId,
    pub thread_id: Option<ThreadId>,
    pub state: TerminalState,
    pub created_at_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(specta::Type))]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum TerminalState {
    Running,
    Closing,
    Exited {
        code: Option<i32>,
        end: TerminalEnd,
        cleanup: Cleanup,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(specta::Type))]
#[serde(rename_all = "snake_case")]
pub enum TerminalEnd {
    ShellExited,
    Closed,
    WorktreeRemoved,
    DaemonStopped,
    DaemonRestarted,
}

/// Why a stream ended (`ServerMessage::StreamClosed`). No frame of the
/// stream follows it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(specta::Type))]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum StreamEnd {
    Detached,
    TerminalExited,
    OutputEnded,
    Lagged,
    Error { message: String },
}

/// The value of `OpenCheckOutput` and `AttachTerminal`. Stream ids are per
/// connection and never reused.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(specta::Type))]
pub struct StreamOpened {
    pub stream_id: u32,
}
