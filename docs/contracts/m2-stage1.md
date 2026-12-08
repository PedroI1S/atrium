# M2 stage 1 contracts (move-in)

Status: **draft 1, 2026-12-08, not reviewed.** Written by an Opus 5.5 orchestrator subagent under rodrigo's go (D-221). Next: a Codex review, rework until it approves, then rodrigo approves the text. Pedro confirms each item marked **[D-013]** (a security or approval default) before any task that implements it starts, as he did for rev 4 (D-157). Changes after the freeze go through `docs/agents/change-requests.md`.

Stage 1 is PLAN §5's first half of M2 (D-195): what Atrium needs so the project can move into it. Where PLAN is silent, this draft proposes a choice and marks it **(proposal)**. Every promise is meant to be testable, and every limit is a number in `atrium_protocol::limits` (§3.8).

Decisions this contract builds on: D-011 (opt-in for heavy features), D-012 and D-044 (enforcement shown, not imposed), D-045 (human-control authority), D-046 (single-use approvals), D-120 (task gate), D-123 and D-211 (one shared build folder; relaxed limits on rodrigo's machine), D-195 (the two stages), D-200 and D-202 (release App identity is M8), D-218 to D-220 (a directory change always asks), rev 4 (`m1-policy-rev4.md`). It also answers the M1 gate review's "Notes for M2" (`reviews/M1-gate-astra.md`): locations and scopes, several process records per thread, client stream frames, new migrations instead of edits to `0001`, daemon trust, and preset semantics.

## 1. Goal and non-goals

**Goal.** At stage 1's gate, a user can:
1. add one or more git folders as a workspace;
2. start threads (Claude Code or Codex, as in M1), each in its own new git worktree and branch by default, or in the root's main checkout, or in a worktree that already exists;
3. run the project's checks from `atrium.toml` in a worktree, by hand or automatically, one run at a time in one shared build folder (D-123), with live output and stored results;
4. see a worktree's changes in a diff view and use a terminal in it;
5. commit, push, and optionally open a pull request through `gh`, and merge a branch locally;
6. keep using M1's inbox, approvals and rules for all of it.

Then the project moves in (§9).

**Non-goals.** These are stage 2 (D-195) or later, and nothing in this contract may implement or pre-build them:
- checkpoints and revert (`refs/atrium/cp/…`);
- worktree environments: `[worktree] copy`, `setup`, `teardown`, `ports`, port leases, `[preview]`;
- the auto-fix loop (`auto_fix_attempts`), the MCP server and every MCP tool (`checks_*`, `thread_*`, `notes_*`…): `ClientRole::Agent` stays rejected;
- review cards, risk flags and the "unverified" label as PLAN §3.5 defines it (stage 1 shows only "no checks configured");
- inline diff comments, the editor, the Files tab;
- the OpenCode and ACP adapters, history importers, the build archive, PLAN §3.22 (CR-21), slash commands (CR-22);
- M5: conflict radar, base drift ("N behind"), rebase, the merge queue, delegation, notes, handoffs, the `workspace_*`/`task_*` tools;
- M6: backlog, schedules, concurrency scheduler for agents, approval presets *per workspace* as a managed feature (stage 1 has a workspace default preset only, §6.2), usage dashboard;
- force-push, amend, partial-hunk staging, stash, branch switching in a worktree, submodule operations, LFS-specific handling.

## 2. Code contracts

### 2.1 Contract files (written by the orchestrator at freeze)

| Contract | Path | What it fixes |
|---|---|---|
| Workspaces | `crates/atrium-protocol/src/workspace.rs` (new) | `WorkspaceId`, `RootId`, `WorktreeId`, summaries, settings, `atrium.toml` trust state. |
| Git | `crates/atrium-protocol/src/git.rs` (new) | `GitSummary`, `DiffScope`, `DiffSummary`, `FileDiff`, merge and push types. |
| Checks | `crates/atrium-protocol/src/checks.rs` (new) | `CheckRunId`, triggers, run and check states, summaries. |
| Terminals | `crates/atrium-protocol/src/terminal.rs` (new) | `TerminalId`, `TerminalSummary`, states, stream ends. |
| Threads (rev 4) | `crates/atrium-protocol/src/thread.rs` | `Location::Worktree`, three new `ThreadState`s, two new `InboxReason`s. |
| Policy (rev 4.1) | `crates/atrium-protocol/src/policy.rs` | `RuleScope::Workspace`, `RememberScope::Workspace`. Nothing else in this file changes. |
| Wire (rev 4) | `crates/atrium-protocol/src/wire.rs` | `PROTOCOL_VERSION` 3, client stream frames, the new commands and server messages, new `ErrorCode`s. |
| Limits | `crates/atrium-protocol/src/limits.rs` | Every new limit (§3.8). |
| Git runner | `crates/atrium-git/src/lib.rs` (new crate) | `Git`, `Repo`, `GitError`, `Gh`: signatures (§2.3). |
| Checks runner | `crates/atrium-checks/src/lib.rs` (new crate) | `AtriumToml`, `parse`, `Runner`, `RunSink`: signatures (§2.3). |
| PTY | `crates/atrium-host/src/pty.rs` (new module) | `PtySpec`, `Pty`, `PtyReader`, `PtyWriter`: signatures. |
| Core | `crates/atrium-core/src/lib.rs` | `WorkspaceStore` (returned by `Store::workspaces()`), `PolicyInput`'s new fields, `Signal`'s new variants. |
| Store schema | `crates/atrium-core/schema/0002_workspaces.sql` (new) | §4. `0001_init.sql` is never edited again. |
| Daemon dispatch | `crates/atrium-daemon/src/commands.rs` | One arm per new command, calling a function in the owning task's module, stubbed `unimplemented!("M2S1-xx")`. |
| Test stubs | `crates/*/tests/m2s1_*.rs`, `crates/atrium-protocol/tests/serde_shape.rs` | Ignored tests named after the behaviour they prove, `#[ignore = "M2S1-xx"]`. A task un-ignores and passes its own. |

The module docs are the specification, as in M1: lifecycles, ordering and error behaviour live next to the types.

### 2.2 Layout, ownership and dependencies

```
crates/atrium-protocol     contract (orchestrator); M2S1-13a adds TS-export derives only
crates/atrium-git          NEW. lib.rs: contract; bodies M2S1-02
crates/atrium-checks       NEW. lib.rs: contract; bodies M2S1-03
crates/atrium-host
  src/pty.rs               signatures: contract; bodies M2S1-04
crates/atrium-core         lib.rs, schema/: contract
  src/store/**             M2S1-05 (new files store/workspaces.rs, store/runs.rs; edits to writer.rs for the new projections)
  src/policy/**            M2S1-06
  src/attention/**         M2S1-08
crates/atrium-daemon
  src/workspaces.rs, src/worktrees.rs, src/git_ops.rs, src/checks.rs   M2S1-07a
  src/streams.rs, src/terminals.rs, codec.rs, conn.rs (lanes)            M2S1-07b
  src/commands.rs          contract arms; each task fills only its own functions
crates/atrium-client       M2S1-09 (src/streams.rs new; codec.rs, connection.rs, delivery.rs)
app/src-tauri/src/streams.rs, bridge.rs (stream channel)                 M2S1-09
app/src/workspace/**, ui/Sidebar.tsx, ui/ContextPanel.tsx (tab slots)    M2S1-10
app/src/changes/**                                                       M2S1-11
app/src/terminal/**, app/src/checks/**                                   M2S1-12
crates/atrium-protocol/bindings/protocol.ts (generated), examples/export-ts.rs, tests/**   M2S1-13a
atrium.toml (repo root), scripts/install-stable, app/scripts/m2s1_*.py   M2S1-15
```

Dependency direction (no cycles): `atrium-protocol` ← `atrium-host` ← `atrium-git`, `atrium-checks` ← `atrium-daemon`. `atrium-core` depends on neither new crate: the daemon passes plain values (paths, ids, summaries) into the store and the policy. `atrium-checks` doesn't depend on `atrium-git`: it asks its `RunSink` for tree fingerprints.

Rules carried over from `m1.md` §2: root `Cargo.toml` and `Cargo.lock` are the orchestrator's (the two new crates are added to `members` and `default-members` at freeze); a task adds a dependency to a crate it owns, or one line with a `# M2S1-xx` comment in a shared crate; `unsafe` stays denied outside `atrium-host` (and `app/src-tauri/src/macos.rs`, D-061), every block with a `// SAFETY:` comment. New dependencies named by this contract: `portable-pty` (PLAN §3, `atrium-host`), `toml` with `preserve_order` (`atrium-checks`, already in `atrium-agents`), `@xterm/xterm`, `@xterm/addon-webgl`, `@xterm/addon-fit`, CodeMirror 6 (`@codemirror/view`, `@codemirror/state`, `@codemirror/language`, language packs) in `app/`, each with its licence entry (`licenses.test.ts`).

### 2.3 Crate interfaces (signatures frozen at freeze, bodies by the tasks)

```rust
// crates/atrium-git/src/lib.rs
pub struct Git { /* program path, hardened env (§5.4) */ }
pub struct Repo { pub root: PathBuf, pub common_dir: PathBuf }
pub struct RepoInfo { pub repo: Repo, pub head_branch: Option<String>, pub head: Option<String> }
pub struct WorktreeEntry { pub path: PathBuf, pub head: Option<String>, pub branch: Option<String>, pub main: bool, pub locked: bool, pub prunable: bool }
pub struct CancelToken(/* tokio_util-style, cloneable */);

impl Git {
    pub fn new(program: Option<PathBuf>, base_env: Vec<(OsString, OsString)>) -> Self;
    /// `path` must be the top level of a main worktree (not a linked one, not bare).
    pub async fn discover(&self, path: &Path) -> Result<RepoInfo, GitError>;
    pub async fn worktrees(&self, repo: &Repo) -> Result<Vec<WorktreeEntry>, GitError>;
    pub async fn add_worktree(&self, repo: &Repo, path: &Path, new_branch: Option<&str>, start: &str) -> Result<WorktreeEntry, GitError>;
    pub async fn remove_worktree(&self, repo: &Repo, path: &Path, discard_changes: bool) -> Result<(), GitError>;
    pub async fn delete_branch(&self, repo: &Repo, branch: &str, force: bool) -> Result<(), GitError>;
    pub async fn resolve(&self, worktree: &Path, rev: &str) -> Result<String, GitError>;
    pub async fn status(&self, worktree: &Path, base: Option<&str>) -> Result<GitSummary, GitError>;
    pub async fn diff_summary(&self, worktree: &Path, scope: &DiffScope) -> Result<DiffSummary, GitError>;
    pub async fn file_diff(&self, worktree: &Path, scope: &DiffScope, path: &str, context: DiffContext) -> Result<FileDiff, GitError>;
    /// Tree id of the whole working tree (tracked + untracked, not ignored), from a
    /// temporary copy of the worktree's index. Never touches the real index.
    pub async fn tree_fingerprint(&self, worktree: &Path) -> Result<String, GitError>;
    pub async fn active_hooks(&self, worktree: &Path) -> Result<Vec<String>, GitError>;
    pub async fn commit(&self, worktree: &Path, req: &CommitRequest, cancel: CancelToken) -> Result<String, GitError>;
    pub async fn push(&self, worktree: &Path, req: &PushRequest, cancel: CancelToken) -> Result<PushOutcome, GitError>;
    pub async fn merge(&self, main_worktree: &Path, req: &MergeRequest, cancel: CancelToken) -> Result<String, GitError>;
}

pub struct Gh { /* program path */ }
impl Gh {
    pub async fn available(&self) -> GhStatus; // NotInstalled | NotAuthenticated | Ready { version }
    pub async fn create_pr(&self, worktree: &Path, req: &PullRequestRequest, cancel: CancelToken) -> Result<String /* url */, GitError>;
}

#[derive(Debug, thiserror::Error)]
pub enum GitError {
    NotARepository { path: PathBuf },
    NotMainWorktree { path: PathBuf },
    Precondition { message: String },     // dirty tree, wrong branch, head moved, …
    Conflict { paths: Vec<String> },       // merge aborted; nothing changed
    Timeout { after: Duration },
    Cancelled,
    Failed { code: Option<i32>, stderr_tail: String }, // ≤ GIT_STDERR_TAIL_BYTES
    Spawn(std::io::Error),
}
```

```rust
// crates/atrium-checks/src/lib.rs
pub struct AtriumToml {
    pub checks: Vec<CheckDef>,              // file order
    pub policy: ChecksPolicy,               // run_after; auto_fix_attempts parsed, unused (stage 2)
    pub runner: RunnerConfig,               // §5.3 (proposal)
    pub worktree: WorktreeConfig,           // stage 1 keys only: dir, branch_prefix, base (proposal)
    pub git: GitConfig,                     // merge = "no-ff" | "ff-only" (proposal)
    pub deferred_keys: Vec<String>,         // stage-2 and later keys seen, shown as "not used yet"
}
pub struct CheckDef { pub name: String, pub command: String, pub timeout: Option<Duration> }
pub fn parse(text: &str) -> Result<AtriumToml, Vec<ConfigError>>;
pub fn sha256_hex(bytes: &[u8]) -> String;

pub struct Runner { /* one per daemon; queues per workspace */ }
impl Runner {
    pub fn new(global_concurrency: u32, sink: Arc<dyn RunSink>) -> Self;
    pub fn enqueue(&self, req: RunRequest) -> Result<CheckRunSummary, RunError>;
    pub fn cancel(&self, run: &CheckRunId) -> bool;
    pub fn cancel_worktree(&self, worktree: &WorktreeId) -> u32;
    pub fn shutdown(&self, grace: Duration) -> BoxFuture<'_, ()>;
}
pub trait RunSink: Send + Sync {
    fn updated(&self, run: &CheckRunSummary);
    fn output(&self, run: &CheckRunId, check: &str, bytes: &[u8]);
    fn spawned(&self, run: &CheckRunId, identity: ProcessIdentity);
    fn exited(&self, run: &CheckRunId);
    fn fingerprint(&self, worktree: &Path) -> BoxFuture<'_, Result<String, String>>;
}
```

```rust
// crates/atrium-host/src/pty.rs
pub struct PtySpec { pub program: PathBuf, pub args: Vec<OsString>, pub cwd: PathBuf, pub env: Vec<(OsString, OsString)>, pub cols: u16, pub rows: u16 }
pub struct Pty { pub identity: ProcessIdentity /* session leader = group */ }
pub struct PtyReader; // AsyncRead
pub struct PtyWriter; // AsyncWrite
impl Pty {
    pub fn spawn(spec: PtySpec) -> std::io::Result<(Pty, PtyReader, PtyWriter)>;
    pub fn resize(&self, cols: u16, rows: u16) -> std::io::Result<()>;
    /// SIGHUP to the group, wait `grace`, SIGKILL the group, reap. Verified like `supervise`.
    pub fn hangup(&self, grace: Duration) -> BoxFuture<'_, Cleanup>;
    pub fn wait(&self) -> BoxFuture<'_, Option<i32>>;
}
```

## 3. Protocol changes (`atrium-protocol`)

`PROTOCOL_VERSION` = **3**. App and daemon ship together; a mismatch is `Incompatible` and `m1.md` §10's replacement applies. Every new type derives `Serialize`, `Deserialize`, `specta::Type` (behind `ts`) and uses `#[serde(tag = "type", rename_all = "snake_case")]` for enums with data, as M1 does.

### 3.1 Workspaces (`workspace.rs`)

```rust
#[serde(transparent)] pub struct WorkspaceId(pub String);   // "ws_" + 16 lowercase hex
#[serde(transparent)] pub struct RootId(pub String);        // "rt_" + 16 hex
#[serde(transparent)] pub struct WorktreeId(pub String);    // "wt_" + 16 hex

pub struct WorkspaceSummary {
    pub workspace_id: WorkspaceId,
    pub name: String,                     // 1..=MAX_NAME_CHARS
    pub roots: Vec<RootSummary>,          // 1..=MAX_ROOTS_PER_WORKSPACE, in order
    pub settings: WorkspaceSettings,
    pub created_at_ms: u64,
    pub updated_at_ms: u64,
}
pub struct RootSummary {
    pub root_id: RootId,
    pub path: String,                     // canonical top level of the main worktree
    pub config: ConfigState,
    pub cloud_synced: bool,               // under a known cloud-sync folder (warning only)
}
pub enum ConfigState {
    /// No atrium.toml in the main checkout.
    Missing,
    /// Present; `sha256` of its bytes. `trusted` is true only if the user trusted exactly these bytes.
    Present { sha256: String, trusted: bool, errors: Vec<ConfigError>, checks: Vec<String> },
    TooLarge { bytes: u64 },
}
pub struct ConfigError { pub line: Option<u32>, pub message: String }
pub struct WorkspaceSettings {
    pub default_preset: Preset,           // [D-013] default Normal (§6.2)
    pub auto_checks: bool,                // [D-013] default false (§6.3)
    pub runner_concurrency: Option<u32>,  // machine override of [checks.runner] concurrency, 1..=MAX_CHECK_CONCURRENCY
    pub shared_dir: Option<String>,       // machine override of the shared build folder (absolute)
}

pub struct WorktreeSummary {
    pub worktree_id: WorktreeId,
    pub workspace_id: WorkspaceId,
    pub root_id: RootId,
    pub path: String,
    pub kind: WorktreeKind,
    pub branch: Option<String>,           // None: detached HEAD
    pub head: Option<String>,             // full commit id
    pub base: Option<BaseRef>,
    pub state: WorktreeState,
    pub git: Option<GitSummary>,          // latest status (§3.2)
    pub checks: Option<ChecksSummary>,    // latest run (§3.3)
    pub threads: Vec<ThreadId>,           // listed threads located here
    pub updated_at_ms: u64,
}
pub enum WorktreeKind { Main, Owned, Discovered }  // Owned: Atrium created it and may remove it
pub struct BaseRef { pub name: String, pub commit: String }  // what the branch started from
pub enum WorktreeState {
    Creating,
    Ready,
    /// The folder or its git registration is gone (removed outside Atrium).
    Missing,
    Removing,
    Failed { message: String },
    /// git left `index.lock` (or similar) behind after an interrupted operation.
    Locked { lock_path: String },
}
```

### 3.2 Git (`git.rs`)

```rust
pub struct GitSummary {
    pub changed_files: u32,               // vs HEAD, staged + unstaged + untracked
    pub additions: u32, pub deletions: u32,
    pub untracked: u32, pub conflicted: u32,
    pub ahead_of_base: Option<u32>,       // commits on HEAD not on base.commit
    pub upstream: Option<UpstreamStatus>,
    pub operation: Option<GitOperation>,  // a merge/rebase/cherry-pick/revert/bisect in progress
    pub computed_at_ms: u64,
}
pub struct UpstreamStatus { pub name: String, pub ahead: u32, pub behind: u32 }
pub enum GitOperation { Merge, Rebase, CherryPick, Revert, Bisect }

pub enum DiffScope {
    /// Working tree (tracked + untracked) against the merge base of HEAD and the base ref. Default.
    SinceBase,
    /// Working tree against HEAD.
    Uncommitted,
    /// One commit against its first parent.
    Commit { commit: String },
}
pub enum DiffContext { Lines { n: u32 }, Full }  // Full is capped by MAX_FILE_DIFF_BYTES
pub struct DiffSummary {
    pub scope: DiffScope,
    pub from_commit: Option<String>,      // the merge base, HEAD, or the commit's parent
    pub to_commit: Option<String>,        // None: the working tree (SinceBase, Uncommitted)
    pub files: Vec<DiffFile>,             // ≤ MAX_DIFF_FILES, sorted by path
    pub omitted_files: u32,
    pub additions: u32, pub deletions: u32,
}
pub struct DiffFile {
    pub path: String, pub old_path: Option<String>,
    pub status: FileStatus,               // Added | Modified | Deleted | Renamed | Copied | TypeChanged | Untracked | Conflicted
    pub additions: u32, pub deletions: u32,
    pub binary: bool, pub too_large: bool,
    pub old_mode: Option<u32>, pub new_mode: Option<u32>,
}
pub struct FileDiff {
    pub path: String,
    pub hunks: Vec<Hunk>,
    pub binary: bool, pub too_large: bool,
    pub truncated_lines: u32,             // lines cut at MAX_DIFF_LINE_BYTES
}
pub struct Hunk { pub old_start: u32, pub old_lines: u32, pub new_start: u32, pub new_lines: u32, pub header: String, pub lines: Vec<DiffLine> }
pub struct DiffLine { pub kind: LineKind /* Context | Added | Removed | NoNewlineMarker */, pub old_no: Option<u32>, pub new_no: Option<u32>, pub text: String }

pub struct CommitRequest { pub paths: Vec<String>, pub message: String, pub no_verify: bool, pub expected_head: Option<String> }
pub struct PushRequest { pub remote: Option<String>, pub set_upstream: bool }
pub struct PushOutcome { pub remote: String, pub remote_url: String, pub branch: String, pub pushed_commits: u32 }
pub enum MergeMode { NoFf, FfOnly }
pub struct MergeRequest { pub branch: String, pub into: String, pub mode: MergeMode, pub expected_branch_head: String }
pub struct PullRequestRequest { pub base: String, pub title: String, pub body: String, pub draft: bool }
pub enum BranchDeletion { Keep, IfMerged, Force }
```

Text fields carry UTF-8; a path or line that isn't valid UTF-8 is sent lossily with `U+FFFD` and the file is marked `binary: true` for display (proposal: Atrium's own git actions never take such a path from the client; §5.4).

### 3.3 Checks (`checks.rs`)

```rust
#[serde(transparent)] pub struct CheckRunId(pub String);    // "run_" + 16 hex

pub enum CheckTrigger {
    Manual,
    AfterTurn { thread_id: ThreadId, incarnation: u32, turn: u32 },
    Ready { thread_id: ThreadId },
}
pub enum CheckRunState { Queued { position: u32 }, Running { check: String }, Finished { outcome: RunOutcome } }
pub enum RunOutcome {
    Passed,
    Failed,
    Cancelled,
    /// The daemon stopped or crashed while it ran.
    Interrupted,
    /// Couldn't start: untrusted or invalid config, shared folder unusable, worktree missing.
    Error { message: String },
}
pub struct CheckRunSummary {
    pub run_id: CheckRunId,
    pub workspace_id: WorkspaceId,
    pub worktree_id: WorktreeId,
    pub thread_id: Option<ThreadId>,      // whose state the result drives (§5.3)
    pub trigger: CheckTrigger,
    pub state: CheckRunState,
    pub results: Vec<CheckResult>,        // one per selected check, in config order
    pub config_sha256: String,
    pub tree_before: Option<String>, pub tree_after: Option<String>,
    /// The working tree changed while the run ran (tree_before != tree_after).
    pub stale: bool,
    pub queued_at_ms: u64, pub started_at_ms: Option<u64>, pub finished_at_ms: Option<u64>,
}
pub struct CheckResult {
    pub name: String, pub command: String,
    pub status: CheckStatus,
    pub duration_ms: Option<u64>,
    pub output_bytes: u64,                // bytes kept
    pub dropped_bytes: u64,               // bytes cut by MAX_CHECK_OUTPUT_BYTES
}
pub enum CheckStatus {
    Pending, Running, Passed,
    Failed { exit_code: Option<i32>, signal: Option<i32> },
    TimedOut, Cancelled,
    /// Not run because an earlier check failed and fail_fast is on.
    Skipped,
    Error { message: String },            // spawn failure
}
pub struct ChecksSummary { pub run_id: CheckRunId, pub outcome: Option<RunOutcome>, pub stale: bool, pub passed: u32, pub failed: u32, pub finished_at_ms: Option<u64> }
```

### 3.4 Terminals (`terminal.rs`)

```rust
#[serde(transparent)] pub struct TerminalId(pub String);    // "term_" + 16 hex
pub struct TerminalSummary {
    pub terminal_id: TerminalId,
    pub worktree_id: WorktreeId,
    pub thread_id: Option<ThreadId>,      // opened from a thread's view
    pub title: String,                    // from OSC 0/2, ≤ 80 chars; default the shell's name
    pub cols: u16, pub rows: u16,
    pub state: TerminalState,
    pub created_at_ms: u64,
}
pub enum TerminalState { Running, Exited { code: Option<i32>, reason: TerminalEnd } }
pub enum TerminalEnd { ShellExited, Closed, WorktreeRemoved, DaemonStopped, DaemonRestarted { cleanup: Cleanup } }
pub enum StreamEnd { Detached, TerminalExited, RunFinished, Replaced, Error { message: String } }
```

### 3.5 Threads (`thread.rs`, rev 4)

```rust
pub enum Location {
    Home,
    /// A workspace folder: the root's main checkout (WorktreeKind::Main) or a linked worktree.
    Worktree { workspace_id: WorkspaceId, worktree_id: WorktreeId },
}
pub enum ThreadState {
    // … M1 states unchanged …
    /// The session is idle or ended and a check run for this thread is queued or running.
    ChecksRunning { run_id: CheckRunId },
    /// The last non-stale run for this thread failed.
    ChecksFailed { run_id: CheckRunId },
    /// The user marked the thread ready and its run passed (or no checks are configured: run_id None).
    ReadyForReview { run_id: Option<CheckRunId> },
}
pub enum InboxReason {
    // Declaration order is the ranking. New entries in place:
    StorageFull, Approval, Question, Failed,
    ChecksFailed,          // new
    CleanupUnverified,
    ReadyForReview,        // new
    Reply,
}
```

`ThreadSummary` is unchanged in shape; a thread's worktree, git and checks state come from `WorktreeSummary` (joined by `Location::Worktree`). The three new states follow §5.3's transition rules in `attention::next_state`.

### 3.6 Policy (`policy.rs`, rev 4.1)

```rust
pub enum RuleScope { Thread { thread_id: ThreadId }, Home, Workspace { workspace_id: WorkspaceId }, Global }
pub enum RememberScope { Thread, Home, Workspace, Global }
```

`RememberScope::Home` is offered only on Home threads and `Workspace` only on workspace threads; the daemon answers `Invalid` for the other one. Precedence (rev 4 §1 step 3): thread, then workspace or Home (they never both apply), then global.

### 3.7 Wire (`wire.rs`, rev 4)

**Stream frames, both directions.** `FrameKind::Stream` payload stays `[stream_id: u32 BE][bytes]`. The daemon allocates stream ids per connection (from 1, never reused on that connection) and announces each in a command response. A client may send stream frames only on a terminal stream it attached; each is at most `MAX_STREAM_INPUT_FRAME` bytes of payload. A client frame for an unknown or detached stream is dropped silently (a detach can race input); a client frame larger than the limit, or on a check-output stream, closes the connection as a protocol violation. Agent connections never get streams (they are still rejected).

**Lanes.** Each connection has three lanes, written in this order of priority: control, streams, events. Streams and events share the socket fairly: after `STREAM_QUANTUM_BYTES` from one, the writer serves the other if it has data, so a terminal flood can't starve replay and replay can't stall a terminal. Each stream has its own queue of at most `MAX_STREAM_QUEUE_BYTES`. On overflow the daemon drops that stream's queued bytes and sends `StreamLagged { stream_id }` on the control lane; the stream stays attached, and the client asks again (`AttachTerminal` replays the ring buffer, `OpenCheckOutput` replays the stored log).

**New `ClientMessage`:**
```rust
/// Workspaces, worktrees, terminals and the last check run of each worktree. Answered with
/// Response { Ok { "workspaces": [..], "worktrees": [..], "terminals": [..], "runs": [..] } },
/// then the Workspace*/Worktree*/CheckRun*/Terminal* messages below on the control lane.
SubscribeWorkspaces { request_id: u64 },
```

**`DaemonCommand` changes.** `StartThread` gains `#[serde(default)] location: LocationRequest` (absent: `Home`, so M1's shape still parses). Every new command needs `Authority::HumanControl`.

```rust
pub enum LocationRequest {
    #[default] Home,
    Existing { worktree_id: WorktreeId },
    NewWorktree { workspace_id: WorkspaceId, root_id: RootId, name: String, base: Option<String> },
}

// Workspaces
AddWorkspace { name: Option<String>, roots: Vec<String> },             // Value: WorkspaceSummary
UpdateWorkspace { workspace_id: WorkspaceId, name: Option<String>, settings: Option<WorkspaceSettings> }, // Value: WorkspaceSummary
AddRoot { workspace_id: WorkspaceId, path: String },                   // Value: WorkspaceSummary
RemoveRoot { workspace_id: WorkspaceId, root_id: RootId },
RemoveWorkspace { workspace_id: WorkspaceId },
GetConfig { workspace_id: WorkspaceId, root_id: RootId },              // Value: {"text": String|null, "state": ConfigState}
TrustConfig { workspace_id: WorkspaceId, root_id: RootId, sha256: String }, // Value: ConfigState
RefreshWorktrees { workspace_id: WorkspaceId },                       // re-runs discovery and status

// Worktrees
CreateWorktree { workspace_id: WorkspaceId, root_id: RootId, name: String, base: Option<String> }, // Value: WorktreeSummary (Creating)
RemoveWorktree { worktree_id: WorktreeId, discard_changes: bool, branch: BranchDeletion },

// Git
GetDiff { worktree_id: WorktreeId, scope: DiffScope },                // Value: DiffSummary
GetFileDiff { worktree_id: WorktreeId, scope: DiffScope, path: String, context: DiffContext }, // Value: FileDiff
GetCommitInfo { worktree_id: WorktreeId },   // Value: {"author": String, "hooks": [String], "head": String|null, "branch": String|null, "remotes": [{name, url}]}
Commit { worktree_id: WorktreeId, request: CommitRequest },           // Value: {"commit": String}
Push { worktree_id: WorktreeId, request: PushRequest },               // Value: PushOutcome
CreatePullRequest { worktree_id: WorktreeId, request: PullRequestRequest }, // Value: {"url": String}
Merge { worktree_id: WorktreeId, request: MergeRequest },             // Value: {"commit": String}; runs in the root's main checkout
CancelGitOperation { worktree_id: WorktreeId },

// Checks
RunChecks { worktree_id: WorktreeId, checks: Option<Vec<String>>, thread_id: Option<ThreadId> }, // Value: CheckRunSummary
CancelCheckRun { run_id: CheckRunId },
ListCheckRuns { worktree_id: WorktreeId, limit: u32 },                 // Value: Vec<CheckRunSummary>, newest first
OpenCheckOutput { run_id: CheckRunId, check: String, follow: bool },  // Value: {"stream_id": u32}; stored bytes, then live if follow
MarkReady { thread_id: ThreadId },

// Terminals
OpenTerminal { worktree_id: WorktreeId, thread_id: Option<ThreadId>, cols: u16, rows: u16 }, // Value: TerminalSummary
AttachTerminal { terminal_id: TerminalId, cols: u16, rows: u16 },     // Value: {"stream_id": u32}; ring buffer first, then live
ResizeTerminal { terminal_id: TerminalId, cols: u16, rows: u16 },
DetachStream { stream_id: u32 },
CloseTerminal { terminal_id: TerminalId },
```

**New `ServerMessage`** (control lane): `WorkspaceUpdated { workspace }`, `WorkspaceRemoved { workspace_id }`, `WorktreeUpdated { worktree }`, `WorktreeRemoved { worktree_id }`, `CheckRunUpdated { run }`, `TerminalUpdated { terminal }`, `StreamClosed { stream_id, reason: StreamEnd }`, `StreamLagged { stream_id }`. A worktree's `git` and `checks` fields change through `WorktreeUpdated`; thread states through M1's `ThreadUpdated`.

**New `ErrorCode`s:** `UnknownTarget` (workspace, root, worktree, run, terminal or stream), `Precondition` (the message says which: dirty main checkout, wrong branch, head moved, a live session or terminal attached, …), `Conflict` (merge aborted, nothing changed), `GitFailed` (stderr tail in the message), `Untrusted` (atrium.toml not trusted at these bytes), `LimitReached`, `Busy` (another git write runs on this root).

### 3.8 Limits (`limits.rs`, new section "Workspaces")

| Constant | Value | Past it |
|---|---|---|
| `MAX_WORKSPACES` | 64 | `LimitReached` |
| `MAX_ROOTS_PER_WORKSPACE` | 8 | `LimitReached` |
| `MAX_OWNED_WORKTREES_PER_ROOT` | 128 | `LimitReached` |
| `MAX_NAME_CHARS` | 80 (workspace), slug 40 (`WORKTREE_SLUG_MAX`) | `Invalid` |
| `ATRIUM_TOML_MAX_BYTES` | 256 KiB | `ConfigState::TooLarge`; no checks |
| `MAX_CHECKS_PER_ROOT` | 32 | config error |
| `MAX_CHECK_COMMAND_BYTES` | 8 KiB | config error |
| `CHECK_DEFAULT_TIMEOUT` / `CHECK_MAX_TIMEOUT` | 30 min / 6 h | `TimedOut`, group killed |
| `CHECK_KILL_GRACE` | 5 s | SIGKILL of the group |
| `MAX_CHECK_OUTPUT_BYTES` | 8 MiB per check: first 1 MiB + last 7 MiB kept | `dropped_bytes` counts the middle |
| `MAX_CHECK_CONCURRENCY` | 8 (default 1 per workspace, 2 global) | clamped |
| `MAX_QUEUED_RUNS_PER_WORKSPACE` | 64 | `LimitReached` |
| `CHECK_RUNS_KEPT_PER_WORKTREE` | 20 | oldest run and its logs deleted |
| `GIT_READ_TIMEOUT` | 30 s | `GitError::Timeout` |
| `GIT_WORKTREE_TIMEOUT` | 5 min | same; partial state recovered (§5.2) |
| `GIT_COMMIT_TIMEOUT` / `GIT_PUSH_TIMEOUT` / `GIT_MERGE_TIMEOUT` | 10 min / 5 min / 2 min | same |
| `GIT_STDERR_TAIL_BYTES` | 16 KiB | head dropped |
| `MAX_GIT_OUTPUT_BYTES` | 64 MiB read from one git command | the result is marked truncated |
| `MAX_DIFF_FILES` | 5,000 | `omitted_files` |
| `MAX_FILE_DIFF_BYTES` | 4 MiB per side | `too_large: true`, counts only |
| `MAX_DIFF_LINE_BYTES` | 16 KiB | line cut, `truncated_lines` |
| `MAX_COMMIT_MESSAGE_BYTES` | 64 KiB | `Invalid` |
| `MAX_COMMIT_PATHS` | 10,000 | `Invalid` |
| `STATUS_DEBOUNCE` | 300 ms per worktree | — |
| `MAX_TERMINALS` / `MAX_TERMINALS_PER_WORKTREE` | 32 / 8 | `LimitReached` |
| `TERMINAL_RING_BYTES` | 2 MiB per terminal | oldest bytes dropped |
| `TERMINAL_HANGUP_GRACE` | 2 s | SIGKILL of the group |
| `TERMINAL_COLS` / `TERMINAL_ROWS` | 2..=1000 / 1..=500 | `Invalid` |
| `MAX_STREAMS_PER_CONNECTION` | 64 | `LimitReached` |
| `MAX_STREAM_INPUT_FRAME` | 64 KiB | connection closed |
| `MAX_STREAM_QUEUE_BYTES` | 4 MiB per stream per connection | `StreamLagged` |
| `STREAM_QUANTUM_BYTES` | 64 KiB | — |

All values are proposals except where PLAN §4 gives them; the task that hits a limit in a measured run brings numbers, and a change is a CR.

## 4. Store schema (`0002_workspaces.sql`)

A new migration, one transaction, recorded in `schema_migrations` (`m1.md` §7). `0001_init.sql` is not edited (the M1 gate's note: real user data exists from now on). A failed migration rolls back and the daemon refuses to start.

```sql
CREATE TABLE workspaces (
    workspace_id  TEXT PRIMARY KEY,
    name          TEXT NOT NULL,
    settings      TEXT NOT NULL,                -- WorkspaceSettings (JSON)
    removed       INTEGER NOT NULL DEFAULT 0,
    created_ms    INTEGER NOT NULL,
    updated_ms    INTEGER NOT NULL
);

CREATE TABLE roots (
    root_id         TEXT PRIMARY KEY,
    workspace_id    TEXT NOT NULL REFERENCES workspaces(workspace_id),
    position        INTEGER NOT NULL,
    path            TEXT NOT NULL,              -- canonical main-worktree top level
    common_dir      TEXT NOT NULL,              -- canonical git common dir
    trusted_sha256  TEXT,                       -- atrium.toml bytes the user trusted; NULL: none
    trusted_ms      INTEGER,
    removed         INTEGER NOT NULL DEFAULT 0
);
-- A folder belongs to at most one live workspace.
CREATE UNIQUE INDEX roots_live_path ON roots (path) WHERE removed = 0;

CREATE TABLE worktrees (
    worktree_id   TEXT PRIMARY KEY,
    root_id       TEXT NOT NULL REFERENCES roots(root_id),
    path          TEXT NOT NULL,
    kind          TEXT NOT NULL,                -- 'main' | 'owned' | 'discovered'
    branch        TEXT,
    base_name     TEXT,
    base_commit   TEXT,
    state         TEXT NOT NULL,                -- WorktreeState (JSON)
    created_ms    INTEGER NOT NULL,
    updated_ms    INTEGER NOT NULL,
    removed_ms    INTEGER
);
CREATE UNIQUE INDEX worktrees_live_path ON worktrees (path) WHERE removed_ms IS NULL;

ALTER TABLE threads ADD COLUMN worktree_id TEXT REFERENCES worktrees(worktree_id);
CREATE INDEX threads_by_worktree ON threads (worktree_id) WHERE worktree_id IS NOT NULL;

CREATE TABLE check_runs (
    run_id          TEXT PRIMARY KEY,
    workspace_id    TEXT NOT NULL,
    worktree_id     TEXT NOT NULL REFERENCES worktrees(worktree_id),
    thread_id       TEXT,
    trigger         TEXT NOT NULL,              -- CheckTrigger (JSON)
    state           TEXT NOT NULL,              -- 'queued' | 'running' | 'finished'
    outcome         TEXT,                       -- RunOutcome (JSON)
    selected        TEXT NOT NULL,              -- check names (JSON array), config order
    config_sha256   TEXT NOT NULL,
    tree_before     TEXT,
    tree_after      TEXT,
    stale           INTEGER NOT NULL DEFAULT 0,
    queued_ms       INTEGER NOT NULL,
    started_ms      INTEGER,
    finished_ms     INTEGER
);
CREATE INDEX check_runs_by_worktree ON check_runs (worktree_id, queued_ms);
CREATE INDEX check_runs_open ON check_runs (state) WHERE state != 'finished';

CREATE TABLE check_results (
    run_id         TEXT NOT NULL REFERENCES check_runs(run_id),
    position       INTEGER NOT NULL,
    name           TEXT NOT NULL,
    command        TEXT NOT NULL,
    status         TEXT NOT NULL,               -- CheckStatus (JSON)
    started_ms     INTEGER,
    finished_ms    INTEGER,
    output_bytes   INTEGER NOT NULL DEFAULT 0,
    dropped_bytes  INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (run_id, position)
);

CREATE TABLE terminals (
    terminal_id   TEXT PRIMARY KEY,
    worktree_id   TEXT NOT NULL REFERENCES worktrees(worktree_id),
    thread_id     TEXT,
    state         TEXT NOT NULL,                -- TerminalState (JSON)
    created_ms    INTEGER NOT NULL,
    ended_ms      INTEGER
);

-- Every process the daemon starts besides provider sessions (M1 gate note: several per thread).
CREATE TABLE processes (
    owner_kind   TEXT NOT NULL,                 -- 'check_run' | 'terminal' | 'git'
    owner_id     TEXT NOT NULL,                 -- run_id | terminal_id | worktree_id
    identity     TEXT NOT NULL,                 -- ProcessIdentity (JSON)
    started_ms   INTEGER NOT NULL,
    PRIMARY KEY (owner_kind, owner_id)
);
```

- Check output is **not** in SQLite: each check's kept bytes go to `data_dir/checks/<run_id>/<position>.log` (mode 0600, `O_NOFOLLOW`, created new), so the store stays small and `VACUUM INTO` snapshots stay fast. They are inside Atrium's data dir, which agents can neither read nor write (`atrium-self`).
- Writes follow `m1.md` §7: one writer task, quotas, read-only on low disk (a check run can't start while the store is read-only: `RunOutcome::Error`; terminals keep working).
- `RuleScope::Workspace` is stored inside the rule's JSON, so `rules` doesn't change. A rule whose workspace was removed is kept and listed with `invalid_reason: "workspace removed"`, and never matches.
- Pruning: when a run finishes, runs past `CHECK_RUNS_KEPT_PER_WORKTREE` for that worktree are deleted with their logs, in the same writer step. Removing a worktree deletes its runs, results and logs.

## 5. Daemon behaviour

### 5.1 Workspaces and roots

- `AddWorkspace` / `AddRoot` validate each path: absolute; exists; canonical; `git rev-parse --show-toplevel` equals it and `--git-common-dir` is its own `.git` (a main worktree, not a linked one and not bare); not `/`, not `~` itself, not inside Atrium's data, runtime or config dirs, and not a root of another live workspace. Failure: `Invalid` with the reason. The name defaults to the first root's folder name.
- A root under a known cloud-sync folder (macOS `~/Library/Mobile Documents`, `~/Library/CloudStorage`, and `~/Documents`/`~/Desktop` when iCloud Desktop & Documents is on; `~/Dropbox`, `~/OneDrive` on both) sets `cloud_synced: true`, and the UI shows the `docs/agents/README.md` warning. It is not refused (principle 7). (proposal)
- On add, the daemon runs discovery: the main worktree becomes a `Main` record; every other entry of `git worktree list --porcelain` becomes `Discovered`. Discovery runs again on `RefreshWorktrees`, at daemon start and after any worktree command. A recorded worktree whose folder or registration is gone becomes `Missing`; a discovered one that reappears goes back to `Ready`.
- `RemoveWorkspace` and `RemoveRoot` refuse (`Precondition`) while a thread located there has a live session, or a check run or terminal is active there. Otherwise they archive those threads (M1's `ArchiveThread`) and mark the records removed. **They never delete files, worktrees or branches.**
- `atrium.toml` is read from the **root's main checkout only**, never from a linked worktree (§6.3). It is re-read when a check run is enqueued, on `GetConfig`, and on discovery.

### 5.2 Worktree lifecycle

**Naming (proposal; `[worktree]` keys override).**
- Slug: the requested `name`, lowercased, runs of characters outside `[a-z0-9]` turned into one `-`, trimmed, at most `WORKTREE_SLUG_MAX` chars; empty becomes `thread`.
- Branch: `{branch_prefix}{slug}`, with `branch_prefix` default `atrium/`. If the branch exists, `-2`, `-3`, … is appended (up to `-99`, then `Precondition`). The result must pass `git check-ref-format --branch`.
- Folder: `{dir}/{slug}` with `dir` default `<root's parent>/<root's name>-wt` (for `~/atrium`: `~/atrium-wt/<slug>`, the project's own convention). The same suffix rule applies. `dir` must be absolute after expanding a leading `~/`, must not be inside the root or inside Atrium's data/runtime/config dirs, and every existing component must be owned by the user and not group- or world-writable. Otherwise `CreateWorktree` is `Invalid`.
- Base: the request's `base`, else `[worktree] base`, else the main checkout's current branch. It is resolved to a commit once; `BaseRef { name, commit }` is stored and never moves in stage 1 (base drift is M5).

**Create** (`CreateWorktree`, or `StartThread` with `NewWorktree`):
1. The writer stores the worktree row in state `Creating` (the response returns it), under the root's git lock (one git write per root at a time; `Busy` is never returned to `StartThread`, which waits).
2. `git worktree add -b <branch> <path> <base commit>`, with `GIT_WORKTREE_TIMEOUT`.
3. Success: state `Ready`, `WorktreeUpdated`. For `StartThread`, the thread is created in `Starting` at step 1 with `Location::Worktree`, and its session starts at step 3 with `cwd` = the worktree path. Failure: state `Failed { message }`; the thread (if any) goes to `Failed` with the same message and never starts a session; anything step 2 left is cleaned as in "crash recovery" below.

**Attach.** `StartThread { location: Existing { worktree_id } }` works for `Main`, `Owned` and `Discovered` worktrees in state `Ready`. Several threads may share a worktree; the new-thread dialog says so when one is already there.

**Remove** (`RemoveWorktree`, or the archive dialog, §7.6). Only `Owned` worktrees; `Main` and `Discovered` are refused with `Precondition` ("Atrium didn't create this worktree"). Refused while a thread there has a live session, a terminal is running, or a check run is queued or running. Steps: state `Removing`; `git worktree remove <path>` (with `--force` only when `discard_changes`); then the branch per `BranchDeletion`: `Keep`; `IfMerged` → `git branch -d` (a refusal is reported, not an error); `Force` → `git branch -D`. Then `removed_ms` is set, the threads located there are archived, runs and logs deleted, `WorktreeRemoved` sent. **No unmerged branch and no uncommitted change is ever deleted without the request saying so.**

**Crash recovery** (at daemon start, after M1's recovery, before any worktree command is served; reconnecting clients are served meanwhile):
- `Creating`: if `git worktree list` has the path on the expected branch, the row becomes `Ready` (its thread stays `Failed { "interrupted while creating the worktree" }`, resumable by starting a new thread there). If not, `git worktree prune`; the folder is removed only if it exists, is empty, and its device and inode match the ones recorded after step 2 started; otherwise it is left and the row is `Failed` with the path in the message. A branch created by the failed step is deleted with `git branch -d` only if it still points at `base_commit`.
- `Removing`: re-checked the same way; it ends `removed` or back to `Ready`.
- Any `Ready` or `Missing` record is re-checked by discovery.
- git lock files: if a `git` process recorded in `processes` was killed by recovery and `index.lock` (or `HEAD.lock`, `MERGE_HEAD` with no merge running…) is left in its gitdir, the worktree becomes `Locked { lock_path }`. **Atrium never deletes a lock file;** the UI says "remove it if no git process is running" and offers the terminal.

### 5.3 The checks runner

**Configuration** (`atrium.toml` in the main checkout; PLAN §3.5 plus stage 1's proposals):

```toml
[checks]
fmt    = "cargo fmt --all --check"
clippy = { command = "cargo clippy --workspace -- -D warnings", timeout = "45m" }
test   = "cargo test --workspace"

[checks.policy]
run_after = "turn"        # turn | done | manual
auto_fix_attempts = 2     # parsed; stage 2

[checks.runner]           # proposal (D-123)
concurrency = 1           # runs at once in this workspace; a workspace setting overrides it per machine
fail_fast = false
prepare = ""              # run first in each run, in the worktree; its failure fails the run
env = { CARGO_TARGET_DIR = "${ATRIUM_SHARED_DIR}/target" }

[worktree]                # stage 1 keys only (proposal); copy/setup/teardown/ports are stage 2
dir = "~/atrium-wt"
branch_prefix = "atrium/"
base = "dev"

[git]                     # proposal
merge = "no-ff"           # no-ff | ff-only
```

- Check names: `[a-z0-9_-]{1,64}`, unique; order is file order. A check is a string or `{ command, timeout }`; `timeout` is `"<n>s|m|h"` up to `CHECK_MAX_TIMEOUT`.
- `env` values may use `${ATRIUM_SHARED_DIR}`, `${ATRIUM_WORKTREE}`, `${ATRIUM_ROOT}` and `${HOME}` only; any other `$` is a config error. Keys must be portable names and not `PATH`, `HOME`, `LD_*`, `DYLD_*`, `ATRIUM_*`.
- Unknown keys in `[checks.*]`, `[worktree]` and `[git]` are config errors; known stage-2 keys (`copy`, `setup`, `teardown`, `ports`, `[preview]`, `[review]`, `[[schedules]]`, `[routing]`) go to `deferred_keys` and are shown as "not used yet". Unknown top-level tables are ignored with a notice.
- A config with errors runs nothing: runs end `Error { message }`.

**The shared build folder (D-123).** Each workspace has one: `shared_dir` from the workspace settings, else `$XDG_CACHE_HOME/atrium/shared/<workspace_id>` (Linux; `~/.cache` if unset) or `~/Library/Caches/Atrium/shared/<workspace_id>` (macOS), created 0700. It is exported to checks as `ATRIUM_SHARED_DIR`; the project's `env` decides what goes there (for Rust, `CARGO_TARGET_DIR`). Settings show its size and a "Clear" button (only when no run is active). It is never inside Atrium's data dir.

**Queue.**
- One FIFO queue per workspace, at most `concurrency` runs at once in it, and at most `checks_global_concurrency` (a setting, default 2, 1..=`MAX_CHECK_CONCURRENCY`) across workspaces. Default per workspace: 1, which is D-123's "one task at a time in one shared build folder".
- At most one **queued** run per worktree: a new request for a worktree that already has one queued replaces its trigger, thread and selected checks, and keeps its place. A request while a run of the same worktree is running queues a new run.
- A run starts only if the root's `atrium.toml` bytes still hash to a trusted value and parse; else it ends `Error` (`Untrusted` for the command that asked, if it is still waiting).
- A new turn in a thread cancels that thread's **queued** `AfterTurn` run (its files are about to change); a running one continues and is likely to finish `stale`.

**Triggers.**
- `Manual`: `RunChecks`.
- `AfterTurn`: when `auto_checks` is on for the workspace **and** `run_after = "turn"`, on `TurnCompleted { outcome: Completed }` of a thread in a worktree.
- `Ready`: `MarkReady { thread_id }`, when `run_after = "done"`, or any time the user marks a thread ready (stage 1's "done": the agent can't signal it until stage 2's `checks_*` tools; proposal). With `auto_checks` off, `MarkReady` still enqueues (the user asked for it).

**A run.**
1. Compute `tree_before` with `Git::tree_fingerprint` (through `RunSink::fingerprint`).
2. Run `prepare` (if any), then each selected check in order, each as `/bin/sh -c <command>` in the worktree, in its own process group through `atrium_host::supervise`, recorded in `processes` before it is waited on. stdin is `/dev/null`; stdout and stderr are one pipe, so output keeps its order. The environment is the daemon's (with its login-shell `PATH`, M1-22) minus every `ATRIUM_*` variable, plus `ATRIUM_SHARED_DIR`, `ATRIUM_WORKTREE`, `ATRIUM_ROOT`, `ATRIUM_CHECK`, `ATRIUM_RUN_ID`, `CLICOLOR_FORCE=1`, `TERM=xterm-256color`, then the config's `env`.
3. Output goes to the check's log (§4 cap) and live to every `OpenCheckOutput { follow: true }` stream.
4. A check that exceeds its timeout gets SIGTERM to its group, then SIGKILL after `CHECK_KILL_GRACE`, and is `TimedOut`. With `fail_fast`, the checks after a failure are `Skipped`.
5. Compute `tree_after`; `stale = tree_before != tree_after`. The outcome is `Passed` if every check passed, else `Failed`.

**Cancellation.** `CancelCheckRun` on a queued run removes it (`Cancelled`); on a running one it sends SIGTERM to the current check's group, SIGKILL after the grace, marks the current and remaining checks `Cancelled`, and the run `Cancelled`. Removing a worktree or workspace cancels its runs first. Daemon shutdown cancels running runs as `Interrupted`.

**Crash recovery.** Recorded check processes are verified and killed as `m1.md` §10 kills provider groups (unverifiable identity: not killed, and the run's message says so). Runs that were `running` become `Interrupted`; `queued` runs stay queued and start again once recovery is done (principle 5).

**Thread states** (rules for `attention::next_state`, with new `Signal`s `ChecksQueued { run_id }`, `ChecksFinished { run_id, outcome, stale }`, `MarkedReady`):
- Session states win: while the thread is `Starting`, `Running`, `NeedsApproval`, `NeedsInput`, `Paused`, `Failed` or `Interrupted`, check signals change nothing visible (the worktree's `checks` still updates).
- From `Idle` or `Ended`: `ChecksQueued` → `ChecksRunning { run_id }`. `ChecksFinished`: `Passed` and not stale → `ReadyForReview { run_id }` if the thread was marked ready since its last turn, else back to `Idle`/`Ended`; `Failed` and not stale → `ChecksFailed { run_id }`; stale, `Cancelled`, `Interrupted` or `Error` → back to `Idle`/`Ended` (the panel shows why).
- `MarkedReady` with no checks configured → `ReadyForReview { run_id: None }` at once.
- `TurnStarted` leaves `ChecksFailed` and `ReadyForReview` (the thread is `Running` again) and clears the "marked ready" flag.
- Inbox: `ChecksFailed` and `ReadyForReview` items (§3.5 ranking). Notifications for both (settings `notify_checks_failed`, `notify_ready`, absent meaning on, as `m1.md` §8), at most one per thread per `NOTIFY_MIN_INTERVAL`, suppressed while the thread is focused.

### 5.4 Git operations

- **One program:** the user's `git` (found on the daemon's `PATH`), never a library, so behaviour matches what the user runs. `gh` likewise, only for `CreatePullRequest` and only when `Gh::available()` is `Ready`.
- **Every invocation** is spawned through `atrium_host::supervise` in its own process group, with a timeout from §3.8, killed on cancel or timeout, stdin `/dev/null`, and this environment on top of the daemon's: `GIT_TERMINAL_PROMPT=0`, `GIT_OPTIONAL_LOCKS=0` (reads never take the index lock an agent may be using), `GIT_PAGER=cat`, `PAGER=cat`, `LC_ALL=C`, `GIT_EDITOR=true`; `GIT_EXTERNAL_DIFF` and `GIT_DIFF_OPTS` removed.
- **Reads** (`status`, `diff`, `worktree list`, `rev-parse`, `rev-list`, the fingerprint) also pass `-c core.fsmonitor=false -c core.untrackedCache=false -c diff.external= -c core.hooksPath=/dev/null` and `--no-ext-diff --no-textconv --no-color`. Paths from the client are passed after `--`, never as options, and must be relative, inside the worktree after normalisation, and valid UTF-8 (`Invalid` otherwise).
- **What still runs code from repository config (known limit, stated in Settings → Security as `m1.md` §9 does for Home):** filter drivers (`filter.<name>.clean`) during status and diff, the user's `core.sshCommand` and credential helpers during push, and hooks during commit (shown and skippable, below). Writing the repository's config is outside every thread's folder, so it asks in every preset except FullAccess (§6.2).
- **Status refresh:** debounced by `STATUS_DEBOUNCE` per worktree, at most one computation per worktree at a time, triggered by: a `ToolCallFinished` of kind Edit, Delete, Move or Execute in a thread located there; `TurnCompleted`; 1 s after the last input on one of its terminals; a finished check run or git operation; `RefreshWorktrees`; and the app focusing that worktree's view (`SetFocus`). No file watcher (proposal: a watcher on a Rust worktree would see every `target/` write).
- **Commit** (`Commit`): `expected_head`, if given, must equal HEAD (`Precondition` otherwise). `git add -- <paths>` (tracked deletions included), then `git commit -F -` with the message on stdin, `--no-verify` only when asked. Author and signing are the user's git config. Returns the new commit id. Commits from Atrium are never amended (stage 1 has no amend).
- **Push** (`Push`): `git push [-u] <remote> <branch>:<branch>` where the branch is the worktree's current branch (detached HEAD: `Precondition`), and the remote is the request's, else the branch's upstream remote, else `origin`. **Never `--force` in any form; there is no option for it.** Credentials are the user's: the daemon never reads, stores or prompts for them; ssh agents and credential helpers work as they do in the user's shell; a needed prompt fails with the stderr tail and the UI suggests the terminal.
- **Pull request** (`CreatePullRequest`): `gh pr create --head <branch> --base <base> --title <t> --body-file - [--draft]` after checking the branch has an upstream. The URL is shown and stored on the worktree's last-PR field. Atrium never reads `gh`'s config files.
- **Merge** (`Merge`, "merges are local"): runs in the root's **main checkout**, which must be on `request.into`, have no staged or unstaged changes to tracked files and no operation in progress; `expected_branch_head` must equal the branch's tip. `git merge --no-ff --no-edit <branch>` or `--ff-only`, per the request (default from `[git] merge`). On a conflict: `git merge --abort`, `Conflict { paths }`, nothing changed. No checks are re-run and nothing is pushed (the merge queue is M5).
- **Concurrency:** one git write (worktree add/remove, branch delete, commit, merge, push) per root at a time; a second gets `Busy`. Reads don't wait for writes. `CancelGitOperation` kills the running write on that worktree's root.

### 5.5 Terminals

- The daemon owns every PTY (`atrium_host::pty`, `portable-pty`), as PLAN §3.1 says. The shell is the user's login shell from the passwd entry (`getpwuid`), started with `-l`, falling back to `/bin/sh`; cwd is the worktree path. Environment: the daemon's minus `ATRIUM_*`, plus `TERM=xterm-256color`, `COLORTERM=truecolor`, `ATRIUM_WORKTREE`, and `ATRIUM_THREAD_ID` when opened from a thread.
- Output is read continuously into the terminal's ring buffer (`TERMINAL_RING_BYTES`) and copied to each attached stream. **The PTY is never blocked by a slow client:** a client that falls behind gets `StreamLagged` (§3.7), never back-pressure on the shell.
- `AttachTerminal` sends the ring buffer first, then live output; several clients (windows) may attach to one terminal; input from any of them goes to the PTY in arrival order; the last `ResizeTerminal` wins.
- Lifetime: a terminal outlives windows and app restarts (the daemon keeps it). It ends when its shell exits, on `CloseTerminal` (SIGHUP to the group, SIGKILL after `TERMINAL_HANGUP_GRACE`), when its worktree is removed, or when the daemon stops. Its process group is recorded in `processes`; after a daemon crash it is verified and killed like a provider group and the terminal becomes `Exited { DaemonRestarted { cleanup } }`. Ring buffers are memory only and are lost then.
- Terminal input comes only from App (or Dev) connections. Agents have no way to read or write a terminal in stage 1.

## 6. Security and policy

### 6.1 What goes through the gate, and what doesn't

| Actor | Action | Through the policy gate? |
|---|---|---|
| Agent in a workspace thread | every tool call the adapter intercepts | **Yes**, rev 4 as amended by D-218, with §6.2's presets and the thread's folder |
| Agent | `git commit`, `git push` as shell commands | Yes, as any command; force-push to a protected branch stays hard-denied |
| Human, from the UI | commit, push, PR, merge, worktree create/remove | No: commands from the App connection (`Authority::HumanControl`), each from an explicit click |
| Human | typing in a terminal | No: the terminal is the user's own shell |
| Daemon | check runs | No: a run executes the worktree's code, including code an agent wrote, outside approvals. Hence §6.3. |
| Daemon | its own git reads | No; hardened (§5.4), residual stated |

### 6.2 Presets and the thread's folder **[D-013]**

The M1 gate review asked for written semantics before worktrees widen the write surface. Proposal (rev 4 §2's outcomes apply unchanged; this table only says what each preset does with **Clear** parts):
- **The thread's folder** is the worktree path (or, for a `Main` worktree, the root). It is what rev 4 and the hard-deny list call "the thread's folder" (`recursive-delete-outside-cwd`) and the session's `cwd`. `PolicyInput` gains `folder: Option<&Path>` and `git_dirs: &[PathBuf]` (the worktree's gitdir and the common dir, resolved).
- **Careful:** Clear reads and searches are allowed (Home's read rules, credential stores ask); everything else asks.
- **Normal (default for workspace threads):** as Careful, plus file-tool edits, deletes and moves (not shell commands) whose every path is inside the thread's folder and not inside a git dir or a `.git` file are allowed. Commands ask unless a rule or Home's read-only list allows them.
- **Trusted:** every Clear part is allowed; Unread asks (rev 4 §2's "until M2 decides" is decided: it stays Ask).
- **FullAccess:** unchanged from rev 4.
- In every preset: a directory change asks (D-218, unchanged, not rememberable); hard deny wins; writing a git dir (hooks, config) or `atrium.toml` in the **main checkout** is outside a linked worktree's folder, so it asks except in Trusted and FullAccess. Writing to Atrium's shared build folder is an ordinary path.
- Provider modes: workspace threads use `PermissionPolicy::Ask` (Codex `workspace-write` with the worktree as its root, `approval_policy=untrusted`; Claude's default mode with the gate), FullAccess as in M1. Known limit (stated in the thread header): Codex's sandbox can't write the common git dir, so a Codex agent in a linked worktree can't `git commit`; the user commits from Atrium.
- `RememberScope::Workspace` is offered on workspace threads.
- Each workspace has `default_preset` (Normal); the new-thread dialog offers every preset; FullAccess stays the user's explicit choice, never a default (D-011).

### 6.3 `atrium.toml` trust and automatic checks **[D-013]**

An agent can edit `atrium.toml` and anything a check runs. So (proposal):
- **The commands come from the main checkout's `atrium.toml`, never a linked worktree's,** so an agent in a worktree can't change what the daemon runs by editing its copy. A branch's new checks apply after it is merged and trusted.
- **Trust is by content.** The first time a root's file is seen, and each time its bytes change, the workspace shows "Review atrium.toml" with the full text and the parsed checks; `TrustConfig` records the SHA-256 the user saw. A run checks the hash at start; a mismatch is `Untrusted`. Atrium never runs an untrusted file's commands.
- **Automatic runs are opt-in per workspace** (`auto_checks`, default off), with this text on the switch: "Checks run the code in the worktree, including code an agent wrote, without asking. Turn on only for agents and presets you'd let run their own tests." With it off, `run_after = "turn"` behaves like `manual`, and the thread header says so. Manual runs and `MarkReady` always work.

### 6.4 Never automatic, and privacy defaults

- **Push, PR creation, merge, worktree removal and branch deletion are never automatic.** No setting, trigger or agent call starts them in stage 1. Each shows what it will do (remote and URL, branch, commit count; target and mode; what will be deleted) before it runs.
- Nothing leaves the machine except a push or PR the user starts. No telemetry. `gh` runs only on that click.
- Check logs live in Atrium's data dir (0600), never readable by agents; they are redacted on export like transcripts if export ever includes them (it doesn't in stage 1).
- Nothing heavy runs in the background: no file watchers, no periodic fetch, no indexing. The shared build folder grows only from checks the user enabled.

### 6.5 The app and the stream channel

- **Daemon authentication (proposal, from the M1 gate review).** Before sending any command after `Welcome`, the app checks the socket peer: Linux `SO_PEERCRED` pid → `/proc/<pid>/exe` equals the `atriumd` next to the app's own executable; macOS the peer's audit token → its code path equals that `atriumd` (code signature from M8). A mismatch closes the connection and shows "Atrium couldn't verify its daemon". This matters from stage 1 because commit, push and merge act on the user's repositories.
- Terminal output is untrusted: xterm.js runs with OSC 52 (clipboard write) off, no image protocols, OSC 8 links opened only on click with `m1.md` §12's rules (http, https, mailto; full URL on hover), titles cut to 80 chars and shown as text.
- No string from a terminal, a check log, a diff or `atrium.toml` selects a Tauri command, window label or capability. File names in the diff view are text.

## 7. Frontend

All views follow `ui-direction` and M1's tokens. Keyboard shortcuts below are proposals; M2S1-10 checks them against the app's existing table and the palette lists every one.

### 7.1 Sidebar: workspaces
- Under Inbox and Home: one section per workspace (name, roots when there are several), each listing its worktrees (branch, `+a −d`, checks badge: none / running / passed / failed / stale) with their threads nested (M1's thread card). `Main` worktrees first, then owned, then discovered (collapsed by default).
- "Add folder…" (`⌘⇧O`, and the palette) opens the native folder picker, then `AddWorkspace`; errors show inline.
- Workspace menu: Rename, Settings (§7.7), Refresh, Remove (with §5.1's wording: "nothing on disk is deleted").
- States: loading (skeleton), empty ("Add a folder to start"), root `Missing` config (no badge), `cloud_synced` warning icon, worktree `Missing`/`Failed`/`Locked` with their message on hover.

### 7.2 New thread
- `⌘N` in a workspace (Home when none is selected). Fields: first message, provider/model/effort (M1), preset (default from the workspace), location: **New worktree** (default; name, editable branch preview, base picker with the root's local branches), **Existing worktree** (list), **Main checkout**.
- The thread opens at once in `Starting` with "Creating worktree…"; failure shows the git message in the thread.

### 7.3 Thread header
- A location chip: branch @ short path (click: reveal in the file manager), base name, `ahead_of_base` and changed-file count; the preset; "checks: automatic / manual (automatic runs are off for this workspace)"; Mark ready (`⌘⇧Enter` when the composer is empty).

### 7.4 Right panel: Details, Changes, Checks, Terminal
The panel's tabs become Details (M1), **Changes**, **Checks**, **Terminal** (`⌘⌥1`…`⌘⌥4`; `⌃\`` toggles Terminal). They follow the thread's worktree, or the worktree selected in the sidebar.

**Changes (diff view).**
- Scope switch: Since base (default) / Uncommitted / a commit (from `git log base..HEAD`, at most 200).
- File list: status letter, path, `+a −d`; filter box; `j`/`k` move, `Enter` opens. Binary, too-large and omitted files are listed with that label.
- File view: read-only CodeMirror 6, unified by default, split with `s`; syntax highlighting by extension; `n`/`p` next/previous hunk; "Show whole file" (`DiffContext::Full`); long lines wrap.
- Refreshes when the worktree's `GitSummary.computed_at_ms` changes, keeping the open file and scroll position; `r` refreshes now.
- States: loading, no changes, git error (message + retry), worktree missing.
- Actions: **Commit…** (`⌘⇧C`), **Push** (when ahead of upstream or no upstream), **Create PR…** (when `gh` is ready and the branch is pushed), **Merge into…** (owned or discovered linked worktrees).

**Commit dialog.** Changed files with checkboxes (all checked), message (subject length shown, 72 as a soft mark), author line, "Runs hooks: pre-commit, commit-msg" with **Skip hooks** (off), **Commit** (`⌘Enter`) and **Commit and push** (`⌘⇧Enter`, which still shows the push confirmation). Errors (hook failure output, `Precondition`) appear inside the dialog without losing the message.

**Push confirmation.** "Push 3 commits on `atrium/foo` to `origin` (git@github.com:…)", Push / Cancel; progress with Cancel (`CancelGitOperation`).

**PR dialog.** Base (default the worktree's base name), title (default: the last commit's subject), body, Draft; result link.

**Merge dialog.** "Merge `atrium/foo` into `dev` in `~/atrium` (no-ff)", the preconditions as a checklist, Merge / Cancel; a conflict lists the files and says nothing changed.

**Checks.**
- Run list for the worktree (newest first): trigger, outcome, stale mark, per-check status chips, duration. **Run checks** (`⌘⇧R`; a menu to pick some), **Cancel** (`⌘.`).
- Selecting a check shows its output in a read-only xterm.js (follows live while running), with "N bytes cut" where output was capped.
- Config banner: missing / errors (with lines) / "Review atrium.toml" (untrusted) / deferred keys listed.

**Terminal.**
- Tabs of the worktree's terminals, "+" (`⌘T` while the panel has focus), close (`⌘W` in the terminal asks if the shell has children running).
- xterm.js with the WebGL addon, falling back to the DOM renderer when WebGL isn't available (WebKitGTK, PLAN §6), fit addon, 10,000 lines of scrollback in the client, bracketed paste, copy on select off, `⌘C`/`⌘V` (Linux `Ctrl+Shift+C/V`).
- `StreamLagged`: re-attach and show "output skipped while the window was behind".
- Exited terminals stay readable with "Exited (code)" and a Restart button.

### 7.5 Inbox
- `ChecksFailed` cards: the thread, the failing checks, the first 3 lines of the first failure's output tail, actions Open / Re-run. `ReadyForReview` cards: the thread, branch, `+a −d`, checks passed; Open (to Changes). `⌘J`/`⌘⇧J` include them.

### 7.6 Archive with a worktree
Archiving a thread whose owned worktree has no other thread asks: **Keep worktree and branch** (default), **Remove worktree** (disabled with the reason when there are uncommitted changes, unless "Discard N changed files" is checked), and "Delete branch if merged". Discovered and main worktrees are never offered for removal.

### 7.7 Workspace settings
Name; roots (add/remove); default preset; `atrium.toml` review and trust; automatic checks (with §6.3's text); runner concurrency for this machine; shared build folder (path, size, Clear); notifications for checks failed and ready.

## 8. Performance acceptance

Measured as in `m1.md` §14: every number from a committed command, same statistics, same machine conditions (D-111), Linux and macOS. Budgets PLAN §4 already has stay gated as in M1, now with workspaces present; the rest are proposals.

| Budget | Statistic that gates stage 1 | Reported, not gated |
|---|---|---|
| Cold start < 400 ms (PLAN §4) with 5 workspaces, 50 worktrees, 200 threads in the store | as M1: 30 warm launches, median < 400 ms, p90 < 450 ms | — |
| App idle memory < 150 MB (Linux < 165 MB), one window, sidebar showing 50 worktrees, no terminal open | as M1 (9 launches, median of 1 Hz samples) | with Changes open on a 300-file diff and one terminal with 10k lines: reported; proposal: ≤ +40 MB |
| Daemon idle RSS < 50 MB (PLAN §4) with 50 worktrees known, no terminal | as M1 | each idle terminal with a full ring: proposal ≤ +3 MB |
| Reconnect < 100 ms (PLAN §4) with 4 terminals attached | p95 of 20 < 100 ms to the workspace and inbox state; terminal rings follow | time to the last ring byte |
| Terminal echo (proposal) | keystroke → glyph painted p95 < 30 ms idle; < 50 ms while another terminal of the same window prints 20 MB/s | p99 |
| Terminal throughput (proposal) | 100 MB (`head -c 75000000 /dev/urandom \| base64`) through daemon → client → xterm.js in < 10 s; input never lost; ≤ 5 % of frames over 33 ms during it | MB/s, daemon CPU |
| Diff (proposal), on the Atrium repo with a synthetic change of 300 files / 20k lines | `GetDiff` + list rendered p95 < 250 ms; first file view p95 < 150 ms; scrolling a 10k-line file diff ≤ 1 % frames over 16.7 ms (D-111/D-196 reading) | daemon time alone |
| Status refresh (proposal), Atrium repo | `Git::status` p95 < 150 ms | macOS APFS vs Linux ext4 |
| Worktree creation (proposal), Atrium repo (~1.5k files) | p95 of 10 < 2 s from `CreateWorktree` to `Ready` | — |
| Checks runner overhead (proposal) | queue → first check's spawn < 200 ms; a check printing 50 MB keeps the app within the streaming rule (§14 of M1) | log write rate |

## 9. The move-in (PLAN §8.7, D-195)

At stage 1's gate the project moves into Atrium. What must work, each checked in a **recorded rehearsal** (`docs/demos/M2S1-move-in.md`) of one real small task, end to end, on Linux and on macOS:

1. **A stable Atrium, apart from development builds.** `scripts/install-stable` builds `main` with `--profile perf` (release daemons refuse the app until M8, D-200/D-202) into `~/.local/opt/atrium/<commit>/` (macOS: `~/Applications/Atrium Stable.app`), writes its development identity there, and starts it on the default data paths. **Every development run uses `ATRIUM_HOME`** (`pnpm tauri dev`, `m1_demo.py`, `m2s1_demo.py`, the benches): the scripts refuse to start without it when a daemon answers on the default socket, so a `dev` build never replaces the stable daemon or overwrites its identity file. (proposal)
2. **The workspace.** `~/atrium` is added; a committed `atrium.toml` holds the project's Definition of Done (fmt, clippy, protocol TS check, `cargo test --workspace`, `pnpm typecheck`, `pnpm test`, `pnpm build`) with `[checks.runner]` concurrency 1 and `CARGO_TARGET_DIR` in the shared folder (short path: the budget tests depend on its length, session log 2026-12-08); rodrigo's machine overrides concurrency to 3 (D-211) in the workspace settings.
3. **The orchestrator thread.** A Claude Code thread on Opus 5.5 in `~/atrium`'s main checkout (`dev`), which dispatches workers with `Agent` and `scripts/agent-run` as today. It must: get completion notifications from background agents and background shell commands while idle; have its tool calls (including `Agent` subagents' calls) pass the gate with the expected verdicts; and work with D-218 (it uses absolute paths, not `cd`). M2S1-01 proves this before the gate.
4. **Workers' worktrees.** Worker worktrees made by `git worktree add ../atrium-wt/<id>` appear as discovered worktrees; the driver opens Changes, Checks and a terminal on them without starting a thread.
5. **Verification as D-123 says.** The driver runs a worker branch's Definition of Done from the Checks panel, one run at a time in the shared folder, and copies the result into the handoff.
6. **Landing work.** Merge into `dev` in the main checkout (§5.4), then Push `dev`, from Atrium.
7. **The inbox** shows the orchestrator thread's approvals and the checks failures; `⌘J` works across them.
8. **Fallbacks:** Claude Code alone, `scripts/handoff`, `scripts/agent-run` and the `agy` hook are unchanged and keep working beside Atrium.

Every friction found in the rehearsal and the first week inside Atrium goes into `docs/agents/move-in-friction.md` (PLAN §8.7: each becomes a backlog task once M6's backlog exists).

## 10. Tasks

Routing is PLAN §8.2's; on rodrigo's shifts D-124/D-134 apply (Codex reviews, Neon for Gemini roles), and the driver may re-route. Limits: PLAN §8.4 on Pedro's machine, D-211's on rodrigo's; one Opus UI worker at a time (D-048). Every task's DoD includes PLAN §8.4's common items (`cargo fmt --check`, `cargo clippy -- -D warnings`, `cargo test -p <owned crates>`, `pnpm typecheck && pnpm test` for app tasks, screenshots for UI, a handoff, nothing outside owned paths) and un-ignores its own `m2s1_*` stubs; the list below gives what is specific.

| ID | Task | Owned paths | Model | Reviewer | Depends on |
|---|---|---|---|---|---|
| M2S1-01 | Spike: the orchestrator loop inside Atrium | `spikes/m2s1-orchestrator/**`, `docs/spikes/M2S1-01-orchestrator.md`, `fixtures/agents/claude/m2s1-*` | Opus 5.5 | Codex (Sol) | none (runs on M1 `dev`) |
| M2S1-02 | `atrium-git`: hardened runner, worktrees, status, diff, fingerprint, commit, push, merge, `gh` | `crates/atrium-git/**` (except `lib.rs` signatures) | Sol 6.1 | Sonnet 5.5 / Opus | contract |
| M2S1-03 | `atrium-checks`: `atrium.toml` parser, runner, queue, caps, cancellation | `crates/atrium-checks/**` (except signatures) | Sol 6.1 | Sonnet 5.5 | contract |
| M2S1-04 | PTY in `atrium-host` | `crates/atrium-host/src/pty.rs`, `crates/atrium-host/tests/pty*.rs` | Argon (rodrigo: Neon high) | Codex + Opus (`unsafe`) | contract |
| M2S1-05 | Store: migration 0002, `WorkspaceStore`, runs, processes, pruning | `crates/atrium-core/src/store/**`, `crates/atrium-core/tests/m2s1_store*.rs` | Sonnet 5.5 | Neon / Argon | contract |
| M2S1-06 | Policy: presets, thread folder, git dirs, workspace rule scope | `crates/atrium-core/src/policy/**`, `crates/atrium-core/tests/m2s1_policy*.rs` | Opus 5.5 (security) | Neon high + Codex | contract, Pedro's §6.2 answer |
| M2S1-07a | Daemon: workspaces, worktree lifecycle and recovery, git commands, checks wiring, status refresh | `crates/atrium-daemon/src/{workspaces,worktrees,git_ops,checks}.rs`, `crates/atrium-daemon/tests/m2s1_{workspaces,worktrees,git,checks}.rs` | Sol 6.1 | Sonnet 5.5 / Opus | 02, 03, 05, 08 |
| M2S1-07b | Daemon: stream frames, lanes, terminals, check-output streams | `crates/atrium-daemon/src/{streams,terminals}.rs`, `codec.rs`, `conn.rs`, `crates/atrium-daemon/tests/m2s1_{streams,terminals}.rs` | Sol 6.1 | Argon / Neon | 04, 05 |
| M2S1-08 | Attention: new states, signals, inbox reasons, notifications | `crates/atrium-core/src/attention/**`, its tests | Sonnet 5.5 | Neon medium | contract |
| M2S1-09 | Client and bridge: stream frames, per-window stream delivery, Tauri binary channel, daemon authentication | `crates/atrium-client/**`, `app/src-tauri/src/{streams,bridge}.rs`, `app/src/daemon/{client,reduce}.ts` | Sonnet 5.5 | Codex | contract (07b for the live test) |
| M2S1-10 | UI: workspaces, sidebar, new thread, header, settings, trust dialog, archive dialog | `app/src/workspace/**`, `app/src/ui/{Sidebar,ContextPanel}.tsx`, `app/src/state.ts` | Opus 5.5 (D-048) | Codex + screenshots | 09 |
| M2S1-11 | UI: Changes view, commit, push, PR, merge dialogs | `app/src/changes/**` | Opus 5.5 | Codex + screenshots | 10 |
| M2S1-12 | UI: Terminal pane, Checks panel, inbox cards | `app/src/terminal/**`, `app/src/checks/**`, `app/src/ui/InboxCard.tsx` | Opus 5.5 | Codex + screenshots | 11 |
| M2S1-13a | TS generation and check, serde shape tests, fixtures | `crates/atrium-protocol/bindings/protocol.ts`, `crates/atrium-protocol/examples/export-ts.rs`, `crates/atrium-protocol/tests/**` | Hydrogen / Neon medium | Sonnet | contract |
| M2S1-13b | Adversarial suite: paths, trust, streams, terminal escapes, git config | `crates/atrium-daemon/tests/m2s1_adversarial*.rs`, `crates/atrium-core/tests/m2s1_adversarial*.rs` | Argon / Neon high | Opus | 06, 07a, 07b |
| M2S1-14 | Performance harnesses and runs (§8) | `app/scripts/{terminal_bench,diff_bench,worktree_bench}.py`, `crates/atrium-daemon/examples/m2s1_perf.rs`, `app/src/m2s1-bench.ts` | Sonnet 5.5 | Codex; numbers by the driver on both OSes | 07b, 12 |
| M2S1-15 | Move-in kit and demo | `atrium.toml`, `scripts/install-stable`, ATRIUM_HOME guards in `app/scripts/*.py` and `app/package.json`, `app/scripts/m2s1_demo.py`, `app/src/m2s1-demo.ts`, `docs/demos/M2S1-*.md` | Sonnet 5.5 | Codex | 12, 13b |

17 tasks. First wave after the freeze: 01 (may start as soon as this draft is reviewed), 02, 03, 04, 05, 08, 13a; then 06 (after Pedro), 07a, 07b, 09; the UI tasks run one after another (D-048).

**Definitions of done (task-specific):**
- **M2S1-01:** a report answering, with recorded evidence: do background `Agent` and `run_in_background` completions reach a `claude -p --input-format stream-json` session while it's idle, and how does the adapter surface them; how `Agent` subagents' tool calls reach the gate (class, hook, verdicts under Normal and FullAccess); how many asks per hour of typical orchestration D-218 and §6.2 produce (from a replay of a past session's commands); anything the adapter must change (filed as a CR, not fixed here).
- **M2S1-02:** unit tests on temporary repositories for every `Git` method, including: a worktree add interrupted by a kill leaves a state §5.2's recovery handles; `status` and `diff` never run a configured `core.fsmonitor`, `diff.external` or textconv program (a test program that writes a marker file); paths with `..`, absolute paths, `-`-leading names and non-UTF-8 are refused; push never passes a force flag (argv asserted); merge conflict aborts and leaves `git status` clean; every timeout kills the group (no process left, checked by pgid); `tree_fingerprint` doesn't change the real index (mtime and bytes).
- **M2S1-03:** parser table tests (every key, error and deferred key; env expansion closed list); runner tests: FIFO and coalescing, per-workspace and global concurrency, timeouts and the kill grace, cancel queued/running, `fail_fast`, output cap keeps head and tail exactly, stale detection, `prepare` failure, nothing runs on a hash mismatch.
- **M2S1-04:** spawn/resize/hangup/exit on Linux and macOS; the group dies with its children (a `sleep` grandchild); a reader that isn't polled doesn't block the child (the ring is the daemon's, so the test is the reader's non-blocking contract); no fd leaks into the child beyond 0–2 (checked from `/proc/self/fd` or `lsof`).
- **M2S1-05:** migration from an M1 database with data (fixture), idempotent startup, rollback on a forced failure; every `WorkspaceStore` method; pruning deletes logs; read-only mode refuses run starts and keeps terminals; `RuleScope::Workspace` round trip.
- **M2S1-06:** table tests for each preset × outcome × inside/outside the folder × git dir × main checkout; `RememberScope::Workspace` creates the right rule; rev 4's and D-218's existing suites still pass unchanged; Settings text for §5.4's known limit.
- **M2S1-07a:** daemon tests over the socket for every new command (happy path, each `ErrorCode`), worktree lifecycle and each crash-recovery branch (killing the daemon at each step), runs driving thread states, status refresh triggers and debounce, `Busy`, removal refusals, `cloud_synced`.
- **M2S1-07b:** stream frames both ways; lanes (a flood on one terminal doesn't delay a command response or replay beyond one quantum); `StreamLagged` and re-attach; per-connection stream quota; client frames on unknown/detached/check streams; terminal survives client disconnect and daemon-side reconnect; recovery kills terminal groups.
- **M2S1-08:** `next_state` table rows for every new signal against every state; inbox ranking; notification switches.
- **M2S1-09:** client codec and delivery tests for streams (per-window bound, `needs_resync` doesn't drop terminal input), the bridge's binary channel, the daemon-identity check (accept the sibling `atriumd`, refuse another binary on the socket).
- **M2S1-10/11/12:** vitest for the reducers and dialogs' logic; screenshots of every state listed in §7 (light and dark); the keyboard flows in §7 driven by the demo script; no new long tasks over 50 ms on the UI thread in the diff and terminal benches.
- **M2S1-13a:** `protocol-ts` check passes and fails on drift; serde shape tests for every new type, including `StartThread` without `location` still parsing.
- **M2S1-13b:** at least: worktree `dir`/`name`/`base` path escapes (symlinks, `..`, other owners); an agent editing a linked worktree's `atrium.toml` changes nothing that runs; an edited main-checkout file runs nothing until trusted; client stream frames from a non-App role and on others' streams; terminal output with OSC 52, OSC 8 to `file:`/`javascript:`, huge titles; repository config programs during daemon reads (only the stated filters run); `RemoveWorktree` never touches a discovered worktree or an unmerged branch without `Force`.
- **M2S1-14:** every §8 row measured on Linux and macOS by committed commands, numbers in `docs/spikes/M2S1-perf.md`.
- **M2S1-15:** `m2s1_demo.py` drives §7's flows on a temporary repository under `ATRIUM_HOME` and passes on both OSes; `install-stable` is idempotent; the move-in rehearsal (§9) is recorded.

**Gate review plan.**
1. Before dispatch: Codex reviews this contract until it approves (D-221); rodrigo approves; Pedro confirms the [D-013] items (§6.2, §6.3) and §6.5's daemon authentication.
2. Each task: D-120's 100 % task gate.
3. Stage gate: `dev` green on Linux and macOS (workspace tests, clippy, protocol, vitest, build, `m1_demo.py` still 27/27, `m2s1_demo.py`); §8 numbers on both; the §9 rehearsal recorded.
4. Reviews: **Astra** (architecture and scope against this contract and D-195; rodrigo: Codex `gpt-6-astra`); **Argon role** (rodrigo: Neon high) security review of §5.4, §5.5, §6 and the adversarial suite; Opus integrates; every finding is reworked or gets a driver exception.
5. Sign-off by the driver; `dev` → `main`; the move-in starts (§9).

## 11. Open questions for the driver

1. **Preset semantics for workspace threads, and Normal as their default (§6.2) [D-013, Pedro].** Recommendation: as written. Normal auto-allows only file-tool edits inside the thread's worktree (not git dirs, not the main checkout's from a linked worktree); commands still ask; Trusted keeps Unread as Ask.
2. **`atrium.toml` trust and opt-in automatic checks (§6.3) [D-013, Pedro].** Recommendation: commands only from the main checkout, trusted by content hash; automatic runs off until the user turns them on per workspace, because a run executes agent-written code outside approvals.
3. **Include a local merge action in stage 1 (§5.4), or leave merges to the shell?** Recommendation: include it, minimal (`--no-ff` or `--ff-only` into the main checkout, clean tree required, abort on conflict, no checks re-run, no push). "Merges are local" then works from the UI and the move-in's landing step doesn't depend on the orchestrator's shell.
4. **One root per thread in multi-root workspaces (§5.2).** Recommendation: yes. A thread's worktree belongs to one root; multi-root workspaces group folders in the sidebar. Multi-root threads (one worktree per root) wait until a real need shows up.
5. **Worktree and branch defaults (§5.2).** Recommendation: folders in `<root's parent>/<root name>-wt/<slug>` and branches `atrium/<slug>`, both overridable in `[worktree]`; this matches the project's `../atrium-wt/<id>` convention and keeps worktrees out of Atrium's data dir, where the hard deny would block agents.
6. **The stable Atrium for the move-in (§9.1).** Recommendation: a perf-profile build of `main` with its own development identity on the default paths, and `ATRIUM_HOME` required for every development run. The release identity stays M8 (D-200, D-202); this is the M1 gate's "install a stable Atrium outside the shared build folder".
7. **What "done" means in stage 1 (§5.3).** Recommendation: the user's Mark ready; it runs the checks and leads to `ReadyForReview`. The agent's own "I'm done" needs stage 2's `checks_*` tools.
8. **App authenticates the daemon in stage 1 (§6.5).** Recommendation: yes; it is small (peer pid → executable path) and commit, push and merge make a fake daemon worth more than in M1.
9. **Archive keeps the worktree by default (§7.6).** Recommendation: yes; removal is an explicit choice and never discards changes or unmerged branches unasked.
