//! Atrium's domain (PLAN §3.3, §3.4, §3.12; contract §5, §7–§9, §13).
//!
//! **Contract, M1 revision 3 (frozen, D-051, `docs/contracts/m1.md`).** This file and
//! `schema/` are the orchestrator's. Each module directory is owned by one
//! task, which implements the items this file names and may add private code
//! freely, but never changes the public items listed here:
//!
//! | Module | Task | Implements |
//! |---|---|---|
//! | [`store`] | M1-02 | [`Store`] as `store::SqliteStore` |
//! | [`policy`] | M1-03 | [`PolicyEngine`], [`ApprovalLedger`], `policy::SessionGate` ([`atrium_agents::ToolGate`]), `policy::canonical_input`, `policy::parse_command` |
//! | [`attention`] | M1-04 | `attention::next_state`, `attention::rank_inbox`, `attention::should_notify` |
//! | [`history`] | M1-11 | `history::reconstruct_message`, `history::Redactor`, `history::export_thread`, `history::create_export_file` |
//!
//! Snapshot scheduling (once a day over [`Store::snapshot`]) is the daemon's (M1-05).
//!
//! **M2 stage 1 (contract `m2-stage1.md` §2, §3.6).** Same rules; this file,
//! `schema/0002_workspaces.sql` and `policy::gate::SessionGateConfig`'s
//! fields are the orchestrator's:
//!
//! | Module | Task | Implements |
//! |---|---|---|
//! | [`store`] | M2S1-05 | [`WorkspaceStore`] (`Store::workspaces`), registering and applying migration 0002 |
//! | [`policy`] | M2S1-06 | S1 (presets for workspace threads) |
//! | [`attention`] | M2S1-08 | `InboxReason::ChecksFailed` |

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use atrium_agents::{ApprovalTicket, BoxFuture, ToolCheck};
use atrium_host::supervise::{ProcessId, ProcessIdentity, ProcessOwner};
use atrium_protocol::agent::{AgentEventEnvelope, ApprovalDecision, Provider};
use atrium_protocol::checks::{CheckRunId, CheckRunSummary, RunConfig};
use atrium_protocol::git::GitOpSummary;
use atrium_protocol::policy::{
    EnforcementDescriptor, PolicyContext, Preset, Rule, RuleId, RuleScope,
};
use atrium_protocol::terminal::{TerminalId, TerminalState};
use atrium_protocol::thread::{Cleanup, Location, ThreadId, ThreadSummary};
use atrium_protocol::wire::{EventId, StoredEvent};
use atrium_protocol::workspace::{
    BaseRef, Block, BlockId, BranchDeletion, RootId, WorkspaceId, WorkspaceSettings, WorktreeId,
    WorktreeKind, WorktreeState,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;

pub mod attention;
pub mod history;
pub mod policy;
pub mod store;

// ---------------------------------------------------------------------------
// Store (contract §7)
// ---------------------------------------------------------------------------

#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    /// Free space fell below `limits::MIN_FREE_DISK_BYTES`; writes are refused
    /// until it recovers.
    #[error("storage is full ({free_bytes} bytes free)")]
    ReadOnly { free_bytes: u64 },
    #[error("unknown thread {0:?}")]
    UnknownThread(ThreadId),
    /// A migration failed and was rolled back; the daemon must not start.
    #[error("migration {version} failed: {message}")]
    Migration { version: u32, message: String },
    /// Over `limits::MAX_EVENT_BYTES`; nothing in the batch is stored.
    #[error("event too large ({bytes} bytes)")]
    EventTooLarge { bytes: usize },
    /// The batch is for an incarnation that is no longer the thread's
    /// current one; nothing is stored.
    #[error("incarnation {got} is not current ({current})")]
    StaleIncarnation { got: u32, current: u32 },
    #[error("sqlite: {0}")]
    Sqlite(String),
    #[error("io: {0}")]
    Io(#[from] std::io::Error),
    /// M2 stage 1 (S13): a removal refused while something belongs to it.
    #[error("busy: {0}")]
    Busy(String),
}

pub type StoreResult<T> = Result<T, StoreError>;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewThread {
    pub provider: Provider,
    pub model: Option<String>,
    pub effort: Option<String>,
    pub preset: Preset,
    pub location: Location,
    pub title: String,
}

/// Inputs to the thread state machine that aren't agent events.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Signal {
    /// The provider process for this incarnation is being started.
    Starting,
    /// The provider process exited (after its closing events were stored).
    Exited { code: Option<i32> },
    /// The daemon restarted and found this incarnation's process.
    Recovered { cleanup: Cleanup },
    /// The store went read-only while a turn ran.
    StorageReadOnly,
    /// The user asked the session to stop (`Shutdown`, `ArchiveThread`), so
    /// the exit that follows is `Ended`, whatever its exit code.
    Stopped,
}

/// What is still open in an incarnation: what the closing events are built
/// from, without reading the history. `requests` are the requests whose
/// `ApprovalRequested`/`QuestionAsked` was stored and whose `RequestResolved`
/// wasn't (`event_opened = 1 AND event_closed = 0`), whatever the ledger
/// status. A ledger row whose opening event never got stored (a crash
/// between the two) is not open: `expire_all` expires it and no event is
/// written for it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct OpenItems {
    /// `(message_id, kind)`; `chars`/`deltas`/`sha256` come from the store.
    pub messages: Vec<OpenMessage>,
    pub tool_calls: Vec<String>,
    pub requests: Vec<String>,
    pub turn: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenMessage {
    pub message_id: String,
    pub kind: atrium_protocol::agent::MessageKind,
    pub chars: u64,
    pub deltas: u64,
    pub sha256: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StorageStatus {
    Ok { free_bytes: u64 },
    ReadOnly { free_bytes: u64 },
}

/// The daemon's only persistence. One writer task; every write method is one
/// SQLite transaction that updates the events and every projection it
/// touches together.
pub trait Store: Send + Sync {
    fn create_thread(&self, new: NewThread) -> BoxFuture<'_, StoreResult<ThreadSummary>>;

    /// Starts the next incarnation (the first is 1) and records the process
    /// once known. Returns the new incarnation.
    fn begin_incarnation(&self, thread: &ThreadId) -> BoxFuture<'_, StoreResult<u32>>;
    fn set_process(
        &self,
        thread: &ThreadId,
        incarnation: u32,
        process: Option<ProcessIdentity>,
    ) -> BoxFuture<'_, StoreResult<()>>;

    /// Appends one adapter batch for `(thread, incarnation)`, sets the
    /// envelopes' `incarnation`, assigns `EventId`s, and updates the thread
    /// (state via `attention::next_state`, attention fields), session, turn
    /// and open-item projections in the same transaction. A
    /// `MessageCompleted` is checked against the open message's
    /// chars/deltas/hash; a mismatch is stored as given but logged as an
    /// integrity error.
    ///
    /// - A batch for an incarnation that isn't the thread's current one is
    ///   rejected (`StaleIncarnation`).
    /// - The store never changes `requests.status`: the ledger owns it. A
    ///   stored `RequestResolved` only sets `requests.event_closed`.
    /// - While read-only, a batch made only of closing events
    ///   (`MessageCompleted`, `ToolCallFinished`, `RequestResolved`,
    ///   `TurnCompleted`, `Error`, `SessionEnded`) is still accepted, so turns
    ///   can be closed; anything else is `ReadOnly`.
    fn append(
        &self,
        thread: &ThreadId,
        incarnation: u32,
        events: Vec<AgentEventEnvelope>,
    ) -> BoxFuture<'_, StoreResult<Vec<StoredEvent>>>;

    /// Applies a [`Signal`] to the thread's state in one transaction. Works
    /// while read-only, as do `set_process(.., None)` and every
    /// [`RequestStore`] method that moves a request to a final status.
    fn signal(
        &self,
        thread: &ThreadId,
        signal: Signal,
    ) -> BoxFuture<'_, StoreResult<ThreadSummary>>;

    /// Replay paging: events after `after`, oldest first, at most `limit`.
    fn events_after(
        &self,
        thread: &ThreadId,
        after: Option<EventId>,
        limit: usize,
    ) -> BoxFuture<'_, StoreResult<Vec<StoredEvent>>>;
    fn last_event(&self, thread: &ThreadId) -> BoxFuture<'_, StoreResult<Option<EventId>>>;

    fn thread(&self, thread: &ThreadId) -> BoxFuture<'_, StoreResult<Option<ThreadSummary>>>;
    /// Not archived, newest first.
    fn threads(&self) -> BoxFuture<'_, StoreResult<Vec<ThreadSummary>>>;
    fn archive(&self, thread: &ThreadId) -> BoxFuture<'_, StoreResult<()>>;
    /// Sets the title (`RenameThread`, or the first user message's text for a
    /// thread started without one). Returns the updated summary.
    fn rename(&self, thread: &ThreadId, title: &str) -> BoxFuture<'_, StoreResult<ThreadSummary>>;
    fn mark_read(&self, thread: &ThreadId) -> BoxFuture<'_, StoreResult<()>>;
    fn set_enforcement(
        &self,
        thread: &ThreadId,
        incarnation: u32,
        descriptor: EnforcementDescriptor,
    ) -> BoxFuture<'_, StoreResult<()>>;
    /// The native session id of the latest incarnation that has one.
    fn resume_id(&self, thread: &ThreadId) -> BoxFuture<'_, StoreResult<Option<String>>>;

    /// The thread's launch settings (with its current title), or `None` if unknown.
    fn launch(&self, thread: &ThreadId) -> BoxFuture<'_, StoreResult<Option<NewThread>>>;

    fn open_items(
        &self,
        thread: &ThreadId,
        incarnation: u32,
    ) -> BoxFuture<'_, StoreResult<OpenItems>>;
    /// Incarnations with a recorded process and no end: crash recovery.
    fn live_processes(&self) -> BoxFuture<'_, StoreResult<Vec<(ThreadId, u32, ProcessIdentity)>>>;

    /// Every thread's current incarnation that has no `SessionEnded`: with
    /// events, archived or not (CR-10); without any, only if the thread is
    /// archived, as `threads` doesn't show it (#84).
    fn unfinished_incarnations(&self) -> BoxFuture<'_, StoreResult<Vec<(ThreadId, u32)>>>;

    fn rules(&self) -> BoxFuture<'_, StoreResult<(u64, Vec<Rule>)>>;
    fn create_rule(&self, rule: Rule) -> BoxFuture<'_, StoreResult<Rule>>;
    fn delete_rule(&self, rule: &RuleId) -> BoxFuture<'_, StoreResult<()>>;

    fn settings(&self) -> BoxFuture<'_, StoreResult<Vec<(String, Value)>>>;
    fn set_setting(&self, key: &str, value: Value) -> BoxFuture<'_, StoreResult<()>>;

    fn storage_status(&self) -> StorageStatus;
    /// `VACUUM INTO` a dated file in `dir` (mode 0600), pruning to
    /// `limits::SNAPSHOTS_KEPT`. Returns the new file.
    fn snapshot(&self, dir: &Path) -> BoxFuture<'_, StoreResult<PathBuf>>;

    /// The ledger's persistence (see [`ApprovalLedger`]).
    fn requests(&self) -> Arc<dyn RequestStore>;

    /// Workspaces, worktrees, runs, terminals, processes and blocks (M2
    /// stage 1 contract §3.6). The default is a stub until M2S1-05 overrides
    /// it in `store::SqliteStore`.
    fn workspaces(&self) -> Arc<dyn WorkspaceStore> {
        unimplemented!("M2S1-05")
    }
}

// ---------------------------------------------------------------------------
// Workspaces (M2 stage 1 contract `m2-stage1.md` §3.6, S7, S12, S13, S15).
// Persisted records: `Serialize`/`Deserialize` (JSON columns where they
// aren't plain columns), no `specta`. `store::SqliteStore` implements
// [`WorkspaceStore`] (M2S1-05) over `schema/0002_workspaces.sql`.
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RootRecord {
    pub root_id: RootId,
    pub position: u32,
    pub path: PathBuf,
    pub common_dir: PathBuf,
    pub trusted_sha256: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkspaceRecord {
    pub workspace_id: WorkspaceId,
    pub name: String,
    pub settings: WorkspaceSettings,
    pub roots: Vec<RootRecord>,
    pub created_ms: u64,
    pub updated_ms: u64,
}

/// An owned worktree folder's identity, kept for the record's life (S7).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct LeafId {
    pub dev: u64,
    pub ino: u64,
}

/// A worktree operation in progress, for recovery (S7).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum WorktreeOp {
    Create {
        branch: String,
        /// Stored true only after `create_branch` succeeded.
        branch_created: bool,
        base_commit: String,
    },
    Remove {
        discard_changes: bool,
        branch: BranchDeletion,
        branch_tip: Option<String>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorktreeRecord {
    pub worktree_id: WorktreeId,
    pub root_id: RootId,
    pub path: PathBuf,
    pub kind: WorktreeKind,
    pub branch: Option<String>,
    pub base: Option<BaseRef>,
    /// Owned: kept for the record's life.
    pub leaf: Option<LeafId>,
    pub state: WorktreeState,
    pub op: Option<WorktreeOp>,
    /// S12 watermark; only `finish_run` changes it, and pruning never lowers it.
    pub verdict_seq: u64,
    pub created_ms: u64,
    pub updated_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunRecord {
    pub summary: CheckRunSummary,
    pub config: RunConfig,
    pub selected: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TerminalRecord {
    pub terminal_id: TerminalId,
    pub worktree_id: WorktreeId,
    pub thread_id: Option<ThreadId>,
    pub state: TerminalState,
    pub created_ms: u64,
}

/// A row exists only while its process's cleanup is pending (S13).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProcessRecord {
    pub id: ProcessId,
    pub owner: ProcessOwner,
    /// `None`: a crash between `intent` and `confirm`.
    pub identity: Option<ProcessIdentity>,
    pub started_ms: u64,
}

/// Persistence for M2 stage 1. Every method is one transaction.
pub trait WorkspaceStore: Send + Sync {
    fn create_workspace(&self, ws: WorkspaceRecord) -> BoxFuture<'_, StoreResult<()>>;
    fn update_workspace(
        &self,
        id: &WorkspaceId,
        name: Option<String>,
        settings: Option<WorkspaceSettings>,
    ) -> BoxFuture<'_, StoreResult<WorkspaceRecord>>;
    fn add_root(
        &self,
        id: &WorkspaceId,
        root: RootRecord,
    ) -> BoxFuture<'_, StoreResult<WorkspaceRecord>>;
    /// Refuses with [`StoreError::Busy`] if a queued or running run, a
    /// running git op, a running terminal, a process row or a block belongs
    /// to it (S13). Finished history doesn't refuse: in the same transaction
    /// it is deleted, the threads archived, and the log dirs returned.
    fn remove_root(
        &self,
        id: &WorkspaceId,
        root: &RootId,
    ) -> BoxFuture<'_, StoreResult<Vec<PathBuf>>>;
    /// As `remove_root`, for every root.
    fn remove_workspace(&self, id: &WorkspaceId) -> BoxFuture<'_, StoreResult<Vec<PathBuf>>>;
    fn set_trusted(&self, root: &RootId, sha256: &str) -> BoxFuture<'_, StoreResult<()>>;
    fn workspaces(&self) -> BoxFuture<'_, StoreResult<Vec<WorkspaceRecord>>>;
    /// Insert or replace; live paths are unique.
    fn put_worktree(&self, wt: &WorktreeRecord) -> BoxFuture<'_, StoreResult<()>>;
    /// Archives its threads, deletes its runs; returns their log dirs.
    fn remove_worktree_record(&self, id: &WorktreeId) -> BoxFuture<'_, StoreResult<Vec<PathBuf>>>;
    fn worktrees(&self) -> BoxFuture<'_, StoreResult<Vec<WorktreeRecord>>>;
    /// Returns the run's `seq`.
    fn insert_run(&self, run: &RunRecord) -> BoxFuture<'_, StoreResult<u64>>;
    fn update_run(&self, run: &CheckRunSummary) -> BoxFuture<'_, StoreResult<()>>;
    /// The S12 rule and S15's pruning; returns the pruned runs' log dirs.
    fn finish_run(&self, run: &CheckRunSummary) -> BoxFuture<'_, StoreResult<Vec<PathBuf>>>;
    fn runs(&self, worktree: &WorktreeId) -> BoxFuture<'_, StoreResult<Vec<CheckRunSummary>>>;
    fn open_runs(&self) -> BoxFuture<'_, StoreResult<Vec<RunRecord>>>;
    fn run_ids(&self) -> BoxFuture<'_, StoreResult<HashSet<CheckRunId>>>;
    /// Prunes finished ops past `GIT_OPS_KEPT_PER_WORKTREE`.
    fn put_git_op(&self, op: &GitOpSummary) -> BoxFuture<'_, StoreResult<()>>;
    fn git_ops(&self) -> BoxFuture<'_, StoreResult<Vec<GitOpSummary>>>;
    /// Prunes exited terminals past `TERMINALS_EXITED_KEPT`.
    fn put_terminal(&self, t: &TerminalRecord) -> BoxFuture<'_, StoreResult<()>>;
    fn terminals(&self) -> BoxFuture<'_, StoreResult<Vec<TerminalRecord>>>;
    fn process_intent(&self, owner: &ProcessOwner) -> BoxFuture<'_, StoreResult<ProcessId>>;
    fn process_confirm(
        &self,
        id: ProcessId,
        identity: &ProcessIdentity,
    ) -> BoxFuture<'_, StoreResult<()>>;
    fn process_clear(&self, id: ProcessId) -> BoxFuture<'_, StoreResult<()>>;
    /// Adds `blocks` and deletes the row, in one transaction (S13).
    fn process_retire_unverified(
        &self,
        id: ProcessId,
        blocks: &[Block],
    ) -> BoxFuture<'_, StoreResult<()>>;
    fn processes(&self) -> BoxFuture<'_, StoreResult<Vec<ProcessRecord>>>;
    fn add_block(&self, block: &Block) -> BoxFuture<'_, StoreResult<()>>;
    fn remove_block(&self, id: &BlockId) -> BoxFuture<'_, StoreResult<()>>;
    fn blocks(&self) -> BoxFuture<'_, StoreResult<Vec<Block>>>;
}

// ---------------------------------------------------------------------------
// Policy and approvals (contract §5, §9)
// ---------------------------------------------------------------------------

/// Everything a policy decision needs about the call's context.
#[derive(Debug, Clone)]
pub struct PolicyInput<'a> {
    pub check: &'a ToolCheck,
    pub thread: &'a ThreadId,
    pub provider: Provider,
    /// Absolute, symlinks resolved.
    pub cwd: &'a Path,
    pub home: &'a Path,
    /// Atrium's data (database, WAL, snapshots, logs): neither read nor
    /// written (`atrium-self`), resolved.
    pub atrium_data_paths: &'a [PathBuf],
    /// Atrium's config, socket, runtime, service-unit and app paths: never
    /// written; reading is up to the preset. Resolved.
    pub atrium_protected_paths: &'a [PathBuf],
    /// Every path the call names (see `policy::SessionGate`), made absolute
    /// and resolved by the gate. The engine never touches the filesystem.
    pub resolved_paths: &'a [PathBuf],
    pub preset: Preset,
    /// M2 stage 1 (S1): a workspace thread's worktree folder, resolved.
    /// `None` for Home threads. Its semantics are M2S1-06's.
    pub folder: Option<&'a Path>,
    /// S1: the worktree's git directory and the root's common git
    /// directory, resolved. Empty for Home threads.
    pub git_dirs: &'a [PathBuf],
    /// S1: the thread's workspace. `None` for Home threads.
    pub workspace_id: Option<&'a atrium_protocol::workspace::WorkspaceId>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PolicyVerdict {
    Allow {
        rule: Option<RuleId>,
    },
    Deny {
        reason: String,
        rule: Option<RuleId>,
    },
    /// One of `HARD_DENY_DEFAULTS`. Never turned into an `Ask`, never
    /// overridden.
    HardDeny {
        id: &'static str,
    },
    Ask,
}

/// Pure: no I/O, no clock, no environment (everything comes in
/// [`PolicyInput`]). Order: hard deny, then thread rules, Home rules, global
/// rules (deny before allow within a scope), then the preset. A subject of
/// `ToolSubject::Unknown` can only be hard-denied (on the raw input) or
/// asked, never allowed by a rule or preset.
pub trait PolicyEngine: Send + Sync {
    fn evaluate(&self, input: &PolicyInput<'_>, rules: &[Rule]) -> PolicyVerdict;
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct RequestKey {
    pub thread: ThreadId,
    pub incarnation: u32,
    pub request_id: String,
}

/// What an approval is bound to (D-046).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Binding {
    pub turn: u32,
    pub tool_name: String,
    pub tool_kind: atrium_protocol::agent::ToolKind,
    /// SHA-256 of `policy::canonical_input`.
    pub input_sha256: String,
    pub context: PolicyContext,
    pub title: Option<String>,
    /// The rule "always…" would create, computed by `SessionGate` when it
    /// opens the approval (it has the check and the resolved paths). `None`:
    /// not rememberable (`ApprovalRequested.rememberable = false`).
    pub remember_matcher: Option<atrium_protocol::policy::RuleMatcher>,
    /// Present when Atrium couldn't read the call in full (contract rev 4 §9).
    /// When set, the approval is never rememberable and the notice travels
    /// through the ticket into `ApprovalRequested.unread`.
    pub unread: Option<atrium_protocol::agent::UnreadNotice>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum LedgerError {
    #[error("unknown request")]
    Unknown,
    #[error("already resolved")]
    AlreadyResolved,
    /// Shown to the user as "expired".
    #[error("expired")]
    Expired,
    #[error("from an older session")]
    StaleIncarnation,
    /// `redeem`: the call's input no longer matches what was approved.
    #[error("doesn't match the approved call")]
    Mismatch,
    #[error("too many pending requests")]
    TooMany,
    #[error("store unavailable")]
    Store,
}

/// The ledger's rows (`requests` table). Implemented by the store (M1-02),
/// used only by the ledger (M1-03). Each method is one transaction. Rows are
/// created here, before the adapter emits the opening event; the store marks
/// them `event_opened` when it stores `ApprovalRequested`/`QuestionAsked`
/// (setting a question's `title` to its first prompt) and `event_closed`
/// when it stores `RequestResolved`.
pub trait RequestStore: Send + Sync {
    /// The thread's latest incarnation (`None`: unknown thread), so the
    /// ledger can answer `StaleIncarnation` for a key from an older one.
    fn current_incarnation(&self, thread: &ThreadId) -> BoxFuture<'_, StoreResult<Option<u32>>>;
    fn open_approval(&self, key: &RequestKey, binding: &Binding) -> BoxFuture<'_, StoreResult<()>>;
    fn open_question(&self, key: &RequestKey, turn: Option<u32>) -> BoxFuture<'_, StoreResult<()>>;
    /// Compare-and-set on `status` from any of `from`; returns the status
    /// found (`None`: no such row).
    fn transition(
        &self,
        key: &RequestKey,
        from: &[&str],
        to: &str,
    ) -> BoxFuture<'_, StoreResult<Option<String>>>;
    /// Pending + approved rows of this incarnation (for `MAX_PENDING_REQUESTS`).
    fn open_count(&self, thread: &ThreadId, incarnation: u32) -> BoxFuture<'_, StoreResult<u64>>;
    /// `pending → approved` and, only if that compare-and-set succeeded,
    /// inserts `rule` and increments `rules_revision`, in one transaction.
    /// Returns the status found, like `transition`.
    fn approve_with_rule(
        &self,
        key: &RequestKey,
        rule: Option<Rule>,
    ) -> BoxFuture<'_, StoreResult<Option<String>>>;
    fn binding(&self, key: &RequestKey) -> BoxFuture<'_, StoreResult<Option<(String, Binding)>>>;
    /// Marks every `pending`/`approved` row matching the filter `expired`
    /// (never a `redeemed` one).
    /// `turn: None` expires the whole incarnation; `thread: None` everything
    /// (daemon startup).
    fn expire(
        &self,
        thread: Option<&ThreadId>,
        incarnation: Option<u32>,
        turn: Option<u32>,
    ) -> BoxFuture<'_, StoreResult<u64>>;
}

/// The single authority over approvals and questions (D-046). States:
/// `pending → approved → redeemed`, `pending → denied | answered |
/// cancelled | expired`, `approved → cancelled | expired`. Nothing leaves
/// `redeemed`, `denied`, `answered`, `cancelled` or `expired`. The ledger is
/// the only writer of `status`.
///
/// The daemon drives expiry from stored events: `RequestResolved
/// { cancelled | expired }` → [`ApprovalLedger::withdraw`], `TurnCompleted` →
/// [`ApprovalLedger::expire_turn`], `SessionEnded` →
/// [`ApprovalLedger::expire_incarnation`]. At startup, crash recovery first
/// stores the closing events of every live incarnation (from
/// [`Store::open_items`]), then calls [`ApprovalLedger::expire_all`], all
/// before any session starts or any client is accepted.
///
/// Opening refuses (`LedgerError::TooMany`) when the incarnation already has
/// `limits::MAX_PENDING_REQUESTS` pending or approved requests.
pub trait ApprovalLedger: Send + Sync {
    /// Opens a pending approval bound to the call. The ticket's id is new
    /// and unique per `(thread, incarnation)`.
    fn open_approval(
        &self,
        thread: &ThreadId,
        incarnation: u32,
        binding: Binding,
    ) -> BoxFuture<'_, Result<ApprovalTicket, LedgerError>>;
    fn open_question(
        &self,
        thread: &ThreadId,
        incarnation: u32,
        turn: Option<u32>,
    ) -> BoxFuture<'_, Result<ApprovalTicket, LedgerError>>;

    /// From an App connection, before the session sees anything. `Allow`
    /// moves to `approved` (and creates the rule for `remember`); `Deny` to
    /// `denied`. Returns the created rule's id. `remember` is the rule's
    /// scope: the caller checked that it is one this thread can have, which
    /// the ledger can't know (m2-stage1 §3.4). A thread scope is always
    /// `key`'s thread.
    fn resolve(
        &self,
        key: &RequestKey,
        decision: &ApprovalDecision,
        remember: Option<RuleScope>,
    ) -> BoxFuture<'_, Result<Option<RuleId>, LedgerError>>;
    /// `pending → answered`.
    fn answer(&self, key: &RequestKey) -> BoxFuture<'_, Result<(), LedgerError>>;

    /// `approved → redeemed`, once, if `check` still hashes to the binding
    /// and `check.turn` equals the binding's turn. (Re-checking the policy
    /// when the rules changed since the approval is `SessionGate`'s job,
    /// before it calls this.)
    fn redeem(&self, key: &RequestKey, check: &ToolCheck)
    -> BoxFuture<'_, Result<(), LedgerError>>;

    /// The provider withdrew or timed out a request (`RequestResolved`
    /// cancelled/expired was stored): `pending | approved → cancelled`.
    fn withdraw(&self, key: &RequestKey) -> BoxFuture<'_, Result<(), LedgerError>>;
    fn expire_turn(&self, thread: &ThreadId, incarnation: u32, turn: u32) -> BoxFuture<'_, u64>;
    fn expire_incarnation(&self, thread: &ThreadId, incarnation: u32) -> BoxFuture<'_, u64>;
    /// Daemon startup, before any session starts.
    fn expire_all(&self) -> BoxFuture<'_, u64>;
}
