//! Atrium contract types (PLAN §3.1–§3.4, §3.12).
//!
//! **Contract, M1 revision 3 (frozen, D-051, `docs/contracts/m1.md`).** Workers
//! implement against these types and never edit them; changes go through
//! `docs/agents/change-requests.md`. M1-12 may add TS-export derives only.
//!
//! - [`agent`]: the normalized event stream every agent adapter produces,
//!   and the commands a session accepts.
//! - [`policy`]: enforcement descriptors, rules, presets, hard-deny defaults.
//! - [`thread`]: thread states, summaries and the inbox.
//! - [`wire`]: the daemon socket framing, roles, handshake, replay, commands.
//! - [`limits`]: every byte, count and time limit.
//!
//! **M2 stage 1 contract (`docs/contracts/m2-stage1.md` §3).** Added for the
//! move-in, with the same rules:
//! - [`workspace`]: workspaces, roots, worktrees, blocks.
//! - [`git`]: status, diffs, commit, push, PRs, merge.
//! - [`checks`]: check runs.
//! - [`terminal`]: terminals and byte streams.

pub mod agent;
pub mod checks;
pub mod git;
pub mod limits;
pub mod policy;
pub mod terminal;
pub mod thread;
pub mod wire;
pub mod workspace;

/// Bumped on any breaking change to the modules above. App and daemon ship
/// together; a mismatch is `Incompatible`.
/// 3: M2 stage 1 (workspaces, git, checks, terminals, client stream frames).
pub const PROTOCOL_VERSION: u32 = 3;
