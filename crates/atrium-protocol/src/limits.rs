//! Every byte, count and time limit in M1, in one place (contract §6, G4).
//!
//! A limit that a peer can exceed has a defined behaviour, written next to it.
//! Nothing in Atrium is bounded only by "the channel is bounded": channels
//! bound counts, these bound bytes.

use std::time::Duration;

// ---- Agent events (adapters) ----

/// A completion-only message up to this size is sent `Inline`; a longer one is
/// split into deltas first.
pub const MAX_INLINE_MESSAGE_BYTES: usize = 64 * 1024;
/// One provider record (stdout line, JSON-RPC message, hook payload). Larger
/// ends the session with a fatal `Error`.
pub const MAX_PROVIDER_RECORD_BYTES: usize = 8 * 1024 * 1024;
/// Partial tool arguments buffered until they parse. Larger: the call is
/// finished `failed` with an error, and the gate is never asked to allow it.
pub const MAX_PARTIAL_ARGS_BYTES: usize = 4 * 1024 * 1024;
/// Total output kept per tool call; the rest is dropped and counted.
pub const MAX_TOOL_OUTPUT_BYTES: usize = 1024 * 1024;
/// `Error::details`.
pub const MAX_DIAGNOSTIC_LINES: usize = 50;
pub const MAX_DIAGNOSTIC_LINE_BYTES: usize = 2 * 1024;
/// Pending approvals + questions per session, enforced by the ledger before
/// it inserts: more makes the gate answer `Deny { reason: "too many pending
/// requests" }` (or `None` for a question).
pub const MAX_PENDING_REQUESTS: usize = 64;
/// `Unmapped.raw` is cut to this.
pub const MAX_UNMAPPED_RAW_BYTES: usize = 64 * 1024;
/// Closing events an adapter keeps for a receiver that isn't reading, so
/// `SessionEnded` is never lost (contract §10).
pub const TERMINAL_TAIL_EVENTS: usize = 4096;

// ---- Store ----

/// One stored event's JSON payload. Above every per-field limit (a provider
/// record is at most 8 MiB), so only a bug reaches it: the store rejects the
/// batch with `StoreError::EventTooLarge` and the daemon ends the session with
/// a fatal `Error`. Below `MAX_FRAME_LEN` with room for the envelope.
pub const MAX_EVENT_BYTES: usize = 10 * 1024 * 1024;
/// Below this much free space on the data volume, the store goes read-only.
pub const MIN_FREE_DISK_BYTES: u64 = 512 * 1024 * 1024;
/// SQLite page cache per connection (`PRAGMA cache_size = -<KiB>`).
pub const SQLITE_CACHE_KIB: u32 = 2 * 1024;
/// Read-only connections in the store's pool.
pub const STORE_READERS: usize = 2;
/// Daily snapshots kept.
pub const SNAPSHOTS_KEPT: usize = 7;

// ---- Wire ----

/// Client → daemon frames. Larger: the daemon closes the connection.
pub const MAX_CLIENT_FRAME_LEN: u32 = 1024 * 1024;
/// Concurrent connections. More: `Incompatible { message: "too many clients" }`.
pub const MAX_CONNECTIONS: usize = 32;
pub const MAX_SUBSCRIPTIONS_PER_CONNECTION: usize = 256;
/// Bytes queued for one connection's event lane. Past it, the subscription
/// that would overflow is dropped with `SubscriptionLagged`.
pub const MAX_CONNECTION_QUEUE_BYTES: usize = 32 * 1024 * 1024;
/// Events per replay page read from the store.
pub const REPLAY_PAGE_EVENTS: usize = 512;
/// A connection that hasn't sent `Hello` by then is closed.
pub const HELLO_TIMEOUT: Duration = Duration::from_secs(5);

// ---- App ----

/// Per window, bytes queued for delivery. Past it the window is marked
/// `needs_resync` and its queue dropped.
pub const MAX_WINDOW_QUEUE_BYTES: usize = 16 * 1024 * 1024;
/// Rendered transcript a thread view keeps loaded (text and tool output);
/// older parts are dropped from the view and paged back from the client on
/// scroll (streaming memory, gate review).
pub const MAX_LOADED_TRANSCRIPT_BYTES: usize = 8 * 1024 * 1024;
/// `data:` raster images (png, jpeg, gif, webp) rendered inline in agent
/// content. SVG is never rendered inline.
pub const MAX_INLINE_IMAGE_BYTES: usize = 1024 * 1024;

// ---- Attention ----

/// At most one notification per thread per interval.
pub const NOTIFY_MIN_INTERVAL: Duration = Duration::from_secs(30);

// ---- Workspaces (M2 stage 1 contract §5, S14) ----
//
// Identifiers and semantic inputs over their cap are refused (`Invalid`), or
// left out of a result and counted; never truncated. Display fields are cut
// at a char boundary with `…`, at `MAX_TEXT_BYTES` unless given another cap.

pub const MAX_WORKSPACES: usize = 16;
pub const MAX_ROOTS_PER_WORKSPACE: usize = 4;
/// Past it worktrees aren't recorded (creation refused; `omitted_worktrees`).
pub const MAX_WORKTREES_TOTAL: usize = 512;
pub const MAX_THREADS_LISTED_PER_WORKTREE: usize = 16;
/// Paths and URLs.
pub const MAX_PATH_BYTES: usize = 1024;
/// Workspace and worktree names.
pub const MAX_NAME_CHARS: usize = 80;
pub const WORKTREE_SLUG_MAX: usize = 40;
/// Ref, branch, base names.
pub const MAX_REF_BYTES: usize = 255;
/// Remote names (S4).
pub const MAX_REMOTE_NAME_BYTES: usize = 64;
/// Every response and message, serialized.
pub const MAX_RESPONSE_BYTES: usize = 8 * 1024 * 1024;
/// Every command answers within it, all subprocesses included (the bridge's
/// deadline is 10 s). Past it: `DeadlineExceeded`.
pub const COMMAND_DEADLINE: Duration = Duration::from_secs(8);
/// Any string without its own cap.
pub const MAX_TEXT_BYTES: usize = 4 * 1024;

pub const ATRIUM_TOML_MAX_BYTES: usize = 256 * 1024;
pub const MAX_CHECKS_PER_ROOT: usize = 32;
pub const MAX_CHECK_NAME_BYTES: usize = 64;
pub const MAX_CONFIG_ERRORS: usize = 20;
pub const MAX_CONFIG_ERROR_BYTES: usize = 256;
/// `CheckStatus::Error.message` and `RunOutcome::Error.message` (CR-28).
pub const MAX_CHECK_ERROR_BYTES: usize = 256;
pub const MAX_NOTICES: usize = 20;
pub const MAX_CHECK_COMMAND_BYTES: usize = 8 * 1024;
pub const MAX_ENV_VARS: usize = 32;
pub const CHECK_DEFAULT_TIMEOUT: Duration = Duration::from_secs(30 * 60);
pub const CHECK_MAX_TIMEOUT: Duration = Duration::from_secs(6 * 60 * 60);
pub const CHECK_KILL_GRACE: Duration = Duration::from_secs(5);
/// Per check: the first `CHECK_OUTPUT_HEAD_BYTES` and the last
/// `MAX_CHECK_OUTPUT_BYTES - CHECK_OUTPUT_HEAD_BYTES` are kept (S15).
pub const MAX_CHECK_OUTPUT_BYTES: u64 = 8 * 1024 * 1024;
pub const CHECK_OUTPUT_HEAD_BYTES: u64 = 1024 * 1024;
pub const MAX_RUNNER_SLOTS: u32 = 4;
pub const MAX_QUEUED_RUNS_PER_WORKSPACE: usize = 32;
pub const CHECK_RUNS_KEPT_PER_WORKTREE: usize = 20;

pub const GIT_OPS_KEPT_PER_WORKTREE: usize = 20;
pub const GIT_WORKTREE_TIMEOUT: Duration = Duration::from_secs(5 * 60);
pub const GIT_COMMIT_TIMEOUT: Duration = Duration::from_secs(10 * 60);
pub const GIT_PUSH_TIMEOUT: Duration = Duration::from_secs(5 * 60);
pub const GIT_MERGE_TIMEOUT: Duration = Duration::from_secs(5 * 60);
pub const GH_TIMEOUT: Duration = Duration::from_secs(2 * 60);
pub const GIT_STDERR_TAIL_BYTES: usize = 16 * 1024;
/// Status: past it `overflow`; diff: `omitted_files`/`truncated`.
pub const MAX_GIT_OUTPUT_BYTES: usize = 64 * 1024 * 1024;
pub const MAX_DIFF_FILES: usize = 1000;
pub const MAX_FILE_DIFF_BYTES: usize = 4 * 1024 * 1024;
pub const MAX_DIFF_LINE_BYTES: usize = 16 * 1024;
/// Serialized.
pub const MAX_FILE_DIFF_RESPONSE_BYTES: usize = 4 * 1024 * 1024;
/// Serialized.
pub const MAX_DIFF_SUMMARY_BYTES: usize = 4 * 1024 * 1024;
pub const MAX_CONFLICT_PATHS: usize = 100;
pub const MAX_BLOCKERS: usize = 20;
pub const MAX_COMMIT_MESSAGE_BYTES: usize = 64 * 1024;
pub const MAX_COMMIT_FILES: usize = 1000;
pub const MAX_PR_TITLE_BYTES: usize = 256;
pub const MAX_PR_BODY_BYTES: usize = 64 * 1024;
pub const PREVIEW_TTL: Duration = Duration::from_secs(10 * 60);

pub const MAX_TERMINALS: usize = 32;
pub const MAX_TERMINALS_PER_WORKTREE: usize = 8;
pub const TERMINALS_EXITED_KEPT: usize = 32;
pub const TERMINAL_INPUT_QUEUE_BYTES: usize = 256 * 1024;
pub const TERMINAL_HANGUP_GRACE: Duration = Duration::from_secs(2);
pub const TERMINAL_COLS: std::ops::RangeInclusive<u16> = 2..=1000;
pub const TERMINAL_ROWS: std::ops::RangeInclusive<u16> = 1..=500;

pub const MAX_STREAMS_PER_CONNECTION: usize = 64;
/// One `FrameKind::Stream` frame's bytes, either way.
pub const STREAM_FRAME_BYTES: usize = 64 * 1024;
pub const MAX_STREAM_QUEUE_BYTES: usize = 4 * 1024 * 1024;

/// Blocks are never dropped; at this many, no new process starts anywhere
/// until some are cleared (S13).
pub const BLOCKS_STOP_ALL: usize = 64;
