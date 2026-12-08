# M2 stage 1 contracts (move-in)

Status: **draft 3, 2026-12-08, not approved.** Written by an Opus 5.5 orchestrator subagent under rodrigo's go (D-221).
- **Reviews so far:** Astra reviewed draft 1 (`reviews/M2-stage1-contract-round1.md`) and draft 2 (`-round2.md`); both verdicts were rework.
- **This draft changes method.** The contract freezes only four things:
  - (a) interfaces that cross task boundaries;
  - (b) safety and security promises, each one with its test;
  - (c) ownership of every path;
  - (d) numeric limits and performance rows.

  Behaviour inside one task's paths is no longer described in prose. It is a numbered acceptance requirement in that task (§8). Conveniences that the move-in doesn't need were cut further.
- Appendix A maps the round 2 findings to their resolutions.
- Next: Astra round 3, then rodrigo approves. Pedro confirms each item marked **[D-013]** before the task that implements it starts. After the freeze, changes go through `change-requests.md`.

**Builds on:** D-011, D-012/D-044, D-045, D-046, D-120, D-123/D-211, D-195, D-200/D-202, D-218 to D-220, rev 4 (`m1-policy-rev4.md`) and M1's process supervision (`atrium_host::supervise`, `m1.md` §10). **(proposal)** marks a choice PLAN doesn't make.

## 1. Scope

**Stage 1 delivers** (D-195):
1. Git folders as workspaces.
2. Threads (Claude Code or Codex) in a new worktree and branch, in the main checkout, or in an existing worktree.
3. Checks from a trusted `atrium.toml`, run by hand or (opt-in) after each turn, one run per shared build folder (D-123).
4. A changes view and a terminal.
5. Commit of selected files, push of the current branch, an optional `gh` PR, and a local merge into the main checkout.
6. M1's inbox, approvals and rules for all of the above.

**Not in stage 1:**
- **Stage 2 (D-195):**
  - checkpoints;
  - worktree environments and previews;
  - the auto-fix loop;
  - the MCP server and its tools (`ClientRole::Agent` stays rejected);
  - review cards and risk flags;
  - inline comments and the editor;
  - the OpenCode and ACP adapters;
  - importers;
  - §3.22;
  - slash commands.
- **M5:** conflict radar, base drift, rebase, the merge queue.
- **M6:** backlog and schedules.
- **Cut for the move-in** (rounds 1–2):
  - Mark ready, thread states driven by checks, and a "current" verdict for check results;
  - single-commit diffs, a branch list, PR title defaults, hook lists in previews;
  - any **automatic** git read: Atrium reads repository content only when the user acts (S9);
  - terminal scrollback replay;
  - a "Skip hooks" option;
  - user-chosen build folders and their Clear button;
  - stored PR URLs;
  - pushing to a remote with more than one URL.
- **Never in stage 1:** force-push, amend, partial-hunk staging, stash, switching branches in a worktree, submodules, Git LFS.

## 2. Ownership and dependencies

**How ownership works.**
- **Contract files** (§3) are frozen declarations written by the orchestrator at freeze.
- **Stub bodies and test stubs.** Each function body there is stubbed `unimplemented!("M2S1-xx")`, and that body belongs to the named task. Each test stub is `#[ignore = "M2S1-xx"]`, and its body belongs to that task.
- **Exclusive paths.** No other path is shared: each one below has exactly one owner.

| Path | Owner |
|---|---|
| `crates/atrium-protocol/src/{workspace,git,checks,terminal}.rs` (new), `thread.rs`, `policy.rs`, `wire.rs`, `limits.rs`, `lib.rs`; `crates/atrium-git/src/lib.rs` and `crates/atrium-checks/src/lib.rs` declarations; `crates/atrium-host/src/{lib.rs (mod pty), pty.rs declarations, supervise.rs new items' declarations}`; `crates/atrium-core/src/lib.rs`; `crates/atrium-core/src/policy/gate.rs` `SessionGateConfig` fields only; `crates/atrium-core/schema/0002_workspaces.sql`; daemon skeleton: `commands.rs` arms, `lib.rs` init/recovery call sites, `hub.rs` notification kind; root `Cargo.toml`/`Cargo.lock`; `app/package.json`/`pnpm-lock.yaml`; every `m2s1_*` test stub | orchestrator (contract) |
| `crates/atrium-git/**` (bodies, tests) | M2S1-02 |
| `crates/atrium-checks/**` (bodies, tests) | M2S1-03 |
| `crates/atrium-host/src/pty.rs` bodies, `supervise.rs` new items' bodies, `crates/atrium-host/tests/m2s1_*.rs` | M2S1-04 |
| `crates/atrium-core/src/store/**`, `tests/m2s1_store*.rs` | M2S1-05 |
| `crates/atrium-core/src/policy/**` (except `SessionGateConfig` fields), `tests/m2s1_policy*.rs` | M2S1-06 |
| `crates/atrium-core/src/attention/**`, `tests/m2s1_attention.rs` | M2S1-08 |
| `crates/atrium-daemon/src/{workspaces,worktrees,git_ops,checks,blocks}.rs`, `sessions.rs`, their arms' and recovery bodies, `hub.rs` posting, `tests/m2s1_{workspaces,worktrees,git,checks,sessions,recovery}.rs` | M2S1-07a |
| `crates/atrium-daemon/src/{streams,terminals}.rs`, `codec.rs`, `conn.rs`, their arms' and recovery bodies, `tests/m2s1_{streams,terminals}.rs` | M2S1-07b |
| `crates/atrium-client/**`, `app/src-tauri/src/{lib.rs,bridge.rs,streams.rs,daemon_identity.rs}`, `app/src/daemon/{client,reduce}.ts` and tests | M2S1-09 |
| `app/src/{App.tsx,index.tsx,state.ts}`, `app/src/workspace/**`, `app/src/chat/rule-form.ts`, `app/src/ui/{Sidebar,ContextPanel,Settings,Security,RulesList,RuleEditor}.tsx` and tests | M2S1-10 |
| `app/src/changes/**` | M2S1-11 |
| `app/src/{terminal,checks}/**`, `app/src/ui/InboxCard.tsx` | M2S1-12 |
| `crates/atrium-protocol/{bindings/protocol.ts,examples/export-ts.rs,tests/**}` | M2S1-13a |
| `crates/atrium-{daemon,core}/tests/m2s1_adversarial*.rs` | M2S1-13b |
| `app/scripts/{startup_bench,linuxmem,stream_bench}.py` (workspace load), new `app/scripts/{terminal_bench,diff_bench,worktree_bench,checks_bench}.py` and their `test_*.py`, `app/src/{stream-bench,m2s1-bench}.ts`, `crates/atrium-daemon/examples/{perf,m2s1_perf}.rs`, `docs/spikes/M2S1-perf.md` | M2S1-14 |
| `atrium.toml`, `scripts/install-stable`, `app/scripts/m2s1_demo.py`, `app/src/m2s1-demo.ts`, `docs/demos/M2S1-demo.md` | M2S1-15 |
| paths named in M2S1-01's accepted report (assigned by the orchestrator before "go"; a contract change there is a CR) | M2S1-16 |
| `spikes/m2s1-orchestrator/**`, `docs/spikes/M2S1-01-orchestrator.md` | M2S1-01 |

**Dependencies.**
- Direction: `atrium-protocol` ← `atrium-host` ← {`atrium-git`, `atrium-checks`, `atrium-core`} ← `atrium-daemon`. `atrium-core` depends on neither new crate.
- Added at freeze:
  - Rust: `portable-pty` (MIT) and `toml` with `preserve_order` (MIT/Apache-2.0);
  - npm: `@xterm/xterm`, `@xterm/addon-webgl`, `@xterm/addon-fit`, and `@codemirror/{view,state,language,lang-rust,lang-javascript,lang-markdown,lang-json}` (all MIT).
- Anything else is a CR. `unsafe` stays limited to `atrium-host` and `app/src-tauri/src/macos.rs`.

## 3. Frozen interfaces

Rules for every type below:
- All are `Serialize`/`Deserialize`, with `specta::Type` behind `ts`, as in M1.
- Enums with data use `#[serde(tag = "type", rename_all = "snake_case")]`.
- Ids are transparent strings: a prefix plus 16 lowercase hex digits from a CSPRNG. The prefixes are `ws_`, `rt_`, `wt_`, `run_`, `term_`, `op_`, `blk_` and `pv_`.

### 3.1 Protocol: workspaces, worktrees, blocks (`workspace.rs`)

```rust
pub struct WorkspaceSummary { pub workspace_id: WorkspaceId, pub name: String, pub roots: Vec<RootSummary>, pub settings: WorkspaceSettings, pub created_at_ms: u64, pub updated_at_ms: u64 }
pub struct RootSummary { pub root_id: RootId, pub path: String, pub config: ConfigState, pub cloud_synced: bool, pub omitted_worktrees: u32 }
pub enum ConfigState {
    Missing,
    TooLarge { bytes: u64 },
    Present { sha256: String, trusted: bool, errors: Vec<ConfigError>, checks: Vec<String>, run_after: RunAfter, notices: Vec<String> },
}
pub struct ConfigError { pub line: Option<u32>, pub message: String }   // ≤ 256 bytes each, ≤ MAX_CONFIG_ERRORS
pub enum RunAfter { Turn, Done, Manual }                                 // Done = Manual in stage 1
pub struct WorkspaceSettings {
    pub default_preset: Preset,           // Careful | Normal | Trusted; default Normal [D-013]
    pub auto_checks: bool,                // default false [D-013]
    pub runner_slots: u32,                // 1..=MAX_RUNNER_SLOTS; default 1 (D-123)
    pub notify_checks_failed: bool,       // default true
}
pub struct WorktreeSummary {
    pub worktree_id: WorktreeId, pub workspace_id: WorkspaceId, pub root_id: RootId,
    pub path: String, pub kind: WorktreeKind,
    pub branch: Option<String>, pub head: Option<String>,   // None: detached / unborn
    pub base: Option<BaseRef>,                               // Owned only
    pub state: WorktreeState,
    pub git: Option<GitSummary>,                             // last user-requested refresh
    pub checks: Option<ChecksSummary>,
    pub threads: Vec<ThreadId>,                              // ≤ MAX_THREADS_LISTED_PER_WORKTREE, newest
    pub updated_at_ms: u64,
}
pub enum WorktreeKind { Main, Owned, Discovered }
pub struct BaseRef { pub name: String, pub commit: String }
pub enum WorktreeState { Creating, Ready, Missing, Removing, Failed { message: String } }
pub struct Block { pub block_id: BlockId, pub resource: BlockedResource, pub kind: BlockKind, pub since_ms: u64 }
pub enum BlockedResource { Worktree { worktree_id: WorktreeId }, Root { root_id: RootId }, Slot { workspace_id: WorkspaceId, slot: u32 } }
pub enum BlockKind {
    CleanupUnverified { message: String },   // acknowledgeable
    LockFile { path: String },               // clears only when a refresh finds the file gone
    MergeResidue { op_id: GitOpId, message: String },  // acknowledgeable
}
```

### 3.2 Protocol: git (`git.rs`)

```rust
pub struct GitSummary { pub changed_files: u32, pub additions: u32, pub deletions: u32, pub untracked: u32, pub conflicted: u32,
    pub ahead_of_base: Option<u32>, pub upstream: Option<UpstreamStatus>, pub operation: Option<GitOperation>, pub computed_at_ms: u64 }
pub struct UpstreamStatus { pub name: String, pub ahead: u32, pub behind: u32 }  // local refs only; never fetches
pub enum GitOperation { Merge, Rebase, CherryPick, Revert, Bisect }
pub enum DiffScope { SinceBase, Uncommitted }
pub enum DiffContext { Lines { n: u32 }, Full }                           // n ≤ 100
#[serde(transparent)] pub struct FileId(pub String);                       // lowercase hex of the path bytes, relative
pub struct DiffSummary { pub scope: DiffScope, pub from_commit: Option<String>, pub files: Vec<DiffFile>, pub omitted_files: u32, pub additions: u32, pub deletions: u32 }
pub struct DiffFile { pub id: FileId, pub path: String, pub old_id: Option<FileId>, pub old_path: Option<String>, pub status: FileStatus,
    pub additions: u32, pub deletions: u32, pub binary: bool, pub too_large: bool, pub symlink: bool }
pub enum FileStatus { Added, Modified, Deleted, Renamed, TypeChanged, Untracked, Conflicted }
pub struct FileDiff { pub id: FileId, pub hunks: Vec<Hunk>, pub truncated: bool, pub truncated_lines: u32 }
pub struct Hunk { pub old_start: u32, pub old_lines: u32, pub new_start: u32, pub new_lines: u32, pub header: String, pub lines: Vec<DiffLine> }
pub struct DiffLine { pub kind: LineKind, pub old_no: Option<u32>, pub new_no: Option<u32>, pub text: String }
pub enum LineKind { Context, Added, Removed, NoNewlineMarker }
pub struct CommitInfo { pub author: String, pub head: Option<String>, pub branch: Option<String>, pub operation: Option<GitOperation>, pub gh_installed: bool }
pub struct CommitRequest { pub files: Vec<FileId>, pub message: String, pub expected_head: Option<String> }
#[serde(transparent)] pub struct PreviewId(pub String);
pub struct PushPreview { pub preview_id: PreviewId, pub branch: String, pub commit: String, pub remote: String,
    pub url_display: String /* userinfo removed */, pub dest_ref: String, pub remote_tip: Option<String>, pub commits: Option<u32>, pub expires_at_ms: u64 }
pub enum MergeMode { NoFf, FfOnly }
pub struct MergePreview { pub preview_id: PreviewId, pub branch: String, pub branch_commit: String, pub into: String, pub into_commit: String,
    pub main_worktree_id: WorktreeId, pub mode: MergeMode, pub blockers: Vec<String>, pub expires_at_ms: u64 }
pub struct PullRequestRequest { pub base: String, pub title: String, pub body: String, pub draft: bool }
pub enum GitOpKind { Commit, Push, Merge, PullRequest }
pub struct GitOpSummary { pub op_id: GitOpId, pub worktree_id: WorktreeId, pub kind: GitOpKind, pub state: GitOpState, pub started_at_ms: u64, pub finished_at_ms: Option<u64> }
pub enum GitOpState { Running, Finished { outcome: GitOpOutcome } }
pub enum GitOpOutcome {
    Committed { commit: String },
    Pushed { commit: String, upstream_set: bool },         // upstream_set false: pushed, tracking not installed (message in UI)
    Merged { commit: String },
    PullRequest { url: String },
    Refused { code: GitRefusal, message: String },        // nothing was run
    Conflict { paths: Vec<String>, cleaned: bool },
    Failed { message: String, cleaned: bool },
    Cancelled { cleaned: bool },
    TimedOut { cleaned: bool },
    Unknown { message: String },                          // push: the remote may have the commit
    Interrupted { cleaned: bool },                        // daemon stopped or crashed
}
pub enum GitRefusal { PreviewChanged, PreviewExpired, Precondition, Invalid, Busy, Blocked }
```

`cleaned` is true only when the post-failure check (S6, S7) found the starting state.

### 3.3 Protocol: checks and terminals (`checks.rs`, `terminal.rs`)

```rust
pub enum CheckTrigger { Manual, AfterTurn { thread_id: ThreadId, incarnation: u32, turn: u32 } }
pub enum CheckRunState { Queued, Running { position: u32 }, Finished { outcome: RunOutcome } }
pub enum RunOutcome { Passed, Failed, Cancelled, Superseded { by: CheckRunId }, Interrupted, Error { message: String } }
pub struct CheckRunSummary { pub run_id: CheckRunId, pub seq: u64, pub workspace_id: WorkspaceId, pub worktree_id: WorktreeId, pub thread_id: Option<ThreadId>,
    pub trigger: CheckTrigger, pub state: CheckRunState, pub results: Vec<CheckResult>, pub complete: bool, pub config_sha256: String,
    pub slot: Option<u32>, pub changed_during_run: Option<bool>, pub cleanup: Option<Cleanup>,
    pub queued_at_ms: u64, pub started_at_ms: Option<u64>, pub finished_at_ms: Option<u64> }
pub struct CheckResult { pub name: String, pub status: CheckStatus, pub duration_ms: Option<u64>, pub output_bytes: u64, pub dropped_bytes: u64, pub log_error: bool }
pub enum CheckStatus { Pending, Running, Passed, Failed { exit_code: Option<i32>, signal: Option<i32> }, TimedOut, Cancelled, Skipped, Error { message: String } }
pub struct ChecksSummary { pub run_id: CheckRunId, pub outcome: Option<RunOutcome>, pub complete: bool, pub changed_during_run: Option<bool>, pub finished_at_ms: Option<u64> }

pub struct TerminalSummary { pub terminal_id: TerminalId, pub worktree_id: WorktreeId, pub thread_id: Option<ThreadId>, pub state: TerminalState, pub created_at_ms: u64 }
pub enum TerminalState { Running, Closing, Exited { code: Option<i32>, end: TerminalEnd, cleanup: Cleanup } }
pub enum TerminalEnd { ShellExited, Closed, WorktreeRemoved, DaemonStopped, DaemonRestarted }
pub enum StreamEnd { Detached, TerminalExited, OutputEnded, Lagged, Error { message: String } }
```

### 3.4 Protocol: threads, policy, wire

- **`thread.rs`:**
  - `Location::Worktree { workspace_id, worktree_id }`;
  - `InboxReason` order: `StorageFull, Approval, Question, Failed, CleanupUnverified, ChecksFailed, Reply`;
  - `ThreadSummary.checks_failed: Option<CheckRunId>` (S12). The existing `attention_detail` carries "Checks failed: <names>".
  - `ThreadState` and `Signal` don't change.
- **`policy.rs`:** `RuleScope::Workspace { workspace_id }` and `RememberScope::Workspace`. Precedence: thread, then workspace or Home, then global. Home threads are offered Home, workspace threads Workspace; any other pairing is `Invalid`.
- **`wire.rs`:** `PROTOCOL_VERSION = 3`.
  - `StartThread` gains `#[serde(default)] location: LocationRequest`.
  - `ClientMessage::SubscribeWorkspaces { request_id }` answers `{workspaces, worktrees, terminals, blocks, git_ops /* running + last per worktree */}`, then the updates below.
  - Every new command needs `HumanControl`.

```rust
pub enum LocationRequest { #[default] Home, Existing { worktree_id: WorktreeId }, NewWorktree { workspace_id: WorkspaceId, root_id: RootId, name: String, base: Option<String> } }
// Commands (Value in comments). Each answers within COMMAND_DEADLINE (S14).
AddWorkspace { name: Option<String>, roots: Vec<String> }                    // WorkspaceSummary
UpdateWorkspace { workspace_id, name: Option<String>, settings: Option<WorkspaceSettings> } // WorkspaceSummary
AddRoot { workspace_id, path: String } / RemoveRoot { workspace_id, root_id } / RemoveWorkspace { workspace_id }
GetConfig { workspace_id, root_id }                                         // {"text": String|null, "state": ConfigState}
TrustConfig { workspace_id, root_id, sha256: String }                       // ConfigState
RefreshWorktree { worktree_id }                                             // WorktreeSummary (S9)
AcknowledgeBlock { block_id }
CreateWorktree { workspace_id, root_id, name: String, base: Option<String> } // WorktreeSummary (Creating)
RemoveWorktree { worktree_id, discard_changes: bool, branch: BranchDeletion } // BranchDeletion = Keep | IfMerged | Force
GetDiff { worktree_id, scope: DiffScope }                                   // DiffSummary
GetFileDiff { worktree_id, scope: DiffScope, file: FileId, context: DiffContext } // FileDiff
GetCommitInfo { worktree_id }                                               // CommitInfo
Commit { worktree_id, request: CommitRequest }                              // GitOpSummary
PreparePush { worktree_id, remote: Option<String> }                         // PushPreview
Push { preview_id: PreviewId }                                              // GitOpSummary
CreatePullRequest { worktree_id, request: PullRequestRequest }              // GitOpSummary
PrepareMerge { worktree_id, into: String, mode: MergeMode }                 // MergePreview
Merge { preview_id: PreviewId }                                             // GitOpSummary
CancelGitOperation { op_id }
RunChecks { worktree_id, checks: Option<Vec<String>>, thread_id: Option<ThreadId> } // CheckRunSummary
CancelCheckRun { run_id } / ListCheckRuns { worktree_id }                   // Vec<CheckRunSummary> (≤ CHECK_RUNS_KEPT_PER_WORKTREE)
OpenCheckOutput { run_id, position: u32 }                                   // {"stream_id": u32}
OpenTerminal { worktree_id, thread_id: Option<ThreadId>, cols: u16, rows: u16 } // TerminalSummary
AttachTerminal { terminal_id, cols: u16, rows: u16 }                        // {"stream_id": u32}
ResizeTerminal { terminal_id, cols, rows } / DetachStream { stream_id: u32 } / CloseTerminal { terminal_id }
// Server messages (control lane): WorkspaceUpdated, WorkspaceRemoved, WorktreeUpdated, WorktreeRemoved, BlockUpdated, BlockRemoved,
// CheckRunUpdated, GitOpUpdated, TerminalUpdated, StreamClosed { stream_id, reason: StreamEnd }, StreamInputDropped { stream_id, bytes: u64 }.
// ErrorCode additions: UnknownTarget, Precondition, GitFailed, Untrusted, LimitReached, Busy, Blocked, DeadlineExceeded.
```

**Stream frames.**
- `FrameKind::Stream` frames carry at most `STREAM_FRAME_BYTES` either way.
- The daemon numbers streams per connection and never reuses a number.
- After `StreamClosed`, no frame of that stream is sent.
- A client may write only to a terminal stream it attached. A frame on an unknown or closed stream is dropped. A frame on a check stream, or over the size limit, closes the connection.

### 3.5 Crate interfaces used by another task

```rust
// atrium_host::supervise (new items; M1's spawn_group / terminate / kill_recorded unchanged)
pub struct ProcessId(pub i64);
pub enum ProcessOwner { Git { op: Option<GitOpId>, root: RootId, worktree: Option<WorktreeId> }, CheckRun { run: CheckRunId, worktree: WorktreeId, slot: u32 }, Terminal { terminal: TerminalId, worktree: WorktreeId } }
pub trait ProcessRecorder: Send + Sync {
    /// Durable before return. Called BEFORE spawn: a crash after it and before `confirm` leaves a row with no identity (S13).
    fn intent(&self, owner: &ProcessOwner) -> BoxFuture<'_, Result<ProcessId, String>>;
    fn confirm(&self, id: ProcessId, identity: &ProcessIdentity) -> BoxFuture<'_, Result<(), String>>;
    /// Only after `terminate` returned a verified-empty group (or session).
    fn clear(&self, id: ProcessId) -> BoxFuture<'_, ()>;
    /// Cleanup couldn't be verified: the daemon adds the S13 blocks.
    fn unverified(&self, id: ProcessId, message: &str) -> BoxFuture<'_, ()>;
}

// atrium_host::pty
pub struct PtySpec { pub program: PathBuf, pub args: Vec<OsString>, pub cwd: PathBuf, pub env: Vec<(OsString, OsString)>, pub cols: u16, pub rows: u16 }
pub struct Pty { pub identity: ProcessIdentity }           // the shell: session leader
impl Pty {
    pub fn spawn(spec: PtySpec) -> io::Result<(Pty, PtyReader, PtyWriter)>;   // PtyReader: AsyncRead, PtyWriter: AsyncWrite
    pub fn resize(&self, cols: u16, rows: u16) -> io::Result<()>;
    /// SIGHUP then SIGKILL every member of the session, re-enumerating until empty or GROUP_DRAIN_TIMEOUT; also after natural exit.
    pub fn close(&mut self, grace: Duration) -> BoxFuture<'_, Cleanup>;
}
/// Recovery: `kill_recorded`'s rules with the session in place of the group.
pub fn kill_recorded_session(recorded: &ProcessIdentity) -> Cleanup;

// atrium-git (all processes via spawn_group + ProcessRecorder + terminate; never a direct reap)
pub const GIT_MIN_VERSION: (u32, u32) = (2, 39);
impl Git {
    pub fn new(program: Option<PathBuf>, base_env: Vec<(OsString, OsString)>, recorder: Arc<dyn ProcessRecorder>) -> Self;
    pub async fn discover(&self, path: &Path, deadline: Instant) -> Result<RepoInfo, GitError>;          // program-free (S9)
    pub async fn worktrees(&self, repo: &Repo, deadline: Instant) -> Result<Vec<WorktreeEntry>, GitError>; // program-free
    pub async fn create_branch(&self, repo: &Repo, branch: &str, at: &str, deadline: Instant) -> Result<(), GitError>; // fails if it exists
    pub async fn add_worktree(&self, repo: &Repo, path: &Path, branch: &str, deadline: Instant) -> Result<WorktreeEntry, GitError>;
    pub async fn remove_worktree(&self, repo: &Repo, path: &Path, discard_changes: bool, deadline: Instant) -> Result<(), GitError>;
    pub async fn delete_branch(&self, repo: &Repo, branch: &str, expected_tip: &str, merged_into: Option<&str>, deadline: Instant) -> Result<(), GitError>;
    pub async fn status(&self, wt: &Path, base_commit: Option<&str>, deadline: Instant) -> Result<GitSummary, GitError>;
    pub async fn diff_summary(&self, wt: &Path, scope: DiffScope, base_commit: Option<&str>, deadline: Instant) -> Result<DiffSummary, GitError>;
    pub async fn file_diff(&self, wt: &Path, scope: DiffScope, base_commit: Option<&str>, file: &FileId, ctx: DiffContext, deadline: Instant) -> Result<FileDiff, GitError>;
    pub async fn tree_fingerprint(&self, wt: &Path, deadline: Instant) -> Result<String, GitError>;
    pub async fn commit_info(&self, wt: &Path, deadline: Instant) -> Result<CommitInfo, GitError>;
    pub async fn commit(&self, wt: &Path, op: GitOpId, req: &CommitRequest, cancel: CancelToken) -> Result<String, GitError>;
    pub async fn push_spec(&self, wt: &Path, remote: Option<&str>, deadline: Instant) -> Result<PushSpec, GitError>;   // PushSpec: daemon-held, unredacted
    pub async fn push(&self, wt: &Path, op: GitOpId, spec: &PushSpec, cancel: CancelToken) -> Result<bool /* upstream_set */, GitError>;
    pub async fn merge_spec(&self, main: &Path, branch: &str, into: &str, mode: MergeMode, deadline: Instant) -> Result<MergeSpec, GitError>;
    pub async fn merge(&self, main: &Path, op: GitOpId, spec: &MergeSpec, cancel: CancelToken) -> Result<String, GitError>;
    pub async fn create_pr(&self, wt: &Path, op: GitOpId, req: &PullRequestRequest, cancel: CancelToken) -> Result<String, GitError>;
}
pub struct PushSpec { pub branch: String, pub commit: String, pub remote: String, pub url: String, pub dest_ref: String, pub remote_tip: Option<String>, pub commits: Option<u32> }
pub struct MergeSpec { pub branch: String, pub branch_commit: String, pub into: String, pub into_commit: String, pub mode: MergeMode, pub blockers: Vec<String> }
pub enum GitError { VersionTooOld((u32,u32,u32)), NotARepository, NotMainWorktree, Invalid(String), Precondition(String), Changed(&'static str),
    Conflict { paths: Vec<String>, cleaned: bool }, Timeout { cleaned: bool }, Deadline, Cancelled { cleaned: bool }, Unknown(String),
    Failed { code: Option<i32>, stderr_tail: String, cleaned: bool }, Record(String), Spawn(io::Error) }

// atrium-checks
pub struct AtriumToml { pub checks: Vec<CheckDef>, pub run_after: RunAfter, pub fail_fast: bool, pub prepare: Option<CheckDef>,
    pub env: Vec<(String, String)>, pub worktree: WorktreeConfig, pub merge: MergeMode, pub notices: Vec<String> }
pub struct CheckDef { pub name: String, pub command: String, pub timeout: Duration }
pub struct WorktreeConfig { pub dir: Option<String>, pub branch_prefix: String, pub base: Option<String> }
pub fn parse(text: &str) -> Result<AtriumToml, Vec<ConfigError>>;
pub fn sha256_hex(bytes: &[u8]) -> String;
pub struct RunConfig { pub sha256: String, pub checks: Vec<CheckDef>, pub prepare: Option<CheckDef>, pub fail_fast: bool, pub env: Vec<(String, String)> }
pub struct RunRequest { pub run_id: CheckRunId, pub seq: u64, pub workspace_id: WorkspaceId, pub worktree_id: WorktreeId, pub thread_id: Option<ThreadId>,
    pub worktree_path: PathBuf, pub root_path: PathBuf, pub trigger: CheckTrigger, pub selected: Vec<String>, pub complete: bool, pub config: RunConfig }
pub enum StartDecision { Start, Hold, Reject { message: String } }
pub enum RunError { QueueFull }
impl Runner {
    pub fn new(sink: Arc<dyn RunSink>, recorder: Arc<dyn ProcessRecorder>, slots_root: PathBuf) -> Self;
    pub fn set_slots(&self, workspace: &WorkspaceId, slots: u32);
    pub fn enqueue(&self, req: RunRequest) -> Result<CheckRunSummary, RunError>;   // req already stored (persist-before-enqueue)
    pub fn cancel(&self, run: &CheckRunId) -> bool;
    pub fn shutdown(&self, grace: Duration) -> BoxFuture<'_, ()>;
}
pub trait RunSink: Send + Sync {
    /// Order per run: may_start → updated(Running) → output*/updated* → fingerprint → updated(Finished). Each awaited before the next.
    fn may_start(&self, run: &CheckRunId, worktree: &WorktreeId, slot: u32, config_sha256: &str) -> BoxFuture<'_, StartDecision>;
    fn updated(&self, run: &CheckRunSummary) -> BoxFuture<'_, ()>;     // the daemon persists before returning
    fn output(&self, run: &CheckRunId, position: u32, bytes: &[u8]);
    fn fingerprint(&self, worktree: &Path) -> BoxFuture<'_, Result<String, String>>;
}
```

`Hold` keeps the run queued until the next `set_slots`, block removal or store-writable event. `Reject` finishes it `Error`.

### 3.6 Store (`atrium-core`; `Store::workspaces() -> Arc<dyn WorkspaceStore>`)

```rust
pub struct RootRecord { pub root_id: RootId, pub position: u32, pub path: PathBuf, pub common_dir: PathBuf, pub trusted_sha256: Option<String> }
pub struct WorkspaceRecord { pub workspace_id: WorkspaceId, pub name: String, pub settings: WorkspaceSettings, pub roots: Vec<RootRecord>, pub created_ms: u64, pub updated_ms: u64 }
pub struct LeafId { pub dev: u64, pub ino: u64 }
pub enum WorktreeOp { Create { branch: String, branch_created: bool, base_commit: String }, Remove { discard_changes: bool, branch: BranchDeletion, branch_tip: Option<String> } }
pub struct WorktreeRecord { pub worktree_id: WorktreeId, pub root_id: RootId, pub path: PathBuf, pub kind: WorktreeKind, pub branch: Option<String>,
    pub base: Option<BaseRef>, pub leaf: Option<LeafId> /* Owned: kept for the record's life */, pub state: WorktreeState, pub op: Option<WorktreeOp>,
    pub created_ms: u64, pub updated_ms: u64 }
pub struct RunRecord { pub summary: CheckRunSummary, pub config: RunConfig, pub selected: Vec<String> }
pub struct TerminalRecord { pub terminal_id: TerminalId, pub worktree_id: WorktreeId, pub thread_id: Option<ThreadId>, pub state: TerminalState, pub created_ms: u64 }
pub struct ProcessRecord { pub id: ProcessId, pub owner: ProcessOwner, pub identity: Option<ProcessIdentity>, pub started_ms: u64 }

pub trait WorkspaceStore: Send + Sync {
    fn create_workspace(&self, ws: WorkspaceRecord) -> BoxFuture<'_, StoreResult<()>>;
    fn update_workspace(&self, id: &WorkspaceId, name: Option<String>, settings: Option<WorkspaceSettings>) -> BoxFuture<'_, StoreResult<WorkspaceRecord>>;
    fn add_root(&self, id: &WorkspaceId, root: RootRecord) -> BoxFuture<'_, StoreResult<WorkspaceRecord>>;
    fn remove_root(&self, id: &WorkspaceId, root: &RootId) -> BoxFuture<'_, StoreResult<()>>;          // archives its threads, same transaction
    fn remove_workspace(&self, id: &WorkspaceId) -> BoxFuture<'_, StoreResult<()>>;                    // same
    fn set_trusted(&self, root: &RootId, sha256: &str) -> BoxFuture<'_, StoreResult<()>>;
    fn workspaces(&self) -> BoxFuture<'_, StoreResult<Vec<WorkspaceRecord>>>;
    fn put_worktree(&self, wt: &WorktreeRecord) -> BoxFuture<'_, StoreResult<()>>;                    // insert or replace; live-path unique
    fn remove_worktree_record(&self, id: &WorktreeId) -> BoxFuture<'_, StoreResult<Vec<PathBuf>>>;    // archives threads, deletes runs; returns log dirs
    fn worktrees(&self) -> BoxFuture<'_, StoreResult<Vec<WorktreeRecord>>>;
    fn insert_run(&self, run: &RunRecord) -> BoxFuture<'_, StoreResult<u64 /* seq */>>;
    fn update_run(&self, run: &CheckRunSummary) -> BoxFuture<'_, StoreResult<()>>;
    fn finish_run(&self, run: &CheckRunSummary) -> BoxFuture<'_, StoreResult<Vec<PathBuf>>>;        // S12 rule + pruning; returns log dirs
    fn runs(&self, worktree: &WorktreeId) -> BoxFuture<'_, StoreResult<Vec<CheckRunSummary>>>;
    fn open_runs(&self) -> BoxFuture<'_, StoreResult<Vec<RunRecord>>>;
    fn run_ids(&self) -> BoxFuture<'_, StoreResult<HashSet<CheckRunId>>>;
    fn put_git_op(&self, op: &GitOpSummary) -> BoxFuture<'_, StoreResult<()>>;                        // prunes finished past GIT_OPS_KEPT_PER_WORKTREE
    fn git_ops(&self) -> BoxFuture<'_, StoreResult<Vec<GitOpSummary>>>;
    fn put_terminal(&self, t: &TerminalRecord) -> BoxFuture<'_, StoreResult<()>>;                     // prunes exited past TERMINALS_EXITED_KEPT
    fn terminals(&self) -> BoxFuture<'_, StoreResult<Vec<TerminalRecord>>>;
    fn process_intent(&self, owner: &ProcessOwner) -> BoxFuture<'_, StoreResult<ProcessId>>;
    fn process_confirm(&self, id: ProcessId, identity: &ProcessIdentity) -> BoxFuture<'_, StoreResult<()>>;
    fn process_clear(&self, id: ProcessId) -> BoxFuture<'_, StoreResult<()>>;
    fn processes(&self) -> BoxFuture<'_, StoreResult<Vec<ProcessRecord>>>;
    fn add_block(&self, block: &Block) -> BoxFuture<'_, StoreResult<()>>;
    fn remove_block(&self, id: &BlockId) -> BoxFuture<'_, StoreResult<()>>;
    fn blocks(&self) -> BoxFuture<'_, StoreResult<Vec<Block>>>;
}
```

**Schema.** `0002_workspaces.sql`, a new migration (never an edit to `0001`):
- one table per record above: `workspaces`, `roots`, `worktrees`, `check_runs` (`seq INTEGER PRIMARY KEY AUTOINCREMENT`, `run_id UNIQUE`), `check_results`, `git_ops`, `terminals`, `processes` and `blocks`;
- two new columns on `threads`: `worktree_id` and `checks_failed_run`;
- unique live paths for `roots` and `worktrees`.

The exact DDL is in the file at freeze. Check logs are files under `data_dir/checks/<run_id>/<position>.log` (S15). **Transient, never stored:**
- `GitSummary`;
- `cloud_synced` and `omitted_worktrees`;
- previews;
- terminal size and title;
- stream state.

## 4. Safety and security promises

Every promise here is frozen. Each **Test** line is part of the owning task's Definition of Done, and M2S1-13b repeats the hostile cases.

**S1. Presets for workspace threads [D-013].** rev 4 §1's decision procedure stays **exactly** as written, including the per-part authorization in step 6:
- a covering Allow rule authorizes a Store hit;
- a rule that names the program authorizes Unread (program);
- an unscoped Any rule gives Allow\* for Unread;
- the D-218/D-219 directory-change floor applies;
- the D-220 exceptions stay as recorded and are not resolved here.

This table only replaces "the preset" for a part that **no rule covers**:

| Uncovered part | Careful | Normal | Trusted | FullAccess |
|---|---|---|---|---|
| Clear file read or search; Clear command on Home's read-only list | Allow | Allow | Allow | Allow |
| Clear file-tool write, delete or move, every path contained, none git metadata | Ask | Allow | Allow | Allow |
| any other Clear part | Ask | Ask | Allow | Allow |
| Store hit | Ask | Ask | Ask | Allow |
| Unread | Ask | Ask | Ask | Allow\* (rev 4) |

Definitions:
- **Contained:** the gate's resolved path (`m1.md` §9) is the thread's folder or inside it. The folder is the worktree's path; for a `Main` worktree it is the root. A move must have both its source and its destination contained.
- **Git metadata:** the resolved path is inside the worktree's gitdir or the common dir, or any of its components is named `.git`.

Presets that can't be chosen:
- Workspace threads refuse `Preset::Home`.
- `default_preset` refuses Home and FullAccess.

`SessionGateConfig` and `PolicyInput` gain `folder`, `git_dirs` and `workspace_id`.

**Test:** the table as rows × presets × {contained, outside, symlinked out, move across, `.git`, nested `.git`}, each with and without a covering rule. rev 4's and D-218's suites pass unchanged.

**S2. Checks run only trusted, frozen config [D-013].**
- **Where commands come from:** only the root's main-checkout `atrium.toml`, never a linked worktree's copy.
- **Trust:** `TrustConfig` stores the SHA-256 of the bytes the user saw.
- **Enqueue:** a request is accepted only if the current bytes hash to the trusted value and parse. Otherwise:
  - no file, or a file with errors: `Precondition`;
  - untrusted bytes: `Untrusted`;
  - an empty selection or an unknown check name: `Invalid`.
- **What a run executes:** exactly its stored `RunConfig`.
- **At start**, `may_start` checks three things:
  - the root's trusted hash still equals the run's; otherwise `Reject` ("configuration changed since it was queued");
  - no block covers the run's worktree, root or slot; otherwise `Hold`;
  - the store is writable; otherwise `Hold`.
- **Automatic runs** need `auto_checks` (default off), `run_after = turn`, and a `Completed` turn. With `auto_checks` off, a `turn` setting behaves as manual.

**Test:**
- an agent edits a linked worktree's `atrium.toml`: nothing it wrote runs;
- an edited main-checkout file runs nothing until it is trusted;
- a queued run executes its snapshot;
- a re-trusted file rejects the queued run.

**S3. Nothing is pushed, merged, removed or deleted without the user.**
- **Never automatic:** push, PR creation, merge, worktree removal and branch deletion each start only from an App command, never from a setting, a trigger or an agent call.
- **Previews:** push and merge run only through a preview id the daemon holds:
  - an id expires after `PREVIEW_TTL` and is good for one use;
  - before running, the daemon takes the root's write lock, recomputes the spec and requires it to be identical; otherwise it refuses with `PreviewChanged` or `PreviewExpired`;
  - it holds the lock through execution.

**Test:** `Push` and `Merge` refuse a reused, expired or changed preview, with argv asserted to be absent.

**S4. Push effects are bounded.** The remote must:
- be a configured name matching `[A-Za-z0-9._-]{1,64}` that doesn't start with `-`;
- have **exactly one** push URL after git's rewriting (`git remote get-url --push --all`);
- not have `mirror` set.

Otherwise the result is `Precondition`.

The push runs as `git -c push.pushOption= push --porcelain --no-follow-tags --recurse-submodules=no <url> <commit>:refs/heads/<branch>`:
- `<url>` is the previewed URL itself, unredacted and held only by the daemon, so remote config can't broaden it;
- no force, mirror, all, tags or delete form, ever.

After a confirmed success, the daemon:
1. re-validates that the branch is unchanged;
2. sets `branch.<b>.remote`, `branch.<b>.merge` and `refs/remotes/<remote>/<b>` (giving `Pushed { upstream_set: true }`);
3. on failure in step 2, reports `upstream_set: false`.

A cancel, a timeout, or a kill after the spawn gives `Unknown`, and nothing retries. Credentials are the user's own: Atrium never reads, stores or prompts for them.

**Test:**
- argv asserted;
- a two-URL remote is refused;
- a `pushInsteadOf` rewrite shows in the preview;
- a new branch gets its upstream;
- a hook-rejected push gives `Failed` and no upstream.

**S5. Commit commits exactly the selected files.**
- **Selection:** every `FileId` must decode to a regular file or symlink path, or to a tracked deletion, relative and inside the worktree, not inside `.git`. Directories and gitlinks are refused. Leading-dash names are accepted. A rename needs both ids.
- **Command:** `GIT_LITERAL_PATHSPECS=1 git commit --only -F - -- <paths>`. Selected untracked paths are first added with `git add --intent-to-add`.
- **What gets committed:** the working-tree content of exactly those paths. Content already staged for a selected path is replaced by its working-tree content (the dialog says so). Content staged for other paths isn't committed and stays staged. The one exception: a hook that changes the index or files can widen the commit, and the dialog says that hooks run.
- **On failure:** the intent-to-add entries Atrium added are removed, and `cleaned` means HEAD is unchanged and the index matches its state before the commit.
- **Hooks run as git runs them; there is no skip option.**

**Test:**
- an excluded pre-staged file stays staged and uncommitted;
- a staged deletion and a staged rename are excluded;
- a partially staged selected file commits its working-tree content;
- names `-n`, `*`, `:(glob)x` and a non-UTF-8 name;
- a directory id is refused;
- a hook failure and a cancel during a hook both report `cleaned` correctly.

**S6. Merge changes only the previewed checkout, honestly reported.**
- **Where it runs:** in the root's `Main` worktree. The operation is recorded against that worktree.
- **Preconditions:**
  - the main worktree is `Ready`, with no block on it or on the root;
  - it is on `into` at `into_commit`;
  - it has no staged, unstaged or untracked (not ignored) change and no operation in progress;
  - `branch` is at `branch_commit`;
  - `FfOnly` is a fast-forward.
- **Command:** `git merge --no-ff -m "Merge branch '<branch>' into <into>" <branch_commit>`, or `--ff-only <branch_commit>`, under the root write lock.
- **On a conflict, failure, cancel or timeout:**
  1. `git merge --abort` runs if a merge is in progress;
  2. `cleaned` is true only if HEAD equals `into_commit` and status is clean;
  3. if not, a `MergeResidue` block goes on the main worktree.

  Nothing claims "nothing changed" unless that check passed.
- **Never:** no push, and no checks re-run.

**Test:**
- a conflict with `cleaned` true;
- a forced abort failure gives `cleaned` false and the block;
- an untracked file blocks;
- a moved tip on either side is refused.

**S7. Worktree creation and removal never touch what Atrium didn't make.**
- **Folder:** `{dir}/{slug}`, where `dir` defaults to `<root parent>/<root name>-wt`:
  - absolute, not inside the root, not inside Atrium's folders;
  - every existing ancestor is owned by the user or root and isn't group- or world-writable;
  - missing parts are created with an `openat(O_NOFOLLOW)` walk;
  - the leaf is created empty by Atrium, and its `LeafId` is stored for the record's whole life.
- **Branch:** Atrium creates it explicitly (`create_branch`) and stores `branch_created = true` only after that succeeds. Then `add_worktree`.
- **Removal** of `Owned` worktrees only:
  - requires the current folder's `LeafId` to equal the stored one ("the folder was replaced" otherwise), and no live session, terminal, run or operation there;
  - branch deletion is bound to the recorded tip.
- **Never:** Atrium never runs `git worktree prune`, and never removes a `Main` or `Discovered` worktree or a branch it didn't create.
- **Recovery** acts only on a record's own `op`, `LeafId` and `branch_created`.

**Test:**
- symlink, `..`, other-owner and group-writable ancestors are refused;
- a folder replaced before removal is refused;
- a crash at each create and remove step recovers without touching foreign folders or branches.

**S8. Build slots are isolated.**
- **Path:** a slot is `<cache>/atrium/<first 12 hex of sha256(canonical data_dir ‖ workspace_id)>/<n>`, for `n < runner_slots`:
  - `<cache>` is `$XDG_CACHE_HOME`, else `~/.cache` on Linux, or `~/Library/Caches/Atrium` on macOS;
  - the folder is created 0700;
  - it holds a `.atrium-slot` file naming the full data dir and workspace id.
- **Validity:** a slot whose marker doesn't match, or whose path is a symlink or isn't owned by the user, is refused: the run gets `Reject`.
- **Use:**
  - one run per slot at a time;
  - a stable install and a development daemon never share slots, because their data dirs differ;
  - slots past `runner_slots` are no longer assigned and are kept on disk.

**Test:** a marker mismatch, a symlinked slot, two data dirs, and a resize while a run is going.

**S9. Atrium reads repository content only when the user acts.**
- **Without a user action**, the daemon runs only program-free git commands: `version`, `rev-parse`, `worktree list --porcelain`, `config --get`, `check-ref-format`, `branch`/`update-ref` on refs. This covers daemon start, discovery, recovery and any agent event.
- **On a user action** it may run status, diff, fingerprint, add, commit, merge and push. A user action is:
  - `RefreshWorktree`, which the app sends only for a click or shortcut, or when the user opens the Changes or Checks tab, or one of the commit, push or merge dialogs;
  - one of the commands named in §3.4;
  - a check run the user started or opted into (S2).
- **Read flags:** reads add `-c core.fsmonitor=false -c core.hooksPath=<empty dir>`, `--no-ext-diff --no-textconv`, and `GIT_OPTIONAL_LOCKS=0`.
- **What may still run:** filter drivers, hooks and credential helpers can run inside those actions, as the user's `git` would run them. Settings → Security lists them.

**Test:**
- marker programs configured as a filter, fsmonitor, textconv, an external diff and every hook;
- daemon start, discovery, recovery and 100 agent tool events produce no marker.

**S10. Terminals.**
- **Ownership:** the daemon owns them. Only App and Dev connections attach or write.
- **The shell:** the login shell from the passwd entry, `-l`, cwd = the worktree, environment without `ATRIUM_*`.
- **Boundary:** the terminal owns the shell's session. `setsid`'d processes are outside it, and Settings says so.
- **Close** (an explicit close, a natural shell exit, worktree removal, or daemon stop) runs `Pty::close`. A crash is followed by `kill_recorded_session`. An unverified cleanup blocks the worktree (S13).
- **Output** is drained continuously and never back-pressures the shell. A lagging client's stream is closed with `Lagged`. **There is no scrollback replay:** a (re)attach gets a fresh screen with a "[earlier output not kept]" line, plus a resize so that full-screen programs redraw.
- **Input** is queued up to `TERMINAL_INPUT_QUEUE_BYTES`. Past that, input is dropped and reported (`StreamInputDropped`, coalesced per stream), never silently.

**Test:**
- foreground, background and stopped jobs, and a pipeline, all killed on close and on natural exit (Linux and macOS);
- recovery after a daemon kill;
- a non-reading shell;
- a stream from a non-App role is refused.

**S11. Untrusted output stays text.**
- Terminal output, check logs, diffs and config are untrusted.
- xterm.js runs with OSC 52 off and no image protocols.
- OSC 8 links open only on a click, under `m1.md` §12's rules.
- Titles are cut to 80 characters.
- No such string selects a Tauri command, a window label or a capability.

**Test:** OSC 52, OSC 8 links to `file:` and `javascript:`, and a 1 MB title.

**S12. A failed check reaches the inbox once, for the right turn.**
- **Ordering:** `seq` is the durable enqueue order.
- **What counts as a verdict:** a run counts only if it is complete and finished `Passed` or `Failed`, **and** its `seq` is greater than the worktree's last verdict seq. Older verdicts are ignored. `Cancelled`, `Superseded`, `Interrupted`, `Error` and incomplete runs set nothing and clear nothing.
- **What a verdict does** (in `finish_run`'s transaction):
  - a `Failed` AfterTurn verdict whose `(incarnation, turn)` is still its thread's latest completed turn sets that thread's `checks_failed`;
  - any verdict clears `checks_failed` on that worktree's threads where it points to a lower seq.
- **Also cleared by:** `TurnStarted`, `MarkRead`, and the pruning of the referenced run.
- **Ranking:** below `CleanupUnverified`.
- **Notification:** M1's rules, with `notify_checks_failed`.

**Test:**
- a slow early failure finishing after a later pass sets nothing;
- a late result for an old turn sets nothing;
- a superseded run clears nothing.

**S13. Every process is cleaned up as M1 cleans up, and an unverified one blocks what it could touch.**
- **Recording:** every git, check and terminal process (reads included) goes through `ProcessRecorder`:
  1. `intent` (durable);
  2. `spawn_group` (or `Pty::spawn`);
  3. `confirm`;
  4. completion **only** through `supervise::terminate` (or `Pty::close`), on natural exit as well as on cancel, never by reaping directly;
  5. `clear` after a verified-empty group or session.

  A failing `confirm` kills the group, and the operation fails with `Record`.
- **At start:** every row is handled with `kill_recorded` (or `kill_recorded_session`). A row with no identity (a crash between `intent` and `confirm`) counts as unverified.
- **What an unverified cleanup blocks** (persisted `CleanupUnverified` blocks):
  - for a check: its worktree, its root and its slot;
  - for git: its root, and its worktree if any;
  - for a terminal: its worktree.
- **What a block stops:**
  - a root block: git writes, run starts, and worktree creation and removal in that root;
  - a worktree block: run starts, git writes and new terminals there;
  - a slot block: runs are no longer assigned to it.
- **Lifting a block:**
  - `AcknowledgeBlock` removes only that one block;
  - `LockFile` blocks (a lock file left by an interrupted write) clear only when a refresh finds the file gone, and **Atrium never deletes lock files**;
  - blocks are independent records, so recovery steps never overwrite one another.

**Test:**
- the daemon killed between `intent` and `confirm`, during a check, during a commit, and during a terminal session;
- a leader that exits while children remain;
- each block stops exactly its resources;
- acknowledging one block leaves the others.

**S14. Bounded wire and commands.**
- **Size limits:**
  - each new response and update type has a maximum serialized size, computed from §5's caps and checked by a test that builds the largest legal instance of each (≤ `MAX_RESPONSE_BYTES`);
  - lists are capped, and what didn't fit is counted (`omitted_files`, `omitted_worktrees`);
  - worktrees past `MAX_WORKTREES_TOTAL` are not recorded at all (owned creation is refused), so the snapshot is complete for everything recorded.
- **Deadlines:** every command answers within `COMMAND_DEADLINE`, all subprocesses included. Past it, they are cancelled and the answer is `DeadlineExceeded`. Long writes (commit, push, merge, PR, worktree create and remove, terminal close) answer at once and report their outcome through `GitOpUpdated`, `WorktreeUpdated` or `TerminalUpdated`.
- **Lanes:** the writer serves at most 4 control frames, then 1 stream frame, then 1 event frame, whenever the other lanes have data. Control updates are coalesced per id, so the control queue is bounded by the number of ids.

**Test:** the largest instances; a 1 GB `GetDiff` repository hitting the deadline; a control flood with a terminal and a replay running alongside.

**S15. Check logs.**
- **Storage:** mode 0600, `O_NOFOLLOW`, never readable by agents.
- **Contents:** the first 1 MiB and the last 7 MiB of each check, with `dropped_bytes` counted.
- **`OpenCheckOutput`:**
  - for a finished check, the stored log, with "[atrium: N bytes omitted]" between head and tail;
  - for a running check, live output from the moment of attaching, preceded by "[atrium: showing output from now]".
- **Pruning:**
  - only finished runs past `CHECK_RUNS_KEPT_PER_WORKTREE` are pruned; queued and running runs never are;
  - rows go first, then the files are unlinked;
  - at start, orphan log folders are swept;
  - an open stream keeps its file open and completes.
- **Disk errors:** a failed write sets `log_error`, and the check continues.

**Test:** pruning while a stream is open; a crash between the row and the unlink; a full disk.

**S16. The app checks its daemon [D-013] (Astra round 2: kept).** Before trusting `Welcome` or `Incompatible` (and before any upgrade signal), the app checks that the socket peer's executable:
- is named `atriumd`;
- has a canonical path inside the app's **install root**:
  - stable installs: the folder holding `.atrium-install-root`, the parent of the app's commit folder (S17);
  - otherwise: the folder of the app's own executable;
- along with every folder from that root down, is owned by the user or root and isn't group- or world-writable.

The executable is found from the peer's pid, through `SO_PEERCRED` and `/proc/<pid>/exe` on Linux, or `LOCAL_PEERPID` and `proc_pidpath` on macOS.

**If the executable is replaced while running:**
- Linux's ` (deleted)` path is accepted inside the root;
- otherwise the peer is accepted if its pid, start time and executable path match the lock file's identity, and that path passes the same check.

**On failure:**
- no command is sent;
- `Incompatible` is not acted on, so no daemon is killed;
- the window says "Atrium couldn't verify its daemon (<path>)".

This doesn't protect against a same-user process that rewrites files inside the root (`m1.md` §4). It does stop a stray process on the socket from driving the UI and its previews.

**Test (Linux and macOS):**
- the sibling daemon is accepted;
- an older stable daemon in another commit folder is accepted and replaced;
- a copy outside the root is refused, and nothing is killed;
- a group-writable root is refused;
- a rebuilt (replaced) development daemon is accepted.

**S17. The stable Atrium is isolated.** `scripts/install-stable <ref>`:
- builds `--profile perf`;
- installs to `~/.local/opt/atrium/<commit>/` (on macOS, `~/Applications/Atrium Stable.app`), with `.atrium-install-root` in the parent folder;
- keeps the last 3 commits, and never deletes the folder of a running daemon (checked through the lock file);
- installs a launcher that sets `ATRIUM_HOME` to `~/.local/share/atrium-stable` (on macOS, `~/Library/Application Support/Atrium Stable`).

Development runs keep the default paths; the stable socket, lock, identity, database and slots (S8) never meet them. "Keep agents running" stays off for the stable install.

**Test:** idempotent installs; a development run alongside the stable one changes no file under the stable home.

## 5. Limits and performance

**Limits** (`limits.rs`, section "Workspaces"; values PLAN §4 doesn't give are proposals; any change is a CR):

| Constant | Value | | Constant | Value |
|---|---|---|---|---|
| `MAX_WORKSPACES` | 16 | | `MAX_ROOTS_PER_WORKSPACE` | 4 |
| `MAX_WORKTREES_TOTAL` | 512 | | `MAX_THREADS_LISTED_PER_WORKTREE` | 16 |
| `MAX_PATH_BYTES` | 1,024 | | `MAX_NAME_CHARS` / `WORKTREE_SLUG_MAX` | 80 / 40 |
| `MAX_RESPONSE_BYTES` | 8 MiB | | `COMMAND_DEADLINE` | 8 s (the bridge's is 10 s) |
| `ATRIUM_TOML_MAX_BYTES` | 256 KiB | | `MAX_CHECKS_PER_ROOT` / `MAX_CONFIG_ERRORS` | 32 / 20 |
| `MAX_CHECK_COMMAND_BYTES` | 8 KiB | | `CHECK_DEFAULT_TIMEOUT` / `CHECK_MAX_TIMEOUT` | 30 min / 6 h |
| `CHECK_KILL_GRACE` | 5 s | | `MAX_CHECK_OUTPUT_BYTES` | 8 MiB (1 + 7) |
| `MAX_RUNNER_SLOTS` | 4 | | `MAX_QUEUED_RUNS_PER_WORKSPACE` | 32 |
| `CHECK_RUNS_KEPT_PER_WORKTREE` | 20 | | `GIT_OPS_KEPT_PER_WORKTREE` | 20 |
| `GIT_WORKTREE_TIMEOUT` | 5 min | | `GIT_COMMIT_TIMEOUT` / `GIT_PUSH_TIMEOUT` / `GIT_MERGE_TIMEOUT` / `GH_TIMEOUT` | 10 / 5 / 5 / 2 min |
| `GIT_STDERR_TAIL_BYTES` | 16 KiB | | `MAX_GIT_OUTPUT_BYTES` | 64 MiB (status and diff only; past it, `omitted`/`truncated`) |
| `MAX_DIFF_FILES` | 1,000 | | `MAX_FILE_DIFF_BYTES` / `MAX_DIFF_LINE_BYTES` | 4 MiB / 16 KiB |
| `MAX_COMMIT_MESSAGE_BYTES` / `MAX_COMMIT_FILES` | 64 KiB / 1,000 | | `PREVIEW_TTL` | 10 min |
| `MAX_TERMINALS` / `MAX_TERMINALS_PER_WORKTREE` / `TERMINALS_EXITED_KEPT` | 32 / 8 / 32 | | `TERMINAL_INPUT_QUEUE_BYTES` | 256 KiB |
| `TERMINAL_HANGUP_GRACE` | 2 s | | `TERMINAL_COLS` / `TERMINAL_ROWS` | 2..=1000 / 1..=500 |
| `MAX_STREAMS_PER_CONNECTION` | 64 | | `STREAM_FRAME_BYTES` / `MAX_STREAM_QUEUE_BYTES` | 64 KiB / 4 MiB |
| `MAX_BLOCKS` | 64 (at the cap, no new process starts anywhere until one is cleared) | | | |

**Performance.**
- **Where:** on the stage candidate (§6), with committed commands. Linux runs are M2S1-14's; macOS runs are Pedro's. D-111's conditions apply, and frames are read by D-111/D-196's rule.
- **M1's §14 rows** are re-run and gate as in M1: cold start, per-launch idle memory, pop-outs, 10-thread streaming, reconnect with 1,000 events behind (plus 4 attached terminals), and daemon idle RSS. The store holds 5 workspaces, 50 worktrees and 200 threads.
- **New rows** are proposals, with p95 over 20 runs unless a row says otherwise:

| Row | Fixture and boundaries | Gate |
|---|---|---|
| Terminal echo | `cat` in one terminal; keydown in the webview → the echoed glyph's frame (rAF) | p95 < 30 ms; < 50 ms while a second terminal runs `yes` |
| Terminal throughput | `head -c 75000000 /dev/urandom \| base64`; the producer's first write → xterm.js parses the last byte; 3 runs | < 10 s each, no `Lagged`, ≤ 5 % frames over 33 ms |
| Diff | the Atrium repo plus a committed 300-file / 20k-line change; `GetDiff` → list painted; a click → first hunk painted | < 250 ms; < 150 ms |
| Diff scrolling | a 10k-line file diff, scripted scroll, 5 runs | ≤ 1 % frames over 16.7 ms |
| Status | the Atrium repo, 3 modified files; `RefreshWorktree` → its response | p95 < 200 ms |
| Worktree creation | the Atrium repo, 10 runs; `CreateWorktree` → `WorktreeUpdated(Ready)` | p95 < 2 s |
| Runner overhead | an empty queue, one `true` check; `RunChecks` → `started_ms` | p95 < 200 ms |
| Check output | a check running `yes 'atrium check output 0123456789' \| head -c 50000000`, Checks tab following it; run start → `OutputEnded` | < 15 s; the 10-thread streaming rule holds in a second window; no `Lagged` |

## 6. The move-in (PLAN §8.7)

**Gate items performed by the driver, not by any task's Definition of Done:**
1. Cut an immutable tag `m2s1-rc<N>` on `dev` once every task is merged and green. Install it with `install-stable` (S17).
2. Add `~/atrium`. Its `atrium.toml` (M2S1-15) holds:
   - checks: fmt, clippy, the protocol TS check, `cargo test --workspace`, `pnpm typecheck`, `pnpm test`, `pnpm build`;
   - env: `CARGO_TARGET_DIR=${ATRIUM_SHARED_DIR}/target` and `CARGO_BUILD_JOBS=8` (D-211).

   On rodrigo's machine, set `runner_slots = 3`.
3. Start the orchestrator thread: Claude Code on Opus 5.5, in the main checkout on `dev`. M2S1-01 must be "go", with its follow-ups merged (M2S1-16).
4. Work through one real small task end to end, on Linux and on macOS:
   - workers' worktrees appear as discovered worktrees;
   - the task's Definition of Done runs from Checks;
   - Changes reviews it;
   - it merges into `dev` and `dev` is pushed;
   - inbox and `⌘J` are used throughout.

   Record it in `docs/demos/M2S1-move-in.md`, and friction in `docs/agents/move-in-friction.md`.
5. After sign-off, `main` moves and the stable install is redone from `main`.

Claude Code on its own, `scripts/handoff`, `scripts/agent-run` and the `agy` hook stay unchanged.

## 7. Open questions (for the driver)

1. **S1, the presets [D-013, Pedro].** Recommendation: adopt the table. Rules keep rev 4's per-part authority, and the table only fills uncovered parts.
2. **S2, trust and opt-in automatic checks [D-013, Pedro].** Recommendation: adopt.
3. **S16, daemon identity [D-013, Pedro].** Recommendation: keep it in stage 1, as Astra asked. The alternative is to defer it to M8, which would need an explicit security exception: until then a stray process on the socket could fabricate UI state and previews.

Settled in the text (proposals):
- one root per thread;
- worktree and branch defaults;
- no automatic git reads (S9);
- no Skip hooks;
- single-URL push;
- terminals without replay;
- the stable layout;
- local merge included;
- archive keeps the worktree.

## 8. Tasks and acceptance requirements

**Routing and limits.**
- Routing follows PLAN §8.2. On rodrigo's shifts D-124/D-134 apply, and the driver may re-route.
- Limits: PLAN §8.4, and D-211's on rodrigo's machine. One Opus UI worker at a time (D-048).

**Every task's Definition of Done includes:**
- PLAN §8.4's common items;
- its un-ignored `m2s1_*` stubs;
- every promise in §4 that its owned paths implement, with that promise's **Test**;
- the numbered requirements below.

| ID | Task | Model | Reviewer | Depends on |
|---|---|---|---|---|
| M2S1-01 | Spike: the orchestrator loop inside Atrium | Opus 5.5 | Codex | contract approved |
| M2S1-02 | `atrium-git` | Sol 6.1 | Sonnet / Opus | freeze |
| M2S1-03 | `atrium-checks` | Sol 6.1 | Sonnet | freeze |
| M2S1-04 | `atrium-host`: PTY, `ProcessRecorder` support | Argon (rodrigo: Neon high) | Codex + Opus | freeze |
| M2S1-05 | Store: 0002, `WorkspaceStore` | Sonnet 5.5 | Neon / Argon | freeze |
| M2S1-06 | Policy (S1) | Opus 5.5 | Neon high + Codex | freeze, Pedro on S1 |
| M2S1-07a | Daemon: workspaces, worktrees, git ops, checks, blocks, sessions, recovery | Sol 6.1 | Sonnet / Opus | 02, 03, 04, 05, 06, 08 |
| M2S1-07b | Daemon: streams, lanes, terminals | Sol 6.1 | Neon / Argon | 04, 05 |
| M2S1-08 | Attention: `ChecksFailed` | Sonnet 5.5 | Neon medium | freeze |
| M2S1-09 | Client, bridge, daemon identity (S16) | Sonnet 5.5 | Codex | freeze; 07b for live tests |
| M2S1-10 | UI: wiring, sidebar, settings, new thread, header, rule scope, archive | Opus 5.5 | Codex + screenshots | 07a, 09 |
| M2S1-11 | UI: Changes, commit, push, PR, merge | Opus 5.5 | Codex + screenshots | 10 |
| M2S1-12 | UI: Terminal, Checks, inbox card | Opus 5.5 | Codex + screenshots | 11, 07b |
| M2S1-13a | TS generation, serde shapes | Hydrogen / Neon medium | Sonnet | freeze |
| M2S1-13b | Adversarial suite (every §4 Test, hostile) | Argon / Neon high | Opus | 06, 07a, 07b, 09 |
| M2S1-14 | Performance harnesses, Linux runs | Sonnet 5.5 | Codex | 12 |
| M2S1-15 | `atrium.toml`, `install-stable`, demo | Sonnet 5.5 | Codex | 12, 13b |
| M2S1-16 | Follow-ups from M2S1-01 (empty with a note if none) | per its paths | cross-provider | 01 |

That makes **18 tasks**.
- **First wave after the freeze:** 02, 03, 04, 05, 08 and 13a. M2S1-01 starts once the contract is approved.
- **Then:** 06, 07a, 07b and 09; then 10 → 11 → 12; then 13b, 14 and 15.

**M2S1-01** must:
1. report "go" or "no-go" with recorded evidence on:
   - whether `Agent` and `run_in_background` completions reach an idle `claude -p` stream-json session;
   - how `Agent` subagents' calls reach the gate, and with what verdicts under Normal, Trusted and FullAccess;
   - the asks per hour from S1 and D-218, from a replayed session's commands;
2. list every change needed, with paths, so that the orchestrator can assign them to M2S1-16 (or file a CR) before "go".

**M2S1-02** must:
1. follow S4–S7 and S9 and their Tests, under git 2.39 and the current git;
2. apply `GIT_LITERAL_PATHSPECS=1` and the `FileId` checks to every path the client gives;
3. diff:
   - `SinceBase` (owned worktrees only) compares against `merge-base(HEAD, base.commit)`, or gives `Precondition` when there is none;
   - `Uncommitted` compares against HEAD, or against the empty tree when HEAD is unborn;
   - symlinks show their target text;
   - `Full` context is capped by `MAX_FILE_DIFF_BYTES` with `truncated`;
4. handle conflicted files: listed, with no hunks;
5. leave the real index untouched in `tree_fingerprint`;
6. honour every deadline and cancel token, leaving no process behind (S13).

**M2S1-03** must:
1. parse every key with its default:
   - `run_after` = manual;
   - `fail_fast` = false;
   - `prepare` = none;
   - `env` = empty;
   - `branch_prefix` = `atrium/`;
   - `merge` = no-ff;
2. report errors on bad names (`[a-z0-9_-]{1,64}`, not `prepare`), on `env` values that reference anything beyond `${ATRIUM_SHARED_DIR}`, `${ATRIUM_WORKTREE}`, `${ATRIUM_ROOT}` and `${HOME}`, and on the refused `env` keys (`PATH`, `HOME`, `SHELL`, `LD_*`, `DYLD_*`, `ATRIUM_*`);
3. put later-stage keys in `notices`;
4. queue FIFO per workspace:
   - a queued AfterTurn run is `Superseded` by a newer AfterTurn run of the same worktree;
   - Manual runs are never superseded;
5. run `prepare` as result 0;
6. run each check under `/bin/sh -c`, with stdin `/dev/null`, one pipe for output, the daemon's environment without `ATRIUM_*` plus the `ATRIUM_*` run variables and the config's `env`;
7. on timeout, SIGTERM then SIGKILL after `CHECK_KILL_GRACE`;
8. compute `changed_during_run` from the two fingerprints, or `None` if either one failed;
9. follow S8, S13, S15 and the `RunSink` order.

**M2S1-04** must:
1. implement `Pty` and `kill_recorded_session` to S10 and S13, on Linux (`/proc` session ids) and macOS (`proc_listallpids` / `proc_pidinfo`);
2. leak no fd above 2 into the shell;
3. document the boundary.

**M2S1-05** must:
1. write migration 0002, tested from an M1 database with data, with rollback on a forced failure;
2. implement every `WorkspaceStore` method, including the S12 rule and S15's pruning order;
3. keep closing writes (run and terminal ends, `process_clear`) working while read-only.

**M2S1-06** must:
1. implement S1 and its Test;
2. leave rev 4's and D-218's suites unchanged and passing.

**M2S1-07a** must:
1. validate roots:
   - absolute, canonical, a main worktree;
   - git at least 2.39;
   - not `/`, `~` or Atrium's folders;
   - not already in a live workspace;
2. set `cloud_synced` (the four folders, plus Documents and Desktop on macOS);
3. run discovery up to `MAX_WORKTREES_TOTAL`;
4. wire `sessions.rs`: cwd, the gate's `folder`/`git_dirs`/`workspace_id`, and `PermissionPolicy::Ask` for Careful, Normal and Trusted;
5. implement S2, S3, S6, S7, S9, S12, S13 and S14 through the daemon, with socket tests for every command and every error code;
6. run recovery in this order: processes, operations, worktree intents, lock files, orphan logs, discovery.

**M2S1-07b** must:
1. implement stream frames in both directions;
2. implement S10 and S14's lanes, and their Tests;
3. drain the terminal reader while no client is attached.

**M2S1-08** must: rank `ChecksFailed` below `CleanupUnverified`, keep the attention fields, and honour `notify_checks_failed`.

**M2S1-09** must:
1. route each stream to the window that attached it, accepting input only from that window;
2. keep a terminal attached across `needs_resync`;
3. carry binary data over the Tauri channel;
4. register its commands in `src-tauri/src/lib.rs`;
5. implement S16 and its Test.

**M2S1-10, 11, 12** must:
1. build the views listed below, each with its loading, empty, error and blocked states, screenshotted light and dark;
2. send `RefreshWorktree` only on the gestures S9 lists;
3. route every shortcut through the palette and avoid collisions with existing ones;
4. let no UI-thread task exceed 50 ms during the benches.

The views:
- **10:**
  - **Sidebar:** workspaces → worktrees (`Main`, owned, discovered) → threads, with a checks badge, blocks with their actions, and a notice for cloud-synced roots;
  - **Add folder** (`⌘⇧O`);
  - **Workspace settings:** name, roots, preset, review and trust of `atrium.toml`, `auto_checks` with S2's text, slots, notifications;
  - **New thread** (`⌘N`): provider, preset, and location (new worktree with name and free-text base, existing worktree, or main checkout);
  - **Thread header:** branch, base, ahead count, preset, checks mode;
  - the rule editor's Workspace scope (`rule-form.ts`);
  - the Security page's text for S9, S10 and S16;
  - **Archive dialog:** keep (the default), remove, delete if merged.
- **11:**
  - **Changes:** scope switch, file list (`j`/`k`), unified CodeMirror view (`n`/`p`), Refresh (`r`);
  - **Commit dialog:** S5's wording, "hooks run";
  - **Push dialog:** the preview, `Unknown` wording;
  - **PR dialog:** base, title, body, draft;
  - **Merge dialog:** the preview with blockers, and the `cleaned` result.
- **12:**
  - **Terminal tabs:** WebGL with a DOM fallback, fit addon, 10k lines of client scrollback, S11, the "[earlier output not kept]" line on reattach, dropped-input notice;
  - **Checks:** the run list, Run (`⌘⇧R`), Cancel (`⌘.`), the output view (S15), and the config banner;
  - the **`ChecksFailed` inbox card**, showing `attention_detail` with an Open action.

**M2S1-13a** must: keep `protocol.ts` generated and checked, and add serde shapes for every new type, including `StartThread` without `location`.

**M2S1-13b** must: write hostile versions of every §4 Test, including the rows of S1's table against hostile paths.

**M2S1-14** must: commit a command for every §5 performance row, extend the M1 harnesses with the workspace load, and record the Linux numbers in `docs/spikes/M2S1-perf.md`.

**M2S1-15** must:
1. commit `atrium.toml` (§6);
2. commit `install-stable` to S17;
3. commit `m2s1_demo.py`, which drives the §8 views on a temporary repository and passes on both platforms;
4. confirm that the project's budget tests pass under the slot path.

**M2S1-16** must make the changes M2S1-01 listed, with fixtures and tests.

**Gate review plan.**
1. **Before dispatch:**
   - Astra approves this contract;
   - rodrigo approves;
   - Pedro confirms S1, S2 and S16;
   - Astra reviews the generated contract code (`lib.rs` files, the schema, the protocol) before the freeze is declared.
2. **Each task:** the D-120 task gate.
3. **Stage gate:**
   - `dev` is green on both platforms, with `m1_demo.py` at 27/27 and `m2s1_demo.py` passing;
   - §5's performance rows are met on both platforms;
   - the §6 move-in rehearsal is recorded.
4. **Reviews:**
   - Astra: architecture;
   - Neon high, in Argon's role: §4 security;
   - Opus integrates.
5. **Sign-off:** the driver signs off; `main` moves.

## Appendix A. Round 2 findings → draft 3

| # | Resolution |
|---|---|
| 1 | `ConfigError` and `RunAfter` move into the protocol; `RunRequest.thread_id` added; `StartDecision` (Start, Hold, Reject); full store records (§3.6); persistence before enqueue and the `RunSink` order; Astra reviews the generated contract code before the freeze is declared. |
| 2 | §2: one owner per path, including `rule-form.ts`, `Security.tsx` (10), `src-tauri/src/lib.rs` (09), host `lib.rs` (contract), inherited harnesses (14); a stated rule for stub bodies and test stubs. |
| 3 | S1: rev 4's procedure, step 6 included, is kept verbatim; the table covers only uncovered parts; the D-218/D-219 floor applies, and the D-220 exceptions stay as recorded. |
| 4 | **Cut:** no automatic repository read ever (S9). Program-free commands only without a user action, with a marker-program test. |
| 5 | S4: single-URL remotes only; the push goes to the previewed URL itself; `--no-follow-tags --recurse-submodules=no`, push options cleared; an opaque preview id held by the daemon, revalidated under the root lock and held through execution (S3). |
| 6 | S4: the upstream is installed explicitly after a confirmed success; `upstream_set` reports a partial success. |
| 7 | S5: leading-dash names are accepted; directories and gitlinks refused; selected-path staging replaced (the dialog says so); the hook exception stated; deletion, rename and partial-staging tests. |
| 8 | **Cut:** no "Skip hooks"; hooks run as git runs them. Hook lists were removed from previews. |
| 9 | S6: the operation is bound to the `Main` worktree; destination preconditions include blocks; lock before revalidation; a `MergeResidue` block when not cleaned. |
| 10 | S7: `LeafId` kept for the record's life and checked before removal; `branch_created` stored only after `create_branch` succeeds; no `git worktree prune`; recovery acts only on the record's own evidence. |
| 11 | S8: the slot path is a hash of the data dir and workspace id, with a full marker; stable and development don't share; resizing defined; slots are a workspace setting, not root config; `CARGO_BUILD_JOBS=8` in the move-in config. |
| 12 | S13: unverified cleanup blocks the worktree, the root and the slot as applicable; blocks are persisted and survive restart. |
| 13 | S13: M1's `supervise` lifecycle (`spawn_group`, `terminate` on natural exit and cancel, `kill_recorded`) reused verbatim; intent recorded before spawn; reads recorded too; a missing identity counts as unverified. |
| 14 | S10 and §3.5: `Pty::close` re-enumerates until empty, on natural exit too; `kill_recorded_session` for recovery. |
| 15 | Blocks are independent records, not states; acknowledging clears only that block; lock-file blocks clear only by observation. |
| 16 | **Cut:** no "current" verdict; `changed_during_run: Option<bool>` is `None` when a fingerprint failed. |
| 17 | S12: a durable `seq`; only the highest verdict applies; non-verdict outcomes neither set nor clear; the late-turn rule. |
| 18 | **Cut:** no terminal replay; a reattach gets a fresh screen, a marker line and a resize. |
| 19 | S14: a 4 : 1 : 1 frame schedule; control updates coalesced per id; dropped-input reports coalesced. |
| 20 | S14: lower caps (512 worktrees in total, the rest not recorded); a largest-instance test for every response and update type; `MAX_GIT_OUTPUT_BYTES` limited to types that carry `omitted` or `truncated`. |
| 21 | S14: an overall `COMMAND_DEADLINE` covering all subprocesses, with `DeadlineExceeded`; long work answers at once; `gh` auth probe removed (`gh_installed` only); terminal close is asynchronous. |
| 22 | S15: active runs are never pruned; head-and-tail replay with a marker; live output from the attach point; open streams survive pruning; pruning clears inbox references (S12); Appendix A corrected. |
| 23 | **Cut:** no creation-hook list, no PR title default; inbox details through `attention_detail`. |
| 24 | S16: a bounded daemon identity check kept, with an upgrade path across stable commit folders and replaced binaries; Pedro confirms (Q3). |
| 25 | §6: the rehearsal is a driver gate item, not M2S1-15's; M2S1-01's follow-ups are assigned to M2S1-16 (or a CR) before "go"; the check-output row has a producer and boundaries; inherited harnesses are owned by 14. |
