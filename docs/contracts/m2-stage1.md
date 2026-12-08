# M2 stage 1 contracts (move-in)

Status: **draft 2, 2026-12-08, not approved.** Written by an Opus 5.5 orchestrator subagent under rodrigo's go (D-221). Draft 1 (`5a4e9f3`) was reviewed by Astra (`docs/agents/reviews/M2-stage1-contract-round1.md`, verdict rework, 25 findings); this draft addresses every finding, and Appendix A maps each one to its resolution. Next: Astra round 2; rodrigo approves the text. Pedro confirms each item marked **[D-013]** (a security or approval default) before any task that implements it starts, as he did for rev 4 (D-157). After the freeze, changes go through `docs/agents/change-requests.md`.

Stage 1 is the first half of PLAN §5's M2 (D-195): what Atrium needs so the project can move into it. Where PLAN is silent, the draft proposes a choice and marks it **(proposal)**. The rule for this draft is **the smallest correct design**: where a promise isn't needed for stage 1 or for the move-in, it is removed rather than specified. Every limit is a number in `atrium_protocol::limits` (§3.9).

Decisions this contract builds on: D-011 (heavy features are opt-in), D-012 and D-044 (enforcement is shown, not imposed), D-045 (human-control authority), D-046 (single-use approvals), D-120 (the task gate), D-123 and D-211 (one shared build folder; higher limits on rodrigo's machine), D-195 (the two stages), D-200 and D-202 (the release App identity is M8), D-218 to D-220 (a directory change always asks), and rev 4 (`m1-policy-rev4.md`).

## 1. Goal and non-goals

**Goal.** At stage 1's gate, a user can:
1. add git folders as a workspace;
2. start threads (Claude Code or Codex, as in M1) in a new worktree and branch, in the root's main checkout, or in a worktree that already exists;
3. run the project's checks from a trusted `atrium.toml`, by hand or (opt-in) after each turn, one run per shared build folder (D-123), with live output and stored results;
4. see a worktree's changes and use a terminal in it;
5. commit selected files, push the current branch, optionally open a PR through `gh`, and merge a branch locally into the main checkout;
6. keep using M1's inbox, approvals and rules for all of this.

Then the project moves in (§9).

**Non-goals.** Nothing in this contract implements or pre-builds these:
- **Stage 2 (D-195):**
  - checkpoints and revert;
  - worktree environments: `copy`, `setup`, `teardown`, `ports`, `[preview]`;
  - the auto-fix loop;
  - the MCP server and every MCP tool (`ClientRole::Agent` stays rejected);
  - review cards, risk flags, the "unverified" label;
  - inline diff comments, the editor, the Files tab;
  - the OpenCode and ACP adapters, the history importers, the build archive;
  - PLAN §3.22 and slash commands.
- **M5:** conflict radar, base drift, rebase, the merge queue, delegation, notes, handoffs.
- **M6:** backlog, schedules, per-workspace preset management beyond §6.2's default.
- **Removed from draft 1, not needed for the move-in:**
  - a "Mark ready" action and the `ReadyForReview` state;
  - thread states for checks;
  - browsing a single commit's diff;
  - a base-branch list;
  - a user-chosen shared build folder and its Clear button;
  - storing PR URLs;
  - daemon authentication by the app (§11, question 4).
- **Never in stage 1:** force-push, amend, partial-hunk staging, stash, switching branches in a worktree, submodule operations, Git LFS handling.

## 2. Code contracts

### 2.1 Contract files (written by the orchestrator at freeze)

| Contract | Path | What it fixes |
|---|---|---|
| Workspaces | `crates/atrium-protocol/src/workspace.rs` (new) | ids, workspace/root/worktree summaries, settings, config state |
| Git | `crates/atrium-protocol/src/git.rs` (new) | status, diff, commit, push and merge previews, git operations |
| Checks | `crates/atrium-protocol/src/checks.rs` (new) | run ids, triggers, run and check states, summaries |
| Terminals | `crates/atrium-protocol/src/terminal.rs` (new) | terminal ids, summaries, stream ends |
| Threads | `crates/atrium-protocol/src/thread.rs` | `Location::Worktree`, `InboxReason::ChecksFailed`, `ThreadSummary.checks_failed` |
| Policy | `crates/atrium-protocol/src/policy.rs` | `RuleScope::Workspace`, `RememberScope::Workspace` |
| Wire | `crates/atrium-protocol/src/wire.rs` | `PROTOCOL_VERSION` 3, client stream frames, the new commands and messages, the new `ErrorCode`s |
| Limits | `crates/atrium-protocol/src/limits.rs` | §3.9 |
| Git runner | `crates/atrium-git/src/lib.rs` (new crate) | §2.4 |
| Checks runner | `crates/atrium-checks/src/lib.rs` (new crate) | §2.5 |
| PTY | `crates/atrium-host/src/pty.rs` (new) | §2.6 |
| Core | `crates/atrium-core/src/lib.rs` | `WorkspaceStore` (§2.7), `PolicyInput`'s new fields (§6.2) |
| Process records | `crates/atrium-host/src/supervise.rs`: new items only | `ProcessId`, `ProcessOwner`, `ProcessRecorder` (§2.4), used by `atrium-git`, `atrium-checks`, the daemon and the store |
| Gate config | `crates/atrium-core/src/policy/gate.rs`: `SessionGateConfig` only | gains `folder`, `git_dirs`, `workspace_id` (§6.2) |
| Store schema | `crates/atrium-core/schema/0002_workspaces.sql` (new) | §4. `0001_init.sql` is never edited again |
| Daemon skeleton | `crates/atrium-daemon/src/commands.rs` (one arm per new command), `src/lib.rs` (init and recovery call sites), `src/hub.rs` (the `ChecksFailed` notification kind) | each arm or call site calls a function in the owning task's module, stubbed `unimplemented!("M2S1-xx")` |
| Dependencies | root `Cargo.toml`, `Cargo.lock`, `app/package.json`, `app/pnpm-lock.yaml` | §2.3 |
| Test stubs | `crates/*/tests/m2s1_*.rs`, `crates/atrium-protocol/tests/serde_shape.rs` | `#[ignore = "M2S1-xx"]`; a task un-ignores and passes its own |

At freeze, the protocol files include the `cfg_attr(feature = "ts", derive(specta::Type))` derives, so no task edits them. The module docs are the specification, as in M1.

### 2.2 Ownership

Every path that stage 1 changes has exactly one owner. Shared files are split by function: the contract writes the dispatch, and each task fills only its own function bodies.

| Path | Owner |
|---|---|
| everything in §2.1 | orchestrator (contract) |
| `crates/atrium-git/**` except the `lib.rs` signatures | M2S1-02 |
| `crates/atrium-checks/**` except the `lib.rs` signatures | M2S1-03 |
| `crates/atrium-host/src/pty.rs` bodies, `crates/atrium-host/tests/m2s1_pty.rs` | M2S1-04 |
| `crates/atrium-core/src/store/**`, `crates/atrium-core/tests/m2s1_store*.rs` | M2S1-05 |
| `crates/atrium-core/src/policy/**` except `SessionGateConfig`'s fields, `crates/atrium-core/tests/m2s1_policy*.rs` | M2S1-06 |
| `crates/atrium-core/src/attention/**`, `crates/atrium-core/tests/m2s1_attention.rs` | M2S1-08 |
| `crates/atrium-daemon/src/{workspaces,worktrees,git_ops,checks}.rs`; the bodies of their arms in `commands.rs`; the workspace, worktree, git and checks recovery functions called from `lib.rs`; **`sessions.rs`** (the location → cwd, gate `folder`/`git_dirs`/`workspace_id`, and `PermissionPolicy` wiring); `hub.rs`'s `ChecksFailed` posting; `crates/atrium-daemon/tests/m2s1_{workspaces,worktrees,git,checks,sessions}.rs` | M2S1-07a |
| `crates/atrium-daemon/src/{streams,terminals}.rs`, `codec.rs`, `conn.rs`; the bodies of the terminal and stream arms; the terminal recovery function; `crates/atrium-daemon/tests/m2s1_{streams,terminals}.rs` | M2S1-07b |
| `crates/atrium-client/**`, `app/src-tauri/src/{streams,bridge}.rs`, `app/src/daemon/{client,reduce}.ts` and their tests | M2S1-09 |
| `app/src/{App.tsx,index.tsx,state.ts}`, `app/src/workspace/**`, `app/src/ui/{Sidebar,ContextPanel,Settings,RulesList,RuleEditor}.tsx` and their tests | M2S1-10 |
| `app/src/changes/**` | M2S1-11 |
| `app/src/terminal/**`, `app/src/checks/**`, `app/src/ui/InboxCard.tsx` | M2S1-12 |
| `crates/atrium-protocol/bindings/protocol.ts`, `crates/atrium-protocol/examples/export-ts.rs`, `crates/atrium-protocol/tests/**` | M2S1-13a |
| `crates/atrium-daemon/tests/m2s1_adversarial*.rs`, `crates/atrium-core/tests/m2s1_adversarial*.rs` | M2S1-13b |
| `app/scripts/{terminal_bench,diff_bench,worktree_bench}.py` and their `test_*.py`, `app/src/m2s1-bench.ts`, `crates/atrium-daemon/examples/m2s1_perf.rs`, `docs/spikes/M2S1-perf.md` | M2S1-14 |
| `atrium.toml`, `scripts/install-stable`, `app/scripts/m2s1_demo.py`, `app/src/m2s1-demo.ts`, `docs/demos/M2S1-*.md` | M2S1-15 |
| `crates/atrium-agents/src/claude/**`, `fixtures/agents/claude/**` (only what M2S1-01's report requires) | M2S1-16 |
| `spikes/m2s1-orchestrator/**`, `docs/spikes/M2S1-01-orchestrator.md` | M2S1-01 |

### 2.3 Dependencies (added by the orchestrator at freeze)

- **Dependency direction:** `atrium-protocol` ← `atrium-host` ← `atrium-git`, `atrium-checks` ← `atrium-daemon`.
  - `atrium-core` depends on neither new crate.
  - `atrium-checks` doesn't depend on `atrium-git`: fingerprints come through `RunSink`.
- **New Rust crates:**
  - `portable-pty` (MIT), in `atrium-host`;
  - `toml` with `preserve_order` (MIT/Apache-2.0), in `atrium-checks`;
  - `rustix` features `fs` and `process`, in `atrium-git`.
- **New npm packages** (all MIT):
  - `@xterm/xterm`, `@xterm/addon-webgl`, `@xterm/addon-fit`;
  - `@codemirror/view`, `@codemirror/state`, `@codemirror/language`, `@codemirror/lang-{rust,javascript,markdown,json}`.
- A task that needs anything else files a CR. `unsafe` stays denied outside `atrium-host` and `app/src-tauri/src/macos.rs` (D-061).

### 2.4 `atrium-git`

```rust
pub const GIT_MIN_VERSION: (u32, u32) = (2, 39);

pub struct Git { /* program, base env (§5.4) */ }
pub struct Repo { pub root: PathBuf, pub common_dir: PathBuf }
pub struct RepoInfo { pub repo: Repo, pub head_branch: Option<String>, pub head: Option<String>, pub git_version: (u32, u32, u32) }
pub struct WorktreeEntry { pub path: PathBuf, pub gitdir: PathBuf, pub head: Option<String>, pub branch: Option<String>, pub main: bool, pub locked: bool, pub prunable: bool }

// Defined in atrium_host::supervise (so atrium-git, atrium-checks and atrium-core share them
// without depending on each other), re-exported here.
/// Who a recorded process belongs to (written to `processes`, §4).
pub enum ProcessOwner { GitOp(GitOpId), Worktree(WorktreeId), CheckRun(CheckRunId), Terminal(TerminalId) }
/// Implemented by the daemon over `WorkspaceStore`. `spawned` must have stored the record
/// before it returns; on its error the caller kills the process group and fails the operation.
pub trait ProcessRecorder: Send + Sync {
    fn spawned(&self, owner: ProcessOwner, identity: ProcessIdentity) -> BoxFuture<'_, Result<ProcessId, String>>;
    fn reaped(&self, id: ProcessId) -> BoxFuture<'_, ()>;
}

pub struct CancelToken { /* cloneable; cancel() is idempotent */ }

impl Git {
    pub fn new(program: Option<PathBuf>, base_env: Vec<(OsString, OsString)>, recorder: Arc<dyn ProcessRecorder>) -> Self;
    pub async fn version(&self) -> Result<(u32, u32, u32), GitError>;
    /// `path` must be the top level of a main worktree (not linked, not bare).
    pub async fn discover(&self, path: &Path) -> Result<RepoInfo, GitError>;
    /// Whether any config scope defines filter or diff programs (§5.4). Runs only `git config`.
    pub async fn configured_programs(&self, repo: &Repo) -> Result<Vec<String>, GitError>;
    pub async fn worktrees(&self, repo: &Repo) -> Result<Vec<WorktreeEntry>, GitError>;
    pub async fn branch_exists(&self, repo: &Repo, branch: &str) -> Result<Option<String>, GitError>;
    /// `path` must exist and be empty (Atrium creates it, §5.2).
    pub async fn add_worktree(&self, repo: &Repo, owner: ProcessOwner, path: &Path, new_branch: &str, start_commit: &str) -> Result<WorktreeEntry, GitError>;
    pub async fn remove_worktree(&self, repo: &Repo, owner: ProcessOwner, path: &Path, discard_changes: bool) -> Result<(), GitError>;
    /// Deletes `branch` only if it still points at `expected_tip`
    /// (`git update-ref -d refs/heads/<branch> <expected_tip>`), after `merged_into` check if given.
    pub async fn delete_branch(&self, repo: &Repo, owner: ProcessOwner, branch: &str, expected_tip: &str, merged_into: Option<&str>) -> Result<(), GitError>;
    pub async fn resolve(&self, worktree: &Path, rev: &str) -> Result<Option<String>, GitError>;
    pub async fn status(&self, worktree: &Path, base_commit: Option<&str>) -> Result<GitSummary, GitError>;
    pub async fn diff_summary(&self, worktree: &Path, scope: DiffScope, base_commit: Option<&str>) -> Result<DiffSummary, GitError>;
    pub async fn file_diff(&self, worktree: &Path, scope: DiffScope, base_commit: Option<&str>, file: &FileId, context: DiffContext) -> Result<FileDiff, GitError>;
    /// Tree id of the working tree (tracked + untracked, not ignored) via a temporary copy of the
    /// worktree's index. Never writes the real index. Runs clean filters (§5.4).
    pub async fn tree_fingerprint(&self, worktree: &Path) -> Result<String, GitError>;
    pub async fn commit_info(&self, worktree: &Path) -> Result<CommitInfo, GitError>;
    pub async fn commit(&self, worktree: &Path, owner: ProcessOwner, req: &CommitRequest, cancel: CancelToken) -> Result<String, GitError>;
    pub async fn push_preview(&self, worktree: &Path, remote: Option<&str>) -> Result<PushPreview, GitError>;
    pub async fn push(&self, worktree: &Path, owner: ProcessOwner, preview: &PushPreview, cancel: CancelToken) -> Result<(), GitError>;
    pub async fn merge_preview(&self, main_worktree: &Path, branch: &str, into: &str, mode: MergeMode) -> Result<MergePreview, GitError>;
    pub async fn merge(&self, main_worktree: &Path, owner: ProcessOwner, preview: &MergePreview, no_verify: bool, cancel: CancelToken) -> Result<String, GitError>;
}

pub struct Gh { /* program */ }
impl Gh {
    pub async fn status(&self) -> GhStatus;
    pub async fn create_pr(&self, worktree: &Path, owner: ProcessOwner, req: &PullRequestRequest, cancel: CancelToken) -> Result<String, GitError>;
}

#[derive(Debug, thiserror::Error)]
pub enum GitError {
    VersionTooOld { found: (u32, u32, u32) },
    NotARepository { path: PathBuf },
    NotMainWorktree { path: PathBuf },
    Invalid { message: String },          // a path, ref or name failed validation
    Precondition { message: String },     // the repository isn't in the required state
    Changed { field: &'static str },      // a preview no longer matches
    Conflict { paths: Vec<String>, cleaned: bool },
    Timeout { after: Duration, cleaned: bool },
    Cancelled { cleaned: bool },
    /// The push process ended without an answer; the remote may or may not have the commit.
    Unknown { message: String },
    Failed { code: Option<i32>, stderr_tail: String },  // ≤ GIT_STDERR_TAIL_BYTES
    Record(String),                       // ProcessRecorder failed; the process was killed
    Spawn(std::io::Error),
}
```

`cleaned` is true only when the post-failure check of §5.4 found the repository in its starting state.

### 2.5 `atrium-checks`

```rust
pub struct AtriumToml {
    pub checks: Vec<CheckDef>,             // file order; ≤ MAX_CHECKS_PER_ROOT
    pub policy: ChecksPolicy,
    pub runner: RunnerConfig,
    pub worktree: WorktreeConfig,
    pub git: GitConfig,
    pub notices: Vec<String>,              // known later-stage keys seen, "not used yet"
}
pub struct CheckDef { pub name: String, pub command: String, pub timeout: Duration }  // timeout default CHECK_DEFAULT_TIMEOUT
pub struct ChecksPolicy { pub run_after: RunAfter /* default Manual */, pub auto_fix_attempts: u32 /* default 0, 0..=10, unused in stage 1 */ }
pub enum RunAfter { Turn, Done, Manual }   // Done behaves as Manual in stage 1
pub struct RunnerConfig {
    pub concurrency: u32,                  // default 1, 1..=MAX_CHECK_CONCURRENCY
    pub fail_fast: bool,                   // default false
    pub prepare: Option<CheckDef>,         // name is always "prepare" (reserved for checks)
    pub env: Vec<(String, String)>,        // file order; values validated (§5.3)
}
pub struct WorktreeConfig { pub dir: Option<String>, pub branch_prefix: String /* default "atrium/" */, pub base: Option<String> }
pub struct GitConfig { pub merge: MergeMode /* default NoFf */ }
pub struct ConfigError { pub line: Option<u32>, pub message: String }  // message ≤ 256 bytes; at most MAX_CONFIG_ERRORS

pub fn parse(text: &str) -> Result<AtriumToml, Vec<ConfigError>>;
pub fn sha256_hex(bytes: &[u8]) -> String;

/// What a run executes: the trusted bytes, parsed, frozen at enqueue (§5.3).
pub struct RunConfig { pub sha256: String, pub checks: Vec<CheckDef>, pub prepare: Option<CheckDef>, pub fail_fast: bool, pub env: Vec<(String, String)> }
pub struct RunRequest {
    pub run_id: CheckRunId,
    pub workspace_id: WorkspaceId,
    pub worktree_id: WorktreeId,
    pub worktree_path: PathBuf,
    pub root_path: PathBuf,
    pub trigger: CheckTrigger,
    pub selected: Vec<String>,             // non-empty, config order, every name in config.checks
    pub complete: bool,                    // selected == every configured check
    pub config: RunConfig,
}
pub enum RunError { QueueFull }
pub struct SlotConfig { pub workspace_id: WorkspaceId, pub concurrency: u32, pub shared_root: PathBuf }

pub struct Runner { /* one per daemon; one FIFO queue and slot set per workspace */ }
impl Runner {
    pub fn new(sink: Arc<dyn RunSink>, recorder: Arc<dyn ProcessRecorder>) -> Self;
    pub fn configure(&self, slots: SlotConfig);           // takes effect for runs that start later
    pub fn enqueue(&self, req: RunRequest) -> Result<CheckRunSummary, RunError>;
    pub fn cancel(&self, run: &CheckRunId) -> bool;
    pub fn is_blocked(&self, worktree: &WorktreeId) -> bool;  // a run queued or running there
    pub fn shutdown(&self, grace: Duration) -> BoxFuture<'_, ()>;
}
pub trait RunSink: Send + Sync {
    fn updated(&self, run: &CheckRunSummary);             // every state or per-check status change
    fn output(&self, run: &CheckRunId, position: u32, bytes: &[u8]);
    fn fingerprint(&self, worktree: &Path) -> BoxFuture<'_, Result<String, String>>;
    /// Called before a run starts; false holds it (trust revoked, cleanup unverified, store read-only).
    fn may_start(&self, run: &CheckRunId, worktree: &WorktreeId, config_sha256: &str) -> BoxFuture<'_, Result<(), String>>;
}
```

### 2.6 `atrium-host::pty`

```rust
pub struct PtySpec { pub program: PathBuf, pub args: Vec<OsString>, pub cwd: PathBuf, pub env: Vec<(OsString, OsString)>, pub cols: u16, pub rows: u16 }
pub struct Pty { pub identity: ProcessIdentity /* the shell: session and group leader */ }
pub struct PtyReader;  // AsyncRead; the caller must drain it (the daemon's terminal task does, §5.5)
pub struct PtyWriter;  // AsyncWrite
impl Pty {
    pub fn spawn(spec: PtySpec) -> std::io::Result<(Pty, PtyReader, PtyWriter)>;  // new session, PTY as controlling terminal, fds ≥ 3 closed
    pub fn resize(&self, cols: u16, rows: u16) -> std::io::Result<()>;
    /// The process groups whose session id is the shell's (platform enumeration).
    pub fn session_groups(&self) -> std::io::Result<Vec<i32>>;
    /// SIGHUP to every group of the session, wait `grace`, SIGKILL them, reap the shell,
    /// enumerate again: Verified only if no process of the session is left.
    pub fn hangup(&self, grace: Duration) -> BoxFuture<'_, Cleanup>;
    pub fn wait(&self) -> BoxFuture<'_, Option<i32>>;
}
```

### 2.7 `atrium-core`

`Store` gains `fn workspaces(&self) -> Arc<dyn WorkspaceStore>` (the same pattern as `requests()`). Every method goes through the single writer (`m1.md` §7) unless it says read.

```rust
pub trait WorkspaceStore: Send + Sync {
    // Workspaces and roots
    fn create_workspace(&self, new: NewWorkspace) -> BoxFuture<'_, StoreResult<WorkspaceSummary>>;   // roots validated by the daemon first
    fn update_workspace(&self, id: &WorkspaceId, name: Option<String>, settings: Option<WorkspaceSettings>) -> BoxFuture<'_, StoreResult<WorkspaceSummary>>;
    fn add_root(&self, id: &WorkspaceId, root: NewRoot) -> BoxFuture<'_, StoreResult<WorkspaceSummary>>;
    fn remove_root(&self, id: &WorkspaceId, root: &RootId) -> BoxFuture<'_, StoreResult<()>>;          // archives its threads in the same transaction
    fn remove_workspace(&self, id: &WorkspaceId) -> BoxFuture<'_, StoreResult<()>>;                    // same
    fn set_trusted(&self, root: &RootId, sha256: Option<&str>) -> BoxFuture<'_, StoreResult<()>>;
    fn workspaces(&self) -> BoxFuture<'_, StoreResult<Vec<WorkspaceRecord>>>;                          // read
    // Worktrees
    fn insert_worktree(&self, wt: NewWorktree) -> BoxFuture<'_, StoreResult<WorktreeRecord>>;          // fails on a live path collision
    fn set_worktree(&self, id: &WorktreeId, state: WorktreeState, op: Option<WorktreeOp>, branch: Option<Option<String>>) -> BoxFuture<'_, StoreResult<()>>;
    fn mark_worktree_removed(&self, id: &WorktreeId) -> BoxFuture<'_, StoreResult<Vec<PathBuf>>>;     // archives its threads, deletes its runs; returns log dirs to unlink
    fn worktrees(&self) -> BoxFuture<'_, StoreResult<Vec<WorktreeRecord>>>;                            // read, live only
    // Check runs
    fn insert_run(&self, run: &RunRecord) -> BoxFuture<'_, StoreResult<()>>;
    fn update_run(&self, run: &CheckRunSummary, cleanup: Option<Cleanup>) -> BoxFuture<'_, StoreResult<()>>;
    /// Finishes a run and applies §5.3's inbox rule to its thread in one transaction; then prunes
    /// runs past CHECK_RUNS_KEPT_PER_WORKTREE. Returns the pruned runs' log dirs to unlink.
    fn finish_run(&self, run: &CheckRunSummary, cleanup: Option<Cleanup>) -> BoxFuture<'_, StoreResult<Vec<PathBuf>>>;
    fn runs(&self, worktree: &WorktreeId, limit: u32) -> BoxFuture<'_, StoreResult<Vec<CheckRunSummary>>>; // read, newest first
    fn open_runs(&self) -> BoxFuture<'_, StoreResult<Vec<RunRecord>>>;                                 // read: queued + running
    fn run_ids(&self) -> BoxFuture<'_, StoreResult<HashSet<CheckRunId>>>;                              // read, for the orphan-log sweep
    // Git operations
    fn insert_git_op(&self, op: &GitOpSummary) -> BoxFuture<'_, StoreResult<()>>;
    fn update_git_op(&self, op: &GitOpSummary) -> BoxFuture<'_, StoreResult<()>>;
    fn open_git_ops(&self) -> BoxFuture<'_, StoreResult<Vec<GitOpSummary>>>;                          // read
    // Terminals
    fn insert_terminal(&self, t: &TerminalRecord) -> BoxFuture<'_, StoreResult<()>>;
    fn end_terminal(&self, id: &TerminalId, end: TerminalEnd, code: Option<i32>) -> BoxFuture<'_, StoreResult<()>>; // prunes exited past TERMINALS_EXITED_KEPT
    fn terminals(&self) -> BoxFuture<'_, StoreResult<Vec<TerminalRecord>>>;                            // read
    // Processes (every non-provider process, §5.6)
    fn record_process(&self, owner: &ProcessOwner, identity: &ProcessIdentity) -> BoxFuture<'_, StoreResult<ProcessId>>;
    fn clear_process(&self, id: ProcessId) -> BoxFuture<'_, StoreResult<()>>;
    fn processes(&self) -> BoxFuture<'_, StoreResult<Vec<(ProcessId, ProcessOwner, ProcessIdentity)>>>; // read
    // Cleanup that couldn't be verified (§5.6)
    fn set_unverified(&self, worktree: &WorktreeId, message: Option<String>) -> BoxFuture<'_, StoreResult<()>>;
}
```

The record types (`NewWorkspace`, `NewRoot`, `WorkspaceRecord`, `NewWorktree`, `WorktreeRecord`, `WorktreeOp`, `RunRecord`, `TerminalRecord`, `ProcessId`) are plain structs over §4's columns, listed in `lib.rs` at freeze. `ProcessId`, `ProcessOwner` and `ProcessRecorder` live in `atrium_host::supervise` (§2.1), so the core, `atrium-git` and `atrium-checks` share them without depending on each other. `Signal` and `attention::next_state` don't change: stage 1 adds no thread states.

## 3. Protocol (`atrium-protocol`)

`PROTOCOL_VERSION` = **3**: app and daemon of different versions meet as `Incompatible`, and `m1.md` §10's replacement applies. Every enum with data uses `#[serde(tag = "type", rename_all = "snake_case")]`, as in M1.

**Ids.** All are `#[serde(transparent)]` strings: a prefix followed by 16 lowercase hex digits from a CSPRNG.

| Type | Prefix |
|---|---|
| `WorkspaceId` | `ws_` |
| `RootId` | `rt_` |
| `WorktreeId` | `wt_` |
| `CheckRunId` | `run_` |
| `TerminalId` | `term_` |
| `GitOpId` | `op_` |

### 3.1 Workspaces (`workspace.rs`)

```rust
pub struct WorkspaceSummary {
    pub workspace_id: WorkspaceId,
    pub name: String,                     // 1..=MAX_NAME_CHARS
    pub roots: Vec<RootSummary>,          // 1..=MAX_ROOTS_PER_WORKSPACE
    pub settings: WorkspaceSettings,
    pub created_at_ms: u64,
    pub updated_at_ms: u64,
}
pub struct RootSummary {
    pub root_id: RootId,
    pub path: String,                     // canonical, ≤ MAX_PATH_BYTES
    pub config: ConfigState,
    pub cloud_synced: bool,               // warning only (§5.1)
    /// Filter or diff programs configured (§5.4): automatic refresh is off for this root.
    pub manual_refresh: bool,
    pub omitted_worktrees: u32,           // discovered worktrees past MAX_WORKTREES_PER_ROOT
}
pub enum ConfigState {
    Missing,
    TooLarge { bytes: u64 },
    Present {
        sha256: String,
        trusted: bool,                     // these exact bytes were trusted (§6.3)
        errors: Vec<ConfigError>,          // ≤ MAX_CONFIG_ERRORS
        checks: Vec<String>,               // names, config order
        run_after: RunAfter,
        notices: Vec<String>,              // ≤ MAX_CONFIG_ERRORS
    },
}
pub struct WorkspaceSettings {
    /// Careful, Normal or Trusted; Home and FullAccess are refused (`Invalid`). Default Normal. [D-013]
    pub default_preset: Preset,
    /// Automatic runs after turns (§6.3). Default false. [D-013]
    pub auto_checks: bool,
    /// This machine's override of [checks.runner] concurrency, 1..=MAX_CHECK_CONCURRENCY.
    pub runner_concurrency: Option<u32>,
    pub notify_checks_failed: bool,       // default true
}

pub struct WorktreeSummary {
    pub worktree_id: WorktreeId,
    pub workspace_id: WorkspaceId,
    pub root_id: RootId,
    pub path: String,                     // ≤ MAX_PATH_BYTES
    pub kind: WorktreeKind,
    pub branch: Option<String>,           // None: detached or unborn
    pub head: Option<String>,             // None: unborn
    pub base: Option<BaseRef>,            // Owned worktrees only
    pub state: WorktreeState,
    pub git: Option<GitSummary>,
    pub checks: Option<ChecksSummary>,
    pub threads: Vec<ThreadId>,           // listed threads here, ≤ MAX_THREADS_LISTED_PER_WORKTREE (newest)
    pub updated_at_ms: u64,
}
pub enum WorktreeKind { Main, Owned, Discovered }
pub struct BaseRef { pub name: String, pub commit: String }
pub enum WorktreeState {
    Creating,
    Ready,
    Missing,                              // folder or registration gone
    Removing,
    Failed { message: String },
    /// git left a lock file after an interrupted operation (§5.6). Writes are refused until it's gone.
    Locked { lock_path: String },
    /// A process Atrium started here couldn't be verified as stopped (§5.6). New runs, git writes
    /// and terminals are refused until the user acknowledges.
    CleanupUnverified { message: String },
}
```

### 3.2 Git (`git.rs`)

```rust
pub struct GitSummary {
    pub changed_files: u32, pub additions: u32, pub deletions: u32,
    pub untracked: u32, pub conflicted: u32,
    pub ahead_of_base: Option<u32>,       // Owned only: commits on HEAD not on base.commit
    pub upstream: Option<UpstreamStatus>, // from local remote-tracking refs; never fetches
    pub operation: Option<GitOperation>,
    pub tree: Option<String>,             // tree_fingerprint at this refresh; None if it failed
    pub computed_at_ms: u64,
}
pub struct UpstreamStatus { pub name: String, pub ahead: u32, pub behind: u32 }
pub enum GitOperation { Merge, Rebase, CherryPick, Revert, Bisect }

pub enum DiffScope {
    /// Owned worktrees only: working tree against merge-base(HEAD, base.commit).
    SinceBase,
    /// Working tree against HEAD (against the empty tree when HEAD is unborn).
    Uncommitted,
}
pub enum DiffContext { Lines { n: u32 /* ≤ 100 */ }, Full }
/// Lossless file identity: lowercase hex of the path's bytes relative to the worktree.
#[serde(transparent)] pub struct FileId(pub String);
pub struct DiffSummary {
    pub scope: DiffScope,
    pub from_commit: Option<String>,      // None: the empty tree
    pub files: Vec<DiffFile>,             // sorted by path bytes
    pub omitted_files: u32,               // past MAX_DIFF_FILES or the response cap
    pub additions: u32, pub deletions: u32,
}
pub struct DiffFile {
    pub id: FileId,
    pub path: String,                     // display only, lossy UTF-8
    pub old_id: Option<FileId>, pub old_path: Option<String>,   // renames
    pub status: FileStatus,               // Added | Modified | Deleted | Renamed | TypeChanged | Untracked | Conflicted
    pub additions: u32, pub deletions: u32,
    pub binary: bool,                     // also true for a non-UTF-8 path or content
    pub too_large: bool,
    pub symlink: bool,
}
pub struct FileDiff {
    pub id: FileId,
    pub hunks: Vec<Hunk>,                 // empty for binary, too_large or Conflicted files
    pub truncated: bool,                  // cut at MAX_FILE_DIFF_BYTES or the response cap
    pub truncated_lines: u32,             // lines cut at MAX_DIFF_LINE_BYTES
}
pub struct Hunk { pub old_start: u32, pub old_lines: u32, pub new_start: u32, pub new_lines: u32, pub header: String, pub lines: Vec<DiffLine> }
pub struct DiffLine { pub kind: LineKind, pub old_no: Option<u32>, pub new_no: Option<u32>, pub text: String }
pub enum LineKind { Context, Added, Removed, NoNewlineMarker }

pub struct CommitInfo {
    pub author: String,                   // "Name <email>" from git config, or "" if unset
    pub hooks: Vec<String>,               // active hooks that `git commit` would run
    pub head: Option<String>, pub branch: Option<String>,
    pub merge_in_progress: bool,
    pub gh: GhStatus,
}
pub enum GhStatus { NotInstalled, NotAuthenticated, Ready }

pub struct CommitRequest {
    pub files: Vec<FileId>,               // 1..=MAX_COMMIT_FILES; a rename needs both ids
    pub message: String,                  // 1..=MAX_COMMIT_MESSAGE_BYTES, not only whitespace
    pub no_verify: bool,
    pub expected_head: Option<String>,    // None only when HEAD is unborn
}
pub struct PushPreview {
    pub branch: String,                   // the worktree's current branch
    pub commit: String,                   // exactly what is pushed
    pub remote: String,                   // a configured remote's name
    pub remote_url: String,               // its push URL, userinfo removed
    pub dest_ref: String,                 // always "refs/heads/<branch>"
    pub remote_tip: Option<String>,       // the local remote-tracking ref, may be out of date
    pub commits: Option<u32>,             // commits not on remote_tip (None when unknown)
    pub set_upstream: bool,               // true when the branch has no upstream yet
}
pub enum MergeMode { NoFf, FfOnly }
pub struct MergePreview {
    pub branch: String, pub branch_commit: String,
    pub into: String, pub into_commit: String,
    pub main_path: String,
    pub mode: MergeMode,
    pub hooks: Vec<String>,               // active hooks git merge would run
    pub blockers: Vec<String>,            // empty iff the merge may run (§5.4)
}
pub struct PullRequestRequest { pub base: String, pub title: String, pub body: String, pub draft: bool }

pub enum GitOpKind { Commit, Push, Merge, PullRequest }
pub struct GitOpSummary {
    pub op_id: GitOpId,
    pub worktree_id: WorktreeId,
    pub kind: GitOpKind,
    pub state: GitOpState,
    pub started_at_ms: u64,
    pub finished_at_ms: Option<u64>,
}
pub enum GitOpState { Running, Finished { outcome: GitOpOutcome } }
pub enum GitOpOutcome {
    Committed { commit: String },
    Pushed { commit: String, remote: String, dest_ref: String },
    Merged { commit: String },
    PullRequest { url: String },
    /// Nothing was done. `cleaned` as in §2.4.
    Refused { code: GitRefusal, message: String },
    Conflict { paths: Vec<String>, cleaned: bool },
    Failed { message: String, cleaned: bool },   // stderr tail included, ≤ GIT_STDERR_TAIL_BYTES
    Cancelled { cleaned: bool },
    TimedOut { cleaned: bool },
    /// Push only: the process ended without a definite answer. The remote may have the commit.
    Unknown { message: String },
    /// The daemon stopped or crashed while it ran (§5.6).
    Interrupted { cleaned: bool },
}
pub enum GitRefusal { Changed, Precondition, Invalid, Busy }
```

`GitError` → wire, applied by M2S1-07a:

| `GitError` | When the command is validated (synchronous response) | When an operation finishes (`GitOpOutcome`) |
|---|---|---|
| `Invalid` | `ErrorCode::Invalid` | `Refused { Invalid }` |
| `VersionTooOld`, `NotARepository`, `NotMainWorktree` | `ErrorCode::Invalid` | — |
| `Precondition` | `ErrorCode::Precondition` | `Refused { Precondition }` |
| `Changed` | `ErrorCode::Precondition` | `Refused { Changed }` |
| `Conflict` | — | `Conflict` |
| `Timeout` | `ErrorCode::GitFailed` | `TimedOut` |
| `Cancelled` | — | `Cancelled` |
| `Unknown` | — | `Unknown` |
| `Failed`, `Record`, `Spawn` | `ErrorCode::GitFailed` | `Failed` |

### 3.3 Checks (`checks.rs`)

```rust
pub enum CheckTrigger { Manual, AfterTurn { thread_id: ThreadId, incarnation: u32, turn: u32 } }
pub enum CheckRunState { Queued, Running { position: u32 }, Finished { outcome: RunOutcome } }
pub enum RunOutcome {
    Passed, Failed, Cancelled,
    Superseded { by: CheckRunId },        // a queued AfterTurn run replaced by a newer one (§5.3)
    Interrupted,                          // the daemon stopped or crashed
    Error { message: String },            // couldn't start (§5.3)
}
pub struct CheckRunSummary {
    pub run_id: CheckRunId,
    pub workspace_id: WorkspaceId,
    pub worktree_id: WorktreeId,
    pub thread_id: Option<ThreadId>,
    pub trigger: CheckTrigger,
    pub state: CheckRunState,
    pub results: Vec<CheckResult>,        // "prepare" first when configured, then the selection
    pub complete: bool,                   // the selection was every configured check
    pub config_sha256: String,
    pub slot: Option<u32>,                // the shared folder slot used (§5.3)
    pub tree_before: Option<String>, pub tree_after: Option<String>,
    pub cleanup: Option<Cleanup>,         // Unverified when a process couldn't be verified stopped
    pub queued_at_ms: u64, pub started_at_ms: Option<u64>, pub finished_at_ms: Option<u64>,
}
pub struct CheckResult {
    pub name: String, pub command: String,
    pub status: CheckStatus,
    pub duration_ms: Option<u64>,
    pub output_bytes: u64, pub dropped_bytes: u64,
    pub log_error: bool,                  // the log couldn't be written (disk); output past it dropped
}
pub enum CheckStatus { Pending, Running, Passed, Failed { exit_code: Option<i32>, signal: Option<i32> }, TimedOut, Cancelled, Skipped, Error { message: String } }
pub struct ChecksSummary {
    pub run_id: CheckRunId,
    pub outcome: Option<RunOutcome>,      // None while queued or running
    pub complete: bool,
    /// The worktree's files differed between the start and the end of the run.
    pub changed_during_run: bool,
    /// Passed, complete, not changed during the run, its config is still the trusted one,
    /// and its tree_after equals the worktree's latest GitSummary.tree (§5.3).
    pub current: bool,
}
```

### 3.4 Terminals (`terminal.rs`)

```rust
pub struct TerminalSummary {
    pub terminal_id: TerminalId,
    pub worktree_id: WorktreeId,
    pub thread_id: Option<ThreadId>,
    pub state: TerminalState,
    pub created_at_ms: u64,
}
pub enum TerminalState { Running, Exited { code: Option<i32>, end: TerminalEnd } }
pub enum TerminalEnd { ShellExited, Closed { cleanup: Cleanup }, WorktreeRemoved { cleanup: Cleanup }, DaemonStopped { cleanup: Cleanup }, DaemonRestarted { cleanup: Cleanup } }
pub enum StreamEnd { Detached, TerminalExited, OutputEnded, Lagged, Replaced, Error { message: String } }
```

Titles and sizes are transient: the client keeps them.

### 3.5 Threads (`thread.rs`)

```rust
pub enum Location {
    Home,
    Worktree { workspace_id: WorkspaceId, worktree_id: WorktreeId },
}
pub enum InboxReason {
    // Declaration order is the ranking.
    StorageFull, Approval, Question, Failed, CleanupUnverified,
    ChecksFailed,   // new: below CleanupUnverified, so M1's precedence holds
    Reply,
}
pub struct ThreadSummary {
    // … M1 fields unchanged …
    /// Set by §5.3's inbox rule; cleared by TurnStarted, a newer finished run of its worktree, or MarkRead.
    pub checks_failed: Option<CheckRunId>,
}
```

`ThreadState` is unchanged.

### 3.6 Policy (`policy.rs`)

```rust
pub enum RuleScope { Thread { thread_id: ThreadId }, Home, Workspace { workspace_id: WorkspaceId }, Global }
pub enum RememberScope { Thread, Home, Workspace, Global }
```

**Which "always…" scope is offered.**
- Home threads: `Home` (and Thread, Global, as in M1).
- Workspace threads: `Workspace` (and Thread, Global).
- Any other combination is `Invalid`.

**Precedence** (rev 4 §1, step 3): thread first, then the workspace or Home scope (a thread is never in both), then global.

### 3.7 Wire (`wire.rs`)

**Stream frames.**
- `FrameKind::Stream` payload is `[stream_id: u32 BE][bytes]`, at most `STREAM_FRAME_BYTES` of bytes in either direction.
- The daemon numbers streams per connection from 1 and never reuses a number. It announces each one in a command response.
- Once the daemon has sent `StreamClosed { stream_id }`, it sends no more frames on that stream: frames still queued are discarded.
- A client may write only to a **terminal** stream it attached.
  - A frame for a closed or unknown stream is dropped silently (a close can race with input).
  - A frame on a check-output stream, or one over the size limit, closes the connection.

**Terminal input.**
- Each terminal has an input queue of at most `TERMINAL_INPUT_QUEUE_BYTES`.
- When the shell stops reading and the queue is full, the daemon drops further input frames and sends `StreamInputDropped { stream_id, bytes }`.
- Input is never dropped silently. It isn't promised to be kept.

**Lanes.**
- The writer has three lanes: control, streams and events.
- Control goes first. Streams and events alternate **frame by frame** whenever both have data. A frame that has started is always finished, so the worst-case extra latency for a stream frame is one event frame (at most `MAX_FRAME_LEN`).
- Coalescing: `WorktreeUpdated`, `CheckRunUpdated` and `GitOpUpdated` keep at most one pending message per id in the control queue (the latest replaces it). `CheckRunUpdated` is sent on run state changes and per-check status changes only, never for output progress.
- Each stream's queue holds at most `MAX_STREAM_QUEUE_BYTES` per connection. On overflow, the daemon **closes** the stream with `StreamClosed { reason: Lagged }` and drops its queued bytes; the client reattaches and gets a new stream id (§5.5).

**Every response from a new command is built under `MAX_RESPONSE_BYTES`.** List items past the cap are counted in the response's `omitted` field, not sent. A test fills every limit at once and checks that each response fits.

**New `ClientMessage`:**
```rust
/// Answered with Response { Ok { "workspaces": [WorkspaceSummary], "worktrees": [WorktreeSummary],
/// "terminals": [TerminalSummary], "git_ops": [GitOpSummary /* running + the last per worktree */] } }
/// (≤ MAX_SNAPSHOT_BYTES with every limit filled), then the messages below on the control lane.
SubscribeWorkspaces { request_id: u64 },
```

**`DaemonCommand`.**
- `StartThread` gains `#[serde(default)] location: LocationRequest`; an absent field means `Home`, so M1's shape still parses.
- Every new command needs `Authority::HumanControl`.
- Every command answers within the bridge's existing 10 s command deadline. Long git writes return an operation id, and their outcome arrives as `GitOpUpdated`.

```rust
pub enum LocationRequest {
    #[default] Home,
    Existing { worktree_id: WorktreeId },
    NewWorktree { workspace_id: WorkspaceId, root_id: RootId, name: String, base: Option<String> },
}
// StartThread also takes `preset`: for workspace threads Careful | Normal | Trusted | FullAccess (Home is Invalid).

AddWorkspace { name: Option<String>, roots: Vec<String> },             // Value: WorkspaceSummary
UpdateWorkspace { workspace_id: WorkspaceId, name: Option<String>, settings: Option<WorkspaceSettings> }, // Value: WorkspaceSummary
AddRoot { workspace_id: WorkspaceId, path: String },                   // Value: WorkspaceSummary
RemoveRoot { workspace_id: WorkspaceId, root_id: RootId },
RemoveWorkspace { workspace_id: WorkspaceId },
GetConfig { workspace_id: WorkspaceId, root_id: RootId },              // Value: {"text": String|null, "state": ConfigState}
TrustConfig { workspace_id: WorkspaceId, root_id: RootId, sha256: String }, // Value: ConfigState
RefreshWorktree { worktree_id: WorktreeId },                           // discovery for its root + status now (also for manual_refresh roots)
AcknowledgeCleanup { worktree_id: WorktreeId },                        // CleanupUnverified → Ready

CreateWorktree { workspace_id: WorkspaceId, root_id: RootId, name: String, base: Option<String> }, // Value: WorktreeSummary (Creating)
RemoveWorktree { worktree_id: WorktreeId, discard_changes: bool, branch: BranchDeletion },

GetDiff { worktree_id: WorktreeId, scope: DiffScope },                // Value: DiffSummary
GetFileDiff { worktree_id: WorktreeId, scope: DiffScope, file: FileId, context: DiffContext }, // Value: FileDiff
GetCommitInfo { worktree_id: WorktreeId },                             // Value: CommitInfo
Commit { worktree_id: WorktreeId, request: CommitRequest },           // Value: GitOpSummary
PreparePush { worktree_id: WorktreeId, remote: Option<String> },      // Value: PushPreview
Push { worktree_id: WorktreeId, preview: PushPreview },               // Value: GitOpSummary
CreatePullRequest { worktree_id: WorktreeId, request: PullRequestRequest }, // Value: GitOpSummary
PrepareMerge { worktree_id: WorktreeId, into: String, mode: MergeMode }, // Value: MergePreview
Merge { worktree_id: WorktreeId, preview: MergePreview, no_verify: bool }, // Value: GitOpSummary
CancelGitOperation { op_id: GitOpId },

RunChecks { worktree_id: WorktreeId, checks: Option<Vec<String>>, thread_id: Option<ThreadId> }, // Value: CheckRunSummary
CancelCheckRun { run_id: CheckRunId },
ListCheckRuns { worktree_id: WorktreeId, limit: u32 },                 // ≤ CHECK_RUNS_KEPT_PER_WORKTREE; Value: Vec<CheckRunSummary>
OpenCheckOutput { run_id: CheckRunId, position: u32, follow: bool },  // Value: {"stream_id": u32}

OpenTerminal { worktree_id: WorktreeId, thread_id: Option<ThreadId>, cols: u16, rows: u16 }, // Value: TerminalSummary
AttachTerminal { terminal_id: TerminalId, cols: u16, rows: u16 },     // Value: {"stream_id": u32}
ResizeTerminal { terminal_id: TerminalId, cols: u16, rows: u16 },
DetachStream { stream_id: u32 },
CloseTerminal { terminal_id: TerminalId },
```

**New `ServerMessage`s (control lane):**
- `WorkspaceUpdated`, `WorkspaceRemoved`;
- `WorktreeUpdated`, `WorktreeRemoved`;
- `CheckRunUpdated { run }`, `GitOpUpdated { op }`, `TerminalUpdated`;
- `StreamClosed { stream_id, reason: StreamEnd }`, `StreamInputDropped { stream_id, bytes }`.

**New `ErrorCode`s:**
- `UnknownTarget`;
- `Precondition` (the message says which one);
- `GitFailed`, `Untrusted`, `LimitReached`;
- `Busy` (another git write is running on this root).

**An unknown outcome.**
- A command whose connection drops before its response stays unknown to the client (`m1.md` §6.2). The client re-reads state before asking the user to send it again; it never retries automatically.
- An operation that has started keeps running in the daemon. The `SubscribeWorkspaces` snapshot after a reconnect shows its state.

### 3.8 What the protocol doesn't carry

These are removed by design:
- a branch list;
- commit history;
- the shared folder's path or size;
- a terminal's child processes;
- PR URLs after the operation's outcome;
- focus on a worktree (the app sends `RefreshWorktree` when a worktree view gains focus).

### 3.9 Limits (`limits.rs`, section "Workspaces")

| Constant | Value | Past it |
|---|---|---|
| `MAX_WORKSPACES` | 32 | `LimitReached` |
| `MAX_ROOTS_PER_WORKSPACE` | 4 | `LimitReached` |
| `MAX_WORKTREES_PER_ROOT` | 128 (owned + discovered; discovered past it are counted in `omitted_worktrees`) | `LimitReached` for new owned ones |
| `MAX_THREADS_LISTED_PER_WORKTREE` | 16 | newest kept |
| `MAX_PATH_BYTES` | 1,024 | `Invalid` at add or create |
| `MAX_NAME_CHARS` / `WORKTREE_SLUG_MAX` | 80 / 40 | `Invalid` |
| `MAX_RESPONSE_BYTES` / `MAX_SNAPSHOT_BYTES` | 8 MiB / 8 MiB | items omitted and counted |
| `ATRIUM_TOML_MAX_BYTES` | 256 KiB | `ConfigState::TooLarge` |
| `MAX_CHECKS_PER_ROOT` / `MAX_CONFIG_ERRORS` | 32 / 20 | config error / cut |
| `MAX_CHECK_COMMAND_BYTES` | 8 KiB | config error |
| `CHECK_DEFAULT_TIMEOUT` / `CHECK_MAX_TIMEOUT` | 30 min / 6 h | `TimedOut` |
| `CHECK_KILL_GRACE` | 5 s | SIGKILL |
| `MAX_CHECK_OUTPUT_BYTES` | 8 MiB per check: the first 1 MiB and the last 7 MiB | `dropped_bytes` |
| `MAX_CHECK_CONCURRENCY` | 4 | `Invalid` |
| `MAX_QUEUED_RUNS_PER_WORKSPACE` | 32 | `LimitReached` |
| `CHECK_RUNS_KEPT_PER_WORKTREE` | 20 | oldest pruned |
| `GIT_READ_TIMEOUT` | 8 s (inside the bridge's 10 s command deadline) | `Timeout` → `GitFailed` |
| `GIT_OPS_KEPT_PER_WORKTREE` | 20 finished operations | oldest pruned |
| `GIT_WORKTREE_TIMEOUT` | 5 min | `Timeout`, recovery as §5.2 |
| `GIT_COMMIT_TIMEOUT` / `GIT_PUSH_TIMEOUT` / `GIT_MERGE_TIMEOUT` / `GH_TIMEOUT` | 10 min / 5 min / 5 min / 2 min | `TimedOut` |
| `GIT_STDERR_TAIL_BYTES` | 16 KiB | head cut |
| `MAX_GIT_OUTPUT_BYTES` | 64 MiB read per git command | the result is marked `truncated`/`omitted`; the process is killed |
| `MAX_DIFF_FILES` | 2,000 | `omitted_files` |
| `MAX_FILE_DIFF_BYTES` | 4 MiB per side | `too_large` |
| `MAX_DIFF_LINE_BYTES` | 16 KiB | `truncated_lines` |
| `MAX_COMMIT_MESSAGE_BYTES` / `MAX_COMMIT_FILES` | 64 KiB / 2,000 | `Invalid` |
| `STATUS_DEBOUNCE` | 300 ms per worktree | — |
| `MAX_TERMINALS` / `MAX_TERMINALS_PER_WORKTREE` / `TERMINALS_EXITED_KEPT` | 32 / 8 / 32 | `LimitReached` / oldest exited pruned |
| `TERMINAL_RING_BYTES` | 2 MiB | oldest dropped |
| `TERMINAL_INPUT_QUEUE_BYTES` | 256 KiB | `StreamInputDropped` |
| `TERMINAL_HANGUP_GRACE` | 2 s | SIGKILL |
| `TERMINAL_COLS` / `TERMINAL_ROWS` | 2..=1000 / 1..=500 | `Invalid` |
| `MAX_STREAMS_PER_CONNECTION` | 64 | `LimitReached` |
| `STREAM_FRAME_BYTES` | 64 KiB | client: the connection is closed |
| `MAX_STREAM_QUEUE_BYTES` | 4 MiB per stream | `StreamClosed { Lagged }` |

Values PLAN §4 doesn't give are proposals. A change after the freeze is a CR.

## 4. Store schema (`0002_workspaces.sql`)

A new migration, run in one transaction and recorded in `schema_migrations` (`m1.md` §7). A failure rolls it back and the daemon refuses to start.

```sql
CREATE TABLE workspaces (
    workspace_id TEXT PRIMARY KEY, name TEXT NOT NULL,
    settings TEXT NOT NULL,                       -- WorkspaceSettings (JSON)
    removed INTEGER NOT NULL DEFAULT 0, created_ms INTEGER NOT NULL, updated_ms INTEGER NOT NULL
);
CREATE TABLE roots (
    root_id TEXT PRIMARY KEY, workspace_id TEXT NOT NULL REFERENCES workspaces(workspace_id),
    position INTEGER NOT NULL, path TEXT NOT NULL, common_dir TEXT NOT NULL,
    trusted_sha256 TEXT, trusted_ms INTEGER,
    removed INTEGER NOT NULL DEFAULT 0
);
CREATE UNIQUE INDEX roots_live_path ON roots (path) WHERE removed = 0;
CREATE TABLE worktrees (
    worktree_id TEXT PRIMARY KEY, root_id TEXT NOT NULL REFERENCES roots(root_id),
    path TEXT NOT NULL, kind TEXT NOT NULL,       -- 'main' | 'owned' | 'discovered'
    branch TEXT, base_name TEXT, base_commit TEXT,
    state TEXT NOT NULL,                          -- WorktreeState (JSON)
    op TEXT,                                      -- WorktreeOp (JSON): the intent of a create/remove in flight
    created_ms INTEGER NOT NULL, updated_ms INTEGER NOT NULL, removed_ms INTEGER
);
CREATE UNIQUE INDEX worktrees_live_path ON worktrees (path) WHERE removed_ms IS NULL;

ALTER TABLE threads ADD COLUMN worktree_id TEXT REFERENCES worktrees(worktree_id);
ALTER TABLE threads ADD COLUMN checks_failed_run TEXT;
CREATE INDEX threads_by_worktree ON threads (worktree_id) WHERE worktree_id IS NOT NULL;

CREATE TABLE check_runs (
    run_id TEXT PRIMARY KEY, workspace_id TEXT NOT NULL,
    worktree_id TEXT NOT NULL REFERENCES worktrees(worktree_id), thread_id TEXT,
    trigger TEXT NOT NULL,                        -- CheckTrigger (JSON)
    state TEXT NOT NULL,                          -- 'queued' | 'running' | 'finished'
    outcome TEXT,                                 -- RunOutcome (JSON)
    config TEXT NOT NULL,                         -- RunConfig (JSON): what this run executes
    config_sha256 TEXT NOT NULL, selected TEXT NOT NULL, complete INTEGER NOT NULL,
    slot INTEGER, tree_before TEXT, tree_after TEXT, cleanup TEXT,
    queued_ms INTEGER NOT NULL, started_ms INTEGER, finished_ms INTEGER
);
CREATE INDEX check_runs_by_worktree ON check_runs (worktree_id, queued_ms);
CREATE INDEX check_runs_open ON check_runs (state) WHERE state != 'finished';
CREATE TABLE check_results (
    run_id TEXT NOT NULL REFERENCES check_runs(run_id) ON DELETE CASCADE, position INTEGER NOT NULL,
    name TEXT NOT NULL, command TEXT NOT NULL, status TEXT NOT NULL,
    started_ms INTEGER, finished_ms INTEGER,
    output_bytes INTEGER NOT NULL DEFAULT 0, dropped_bytes INTEGER NOT NULL DEFAULT 0,
    log_error INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (run_id, position)
);
CREATE TABLE git_ops (
    op_id TEXT PRIMARY KEY, worktree_id TEXT NOT NULL REFERENCES worktrees(worktree_id),
    summary TEXT NOT NULL,                        -- GitOpSummary (JSON)
    running INTEGER NOT NULL
);
CREATE TABLE terminals (
    terminal_id TEXT PRIMARY KEY, worktree_id TEXT NOT NULL REFERENCES worktrees(worktree_id),
    thread_id TEXT, state TEXT NOT NULL,          -- TerminalState (JSON)
    created_ms INTEGER NOT NULL, ended_ms INTEGER
);
CREATE TABLE processes (
    process_id INTEGER PRIMARY KEY,               -- one row per process, never reused
    owner TEXT NOT NULL,                          -- ProcessOwner (JSON)
    identity TEXT NOT NULL,                       -- ProcessIdentity (JSON)
    started_ms INTEGER NOT NULL
);
```

**Durable or transient.**
- **Durable** (in the store): workspaces, roots and their trust, worktree records and the intent of any in-flight operation, check runs with their frozen config, results and cleanup, git operations, terminal records (id, place, state), recorded processes, and each thread's `checks_failed_run`.
- **Transient** (in the daemon's memory, recomputed after a restart): `GitSummary`, `ChecksSummary.current`, `RootSummary.manual_refresh`, `cloud_synced` and `omitted_worktrees`, terminal rings, sizes and titles, stream state.
- **Not kept at all:** PR URLs once their outcome has been delivered (they stay in `git_ops.summary` until that row is pruned: the last 20 per worktree).

**Check logs.**
- Each check's kept bytes go to `data_dir/checks/<run_id>/<position>.log`, created new with mode 0600 and `O_NOFOLLOW`.
- These logs live in Atrium's data folder, which no agent can read or write (`atrium-self`). They aren't in snapshots: `VACUUM INTO` copies only the database. Reading a missing log gives `StreamClosed { Error("log missing") }`.

**Pruning is recoverable.**
1. The transaction deletes the rows.
2. After it commits, the daemon unlinks the returned folders.
3. At startup, after migrations, the daemon deletes every `checks/<id>/` folder whose run no longer exists (`run_ids()`).

A crash between steps 1 and 2 leaves only orphans, which step 3 removes.

**Disk errors.**
- **A log write fails** (disk full, I/O error): the check keeps running. Further output is counted in `dropped_bytes`, and `log_error` is set.
- **The store goes read-only** (`m1.md` §7):
  - queued runs don't start; `may_start` holds them until space returns;
  - closing writes still go through: run and terminal endings and process clearing, as M1 does for its closing events.

**Rules.** `RuleScope::Workspace` lives in the rule's JSON. A rule whose workspace was removed is kept, listed with `invalid_reason: "workspace removed"`, and never matches.

## 5. Daemon behaviour

### 5.1 Workspaces and roots

**Validating a root** (`AddWorkspace`, `AddRoot`). The path must:
- be absolute, exist, and be at most `MAX_PATH_BYTES` long once made canonical;
- be the top level of a main worktree: `git rev-parse --show-toplevel` equals it and its common dir is `<path>/.git`;
- run git at least `GIT_MIN_VERSION`;
- not be `/`, `~` itself, or inside Atrium's data, runtime or config folders;
- not already be a root of a live workspace.

A failure answers `Invalid` with the reason. The workspace name defaults to the first root's folder name.

**Cloud-synced folders.** A root under `~/Library/Mobile Documents`, `~/Library/CloudStorage`, `~/Dropbox` or `~/OneDrive`, or under `~/Documents` or `~/Desktop` on macOS, gets `cloud_synced: true`, and the UI shows a warning. It is not refused (principle 7).

**Worktree discovery.**
- When: when a root is added, at daemon start, on `RefreshWorktree`, and after every worktree operation.
- The main worktree is recorded as `Main`; every other entry of `git worktree list --porcelain` as `Discovered`, up to `MAX_WORKTREES_PER_ROOT`.
- A recorded worktree whose folder or registration is gone becomes `Missing`; one that comes back becomes `Ready` again.
- An `Owned` record stays `Owned` (its kind is persisted, never inferred from a path).

**Removal.**
- `RemoveWorkspace` and `RemoveRoot` are refused (`Precondition`) while any of their worktrees has a live session, a running terminal, a queued or running check run, or a running git operation. Otherwise they archive those threads and mark the records removed.
- **They never delete files, worktrees or branches.**

**Config.**
- `atrium.toml` is read only from the main checkout's top level, never from a linked worktree.
- It is re-read on `GetConfig`, on discovery, and when a run is requested.

### 5.2 Worktree lifecycle

**Naming** (defaults from `[worktree]`; proposal):
- **Slug:** the name, lowercased. Each run of characters outside `[a-z0-9]` becomes one `-`, the result is trimmed and cut to `WORKTREE_SLUG_MAX`. An empty result becomes `thread`.
- **Branch:** `{branch_prefix}{slug}`, with `-2`…`-99` appended while that name exists (past `-99`: `Precondition`). It must pass `git check-ref-format --branch`.
- **Folder:** `{dir}/{slug}` with the same suffix, where `dir` defaults to `<root's parent>/<root's name>-wt`.
- **Base:** the request's `base`, else `[worktree] base`, else the main checkout's current branch. It is resolved once to `base_commit`, and never moves in stage 1.

**The folder rule.**
- **`dir`**, after expanding a leading `~/`:
  - must be absolute;
  - must not be inside the root or inside Atrium's data, runtime or config folders.
- **Every existing ancestor of the new folder:**
  - must be a directory owned by the user or by root;
  - must not be writable by group or others (no exceptions, including sticky `/tmp`).
- **Missing components** are created by Atrium with mode 0755, walking with `openat(O_NOFOLLOW | O_DIRECTORY)` from the deepest existing ancestor, so a symlink swapped in fails the walk.
- **The leaf** must not exist. Atrium creates it empty (`mkdirat`, 0755) and records its device and inode.
- Any failure answers `Invalid`.

**Create.**
1. Under the root's git-write lock, the writer stores the record: `Owned`, `Creating`, and `op = Create { leaf_dev, leaf_ino, branch, branch_created: true, base_commit }`. The branch must not exist yet, checked under the lock; if it does, the next suffix is used.
2. `git worktree add -b <branch> <path> <base_commit>` runs into the empty leaf, under `GIT_WORKTREE_TIMEOUT`.
3. Success sets `Ready` and `op = NULL`. Failure goes through recovery (below) and ends `Failed { message }`.

`StartThread` with `NewWorktree`:
- creates the thread in `Starting` at step 1, with `Location::Worktree`;
- starts the session at step 3 with `cwd` set to the worktree;
- if creation failed, the thread becomes `Failed` with the same message.

**Attach.** `Existing { worktree_id }` works for any worktree in state `Ready`. Several threads may share one; the dialog says so.

**Remove** (only `Owned`; `Main` and `Discovered` are refused with `Precondition`).
- **Also refused** while a thread there has a live session, a terminal is running, or a run or git operation is queued or running. There is one policy: refuse. The UI offers to cancel or close them first.
- **Steps:**
  1. Store `Removing` and `op = Remove { discard_changes, branch: BranchDeletion, branch_tip }`.
  2. `git worktree remove [--force when discard_changes] <path>`.
  3. The branch is handled according to the request:
     - `IfMerged`: deleted only if it is merged into `base.name` and still at `branch_tip`;
     - `Force`: deleted only if still at `branch_tip`;
     - `Keep`: kept.
  4. `mark_worktree_removed`: archives the threads and returns the log folders to unlink.
- **No uncommitted change and no branch is ever deleted unless the request names it.**

**Crash recovery.** This runs at daemon start, before any worktree command is served. Inbox and thread commands are served meanwhile.
- **`op = Create`:**
  - If the registration exists at the path, on the branch, and the leaf's device and inode match, the record becomes `Ready`.
  - Otherwise, `git worktree prune`. The leaf is removed only if it is empty and its device and inode match. The branch is deleted only if `branch_created` is set, it still points at `base_commit`, and no worktree has it checked out. The record becomes `Failed`.
  - **Nothing is deleted on the strength of a name or path alone.**
- **`op = Remove`:**
  - If the registration still exists, the record goes back to `Ready` (the user can remove it again).
  - Otherwise the branch step runs again with the recorded intent and tip, and the record is marked removed.
- Then discovery re-checks every record.

### 5.3 The checks runner

**`atrium.toml`** (keys and defaults as in §2.5):

```toml
[checks]
fmt    = "cargo fmt --all --check"
clippy = { command = "cargo clippy --workspace -- -D warnings", timeout = "45m" }
test   = "cargo test --workspace"

[checks.policy]
run_after = "turn"        # turn | done | manual; absent = manual; done = manual in stage 1

[checks.runner]
concurrency = 1           # slots (below); default 1 = D-123
fail_fast = false
prepare = "cargo --version"
env = { CARGO_TARGET_DIR = "${ATRIUM_SHARED_DIR}/target" }

[worktree]
dir = "~/atrium-wt"
branch_prefix = "atrium/"
base = "dev"

[git]
merge = "no-ff"
```

**Validation.**
- **Check names:** `[a-z0-9_-]{1,64}`, unique, and not `prepare`. A check is either a string or `{ command, timeout }`, where `timeout` is `<n>s|m|h` up to `CHECK_MAX_TIMEOUT`.
- **`env` values:** literal text, with only these references allowed: `${ATRIUM_SHARED_DIR}`, `${ATRIUM_WORKTREE}`, `${ATRIUM_ROOT}` and `${HOME}`. Any other `$` is an error.
- **`env` keys:** `[A-Z_][A-Z0-9_]*`. These are refused: `PATH`, `HOME`, `SHELL`, `LD_*`, `DYLD_*` and `ATRIUM_*`.
- **Unknown keys:** an error inside `[checks]`, `[checks.policy]`, `[checks.runner]`, `[worktree]` and `[git]`. Known keys of later stages go to `notices`: `copy`, `setup`, `teardown`, `ports`, `auto_fix_attempts` when it isn't 0, `[preview]`, `[review]`, `[[schedules]]` and `[routing]`. Other unknown top-level tables also go to `notices`.

**When a request is refused** (`RunChecks`, or an `AfterTurn` trigger, which is then simply not enqueued):
- no file: `Precondition("no atrium.toml")`;
- a file with errors: `Precondition`;
- untrusted bytes: `Untrusted`;
- no checks configured: `Precondition("no checks")`;
- `checks: Some([])` or an unknown name: `Invalid`;
- the worktree isn't `Ready`: `Precondition`.

**Snapshot.** At enqueue, the daemon reads the main checkout's file. It must hash to the root's `trusted_sha256` and parse. The parsed `RunConfig` is stored with the run, and **the run executes exactly that**. At start, `may_start` checks that the root's `trusted_sha256` still equals the run's `config_sha256`. If the user has since trusted other bytes, the run ends `Error("configuration changed since it was queued")`.

**Shared build folders (D-123, D-211).**
- **Folders and slots.** Each workspace has `concurrency` slots, `<cache>/atrium/s/<first 8 hex of workspace_id>/<n>` for `n` in `0..concurrency`:
  - `<cache>` is `$XDG_CACHE_HOME`, else `~/.cache` (Linux), or `~/Library/Caches/Atrium` (macOS);
  - each folder is created 0700, with a `.atrium-slot` file that names the workspace;
  - the paths are short because the project's budget tests depend on target path length (session log 2026-12-08).
- **One run per slot.** A slot is used by one run at a time. The run sees it as `ATRIUM_SHARED_DIR`. So `concurrency = 1` is D-123's "one task at a time in one shared build folder", and rodrigo's 3 (D-211) is three such folders.
- **Not configurable.** There is no other location and no Clear command: the user can delete the folder while no run is active.
- **Machine override.** The workspace setting `runner_concurrency` overrides the file's value on this machine.

**Queue (per workspace, FIFO).**
- **Manual** requests always add a new run.
- **AfterTurn requests:**
  - enqueued only when `auto_checks` is on, `run_after = turn` and the turn's outcome is `Completed`;
  - always run every configured check;
  - if the worktree already has a **queued** `AfterTurn` run, that run ends `Superseded { by }` and the new one takes the end of the queue. A queued Manual run is never superseded.
- A new turn in a thread doesn't cancel anything.
- More than `MAX_QUEUED_RUNS_PER_WORKSPACE` queued: `LimitReached` (an `AfterTurn` trigger is dropped with a log line).

**A run.**
1. `tree_before` = `fingerprint(worktree)`. On error it is `None`.
2. `prepare` runs first, if configured. It is reported as result 0 named `prepare`, with the same timeout, cap and log as any check. If it fails, the remaining checks are `Skipped` and the run is `Failed`.
3. Each selected check runs in order as `/bin/sh -c <command>`:
   - in the worktree, in its own process group (§5.6);
   - stdin is `/dev/null`;
   - stdout and stderr share one pipe;
   - the environment is the daemon's (login-shell `PATH`, M1-22) without `ATRIUM_*`, plus `ATRIUM_SHARED_DIR`, `ATRIUM_WORKTREE`, `ATRIUM_ROOT`, `ATRIUM_CHECK`, `ATRIUM_RUN_ID`, `CLICOLOR_FORCE=1` and `TERM=xterm-256color`, then the config's `env`.

   A timeout sends SIGTERM to the group, then SIGKILL after `CHECK_KILL_GRACE`, and the check is `TimedOut`. With `fail_fast`, the checks after a failure are `Skipped`.
4. `tree_after` = `fingerprint(worktree)`. The run is `Passed` if every result passed, else `Failed`.

**What `current` promises.** `ChecksSummary.current` is a comparison of two endpoints, not proof that the files were unchanged throughout the run:
- the run passed and was complete;
- `tree_before == tree_after`;
- the config is still trusted;
- `tree_after` equals the latest `GitSummary.tree`.

A file changed and changed back during the run isn't detected. The UI says "passed on the current files", "passed, files changed since", or "files changed during the run".

**Cancellation.**
- `CancelCheckRun` on a queued run ends it `Cancelled`.
- On a running run, it sends SIGTERM to the current group and SIGKILL after the grace period; the current and remaining checks become `Cancelled`, and so does the run.
- Daemon shutdown ends running runs `Interrupted`.

**Crash recovery.**
- Recorded processes are handled as in §5.6.
- `running` runs become `Interrupted`, with the cleanup result.
- `queued` runs stay queued and start once recovery is done (principle 5).

**Inbox rule** (in `finish_run`'s transaction):
- **Set.** A finished `AfterTurn` run that is `Failed` and complete sets its thread's `checks_failed_run`, but only if its `(incarnation, turn)` is still the thread's latest completed turn. A later result is never attached to a newer turn.
- **Clear.** The field is cleared by `TurnStarted` in that thread, by any newer finished run of the same worktree, and by `MarkRead`.
- **Notify.** While the field is set, the thread's inbox reason is `ChecksFailed` (ranked below `CleanupUnverified`), and the daemon posts a notification:
  - only if `notify_checks_failed` is on;
  - with M1's per-thread interval and focus suppression.
- Manual runs never create inbox items.

### 5.4 Git operations

- **One program.** The user's `git` (at least `GIT_MIN_VERSION`, checked at root add) and `gh` (only for `CreatePullRequest`). No git library.
- **Every invocation:**
  - is spawned through `atrium_host::supervise` in its own group, killed on timeout or cancel;
  - has stdin `/dev/null`, except commit (message) and `gh pr create` (body), which get a pipe carrying exactly that text;
  - runs with `GIT_TERMINAL_PROMPT=0`, `GIT_OPTIONAL_LOCKS=0`, `GIT_PAGER=cat`, `PAGER=cat`, `LC_ALL=C`, `GIT_EDITOR=true`, `GIT_LITERAL_PATHSPECS=1`;
  - has `GIT_EXTERNAL_DIFF`, `GIT_DIFF_OPTS` and every `ATRIUM_*` variable removed.
- **Reads** add `-c core.fsmonitor=false -c core.untrackedCache=false -c core.hooksPath=/dev/null`, plus `--no-ext-diff --no-textconv --no-color` where they apply. Reads aren't recorded as processes (§5.6): they hold no locks, and each ends within `GIT_READ_TIMEOUT`.
- **Paths from the client** are `FileId`s, decoded to bytes. They must be relative, must stay inside the worktree after normalisation, and must not be inside `.git`. Otherwise the command is `Invalid`. They are passed after `--` as literal pathspecs.

**Programs that repository config makes git run (all operations):**

| Operation | Started by | Programs it can run | Stage 1 rule |
|---|---|---|---|
| status, diff, fingerprint (automatic refresh) | agent activity, timers | filter drivers (`filter.*.clean`, `.process`) | **automatic refresh is off for a root whose config defines any `filter.*.{clean,smudge,process}` or `diff.*.{command,textconv}`** (`Git::configured_programs`, which runs only `git config`): `manual_refresh = true`, and refresh happens only on the user's `RefreshWorktree` or as part of a check run. [D-013] |
| status, diff (user refresh) | the user | filter drivers | allowed; the root's notice says that refreshing runs these programs |
| fingerprint in a check run | the user, or auto checks the user enabled | filter drivers | allowed: a check run already runs the worktree's code (§6.3) |
| worktree add | the user | `post-checkout` hook, smudge filters | allowed; listed in the create dialog when present |
| commit | the user | `pre-commit`, `prepare-commit-msg`, `commit-msg`, `post-commit` hooks, clean filters, `gpg.program` | allowed; hooks listed, "Skip hooks" option |
| merge | the user | `pre-merge-commit`, `commit-msg`, `post-merge` hooks, merge drivers, filters | allowed; hooks listed, "Skip hooks" option |
| push | the user | `pre-push` hook, `core.sshCommand`, credential helpers | allowed |
| PR | the user | `gh` and its extensions | allowed |

Writing a repository's git config, or its hooks, is git metadata. Under §6.2, Careful and Normal ask for it; Trusted and FullAccess allow it.

**Status refresh.**
- **Triggers:**
  - a `ToolCallFinished` of kind Edit, Delete, Move or Execute in a thread located there;
  - `TurnCompleted`;
  - 1 s after the last input on one of the worktree's terminals;
  - a finished run or git operation;
  - `RefreshWorktree`.
- **Rate:** at most one refresh per worktree at a time, debounced by `STATUS_DEBOUNCE`.
- **Content:** each refresh computes `GitSummary` with `tree`. There is no file watcher. For `manual_refresh` roots, only the last two triggers apply.

**Commit.**
- **Preconditions:**
  - the worktree is `Ready`;
  - no git write is running on the root (`Busy`);
  - `expected_head` equals HEAD;
  - no merge, rebase, cherry-pick or revert is in progress;
  - every id decodes to a path that git knows or that is untracked;
  - both ids of a rename are included.
- **Steps:**
  1. Selected untracked paths are registered with `git add --intent-to-add`, and Atrium keeps the list.
  2. `git commit --only -F - [--no-verify] -- <paths>` commits the working-tree contents of exactly the selected paths. **Content staged for other paths isn't committed and stays staged** (`--only` uses a temporary index).
  3. On success the outcome is `Committed { commit }`.
- **On any failure** (a hook refusing, a timeout, a cancel): the intent-to-add entries Atrium added are removed (`git rm --cached --quiet` of exactly those paths), and the outcome reports `cleaned`. `cleaned` is true only if HEAD is unchanged and the index matches its state before step 1.
  - A lock file left behind sets the worktree to `Locked` (§5.6).
- **Tests:** an excluded pre-staged file stays staged and uncommitted; pathspec-shaped names (`*`, `:(glob)x`, `-n`); a non-UTF-8 name; a hook failure; a cancel during a slow hook.

**Push.**
- **`PreparePush`** computes the `PushPreview` and accepts only these:
  - the remote must be a configured remote name matching `[A-Za-z0-9._-]{1,64}` that doesn't start with `-`;
  - a URL is never accepted from the client;
  - absent: the branch's upstream remote, else `origin`;
  - the branch must exist and not be detached;
  - `dest_ref` is always `refs/heads/<branch>`.
- **`Push`** recomputes the preview and requires every field to be equal; otherwise the outcome is `Refused { Changed }` and nothing runs. Then:
  - `git push --porcelain [--set-upstream] <remote> <commit>:<dest_ref>`, so exactly the confirmed commit goes to exactly the confirmed ref;
  - no `--force`, `--force-with-lease`, `+` refspec, `--mirror`, `--all`, `--tags` or `--delete`, ever;
  - a non-fast-forward is refused by git and reported as `Failed`.
- **Cancel, timeout, or a process killed after it may have sent data** gives `Unknown`. Nothing is retried; the user can prepare again (pushing a commit that's already there is a no-op).
- **Credentials** are the user's own. Atrium never reads, stores or prompts for them. A prompt that git needs fails with the stderr tail, and the UI suggests the terminal.

**Pull request.** `gh pr create --head <branch> --base <base> --title <t> --body-file - [--draft]`.
- Allowed only when `GhStatus::Ready` and the branch has an upstream.
- The outcome carries the URL.

**Merge** (into the root's main checkout).
- **`PrepareMerge`** fills `MergePreview` and lists `blockers`:
  - the main checkout isn't on `into`;
  - the main checkout has any staged, unstaged or untracked (not ignored) change;
  - an operation is in progress;
  - `branch` doesn't exist;
  - `FfOnly` is chosen but the merge isn't a fast-forward;
  - a git write is running.
- **`Merge`** recomputes the preview and requires it to be equal, with no blockers (`Refused { Changed | Precondition }`). Then:
  - `git merge --no-ff -m "Merge branch '<branch>' into <into>" [--no-verify] <branch_commit>`, or `git merge --ff-only <branch_commit>`;
  - no checks are re-run and nothing is pushed (M5).
- **On a conflict, failure, cancel or timeout**, Atrium runs `git merge --abort` when a merge is in progress, then checks that HEAD equals `into_commit` and `git status` shows no changes. `cleaned` reports that check: Atrium **never claims "nothing changed" without it**. When `cleaned` is false, the main worktree's state names what is left, and Atrium does nothing more.

**Concurrency.**
- One git write per root at a time; a second one is `Busy`. Writes are worktree add and remove, branch deletion, commit, merge and push.
- Reads don't wait.
- `CancelGitOperation { op_id }` cancels exactly that operation.

### 5.5 Terminals

**The shell.**
- The daemon owns every PTY. The shell is the user's login shell from the passwd entry, started with `-l`, falling back to `/bin/sh`. Its working directory is the worktree.
- The environment is the daemon's without `ATRIUM_*`, plus `TERM=xterm-256color`, `COLORTERM=truecolor`, `ATRIUM_WORKTREE`, and `ATRIUM_THREAD_ID` when the terminal was opened from a thread.

**Output.** The terminal task drains the reader continuously into the ring (`TERMINAL_RING_BYTES`) and copies it to the attached streams. A slow client never back-pressures the shell: its stream is closed `Lagged` instead (§3.7).

**Attach and reattach.** Every attach gets a new stream id. It receives, in order:
- `ESC c` (a full reset);
- the ring, starting just after its first `\n` when one occurs in the ring's first 4 KiB (otherwise from the ring's start);
- then live output.

There is no other resynchronisation. Several clients may attach to one terminal; input from any of them goes to the PTY in arrival order, and the last resize wins.

**The process boundary.**
- **Owned by the terminal:** every process in the shell's session, found by enumerating the system's processes and matching their session id (Linux `/proc/<pid>/stat`, macOS `proc_listallpids` with `proc_pidinfo`). That includes foreground, background and stopped jobs.
- **Outside the boundary:** processes that called `setsid` (daemons, `setsid` and `nohup` used with `setsid`). Settings → Security says so.

**Closing** (`CloseTerminal`, removing the worktree, or daemon shutdown):
- `Pty::hangup(TERMINAL_HANGUP_GRACE)`;
- the result's `Cleanup` goes into `TerminalEnd`;
- an `Unverified` cleanup sets the worktree to `CleanupUnverified` (§5.6).

**Lifetime.** A terminal outlives windows and app restarts, and ends when its shell exits or on close.

**After a daemon crash:**
- the recorded shell is verified (§5.6), and its session is hung up as above;
- the terminal becomes `Exited { DaemonRestarted { cleanup } }`;
- rings are memory only, and are lost.

**Who can use it.** Only App and Dev connections attach to or write to terminals.

### 5.6 Processes, cleanup and recovery

**Recording.** Every check process, terminal shell and git write is recorded in `processes`, one row per process, through `ProcessRecorder`:
1. spawn in its own group (or session, for terminals);
2. `record_process`, which returns once it is stored; if it fails, the group is killed and the operation fails with `Record`;
3. wait;
4. reap;
5. `clear_process`.

**At daemon start**, after M1's recovery and before serving workspace commands:
1. Every recorded process is verified by start time and executable (`m1.md` §10).
   - **Verified:** its group (for a terminal: its session) is killed and reaped.
   - **Unverifiable:** nothing is killed, and the owning worktree becomes `CleanupUnverified { message }`.
   - Rows are cleared once handled.
2. Runs, git operations and terminals are closed:
   - `running` runs become `Interrupted`;
   - running git operations become `Interrupted { cleaned }`, with the same post-checks as their failure path;
   - running terminals become `Exited { DaemonRestarted }`.
3. Worktree operation intents are recovered (§5.2).
4. Lock files: a git write that was interrupted and left `index.lock`, `HEAD.lock` or `config.lock` in its gitdir sets `Locked { lock_path }`.
   - **Atrium never deletes a lock file.**
   - The worktree leaves `Locked` when a refresh finds the file gone.
5. Orphan check logs are swept (§4).
6. Discovery runs.

**`CleanupUnverified` blocks the worktree.** It blocks new runs, git writes and terminals there until `AcknowledgeCleanup`. The UI says which process could not be verified as stopped. Threads keep working.

## 6. Security and policy

### 6.1 What goes through the gate

| Actor | Action | Through the policy gate? |
|---|---|---|
| Agent in a workspace thread | every tool call the adapter intercepts | **yes**: rev 4, D-218, and §6.2 |
| Agent | `git commit`, `git push` as shell commands | yes, like any command; force-push to a protected branch stays hard-denied |
| Human, from the UI | commit, push, PR, merge, worktree create and remove, run checks | no: App commands, each from an explicit click and confirmation of a preview |
| Human | typing in a terminal | no: it is the user's own shell |
| Daemon | check runs, the user's git operations | no: they run code from the repository; §5.4's table and §6.3 bound when |

### 6.2 Presets for workspace threads **[D-013]**

**The thread's folder.**
- The folder is the worktree's path; for a `Main` worktree it is the root.
- It is the session's `cwd`. It is also what rev 4 and the hard-deny list call "the thread's folder" (`recursive-delete-outside-cwd`).
- `SessionGateConfig` and `PolicyInput` gain:
  - `folder: Option<PathBuf>`;
  - `git_dirs: Vec<PathBuf>` (the worktree's gitdir and the common dir, canonical);
  - `workspace_id: Option<WorkspaceId>`, for rule scope.

**Containment.**
- A path is **contained** if its resolved form is the folder or is inside it. The gate resolves paths as it does today (`m1.md` §9): the deepest existing ancestor is canonicalised and symlinks are followed. So a link inside the folder that points outside it is not contained.
- For a move, **both** the source and the destination must be contained.
- A path is **git metadata** if its resolved form is inside one of `git_dirs`, or if any of its components is named `.git` (nested repositories, submodules, a linked worktree's `.git` file).

**Decision order.** rev 4's procedure runs unchanged:
1. too large;
2. hard deny;
3. rules;
4. multiply-linked files ask;
5. Exhausted asks;
6. D-218: a directory change is at least Ask and is not rememberable;
7. Unread follows rev 4 §2's table, with **Trusted = Ask** (rev 4's "until M2 decides" is decided).

Only then do the presets decide, using this one table for the remaining parts:

| Part (Clear, no higher step applies) | Careful | Normal | Trusted | FullAccess |
|---|---|---|---|---|
| file read or search | Allow | Allow | Allow | Allow |
| a command on Home's read-only list, with its guards | Allow | Allow | Allow | Allow |
| file-tool write, delete or move, every path contained and none git metadata | Ask | **Allow** | Allow | Allow |
| file-tool write, delete or move, otherwise | Ask | Ask | Allow | Allow |
| any other command | Ask | Ask | Allow | Allow |
| fetch, MCP, other tool kinds | Ask | Ask | Allow | Allow |
| Store hit (rev 4: credential stores that ask) | Ask | Ask | **Ask** | Allow |

**Validation and provider modes.**
- Workspace threads can't use `Preset::Home` (`Invalid`). A workspace's `default_preset` must be Careful, Normal or Trusted: **FullAccess is never a default** (D-011). The daemon refuses anything else.
- Provider modes:
  - Careful, Normal and Trusted use `PermissionPolicy::Ask`: Codex runs `workspace-write` with the worktree as cwd and `approval_policy=untrusted`; Claude runs in its default mode with the gate.
  - FullAccess is as in M1.
- A known limit, shown in the thread header: Codex's sandbox can't write the common git dir, so a Codex agent in a linked worktree can't `git commit`. The user commits from Atrium.

### 6.3 `atrium.toml` trust and automatic checks **[D-013]**

- **Commands come only from the main checkout's file.** A linked worktree's copy is never read for commands, so an agent can't change what runs by editing its own copy.
- **Trust is by content.** When a root's bytes are new or have changed, the workspace shows "Review atrium.toml" with the full text and the parsed checks. `TrustConfig` stores the SHA-256 the user saw. A run executes only the frozen, trusted snapshot (§5.3).
- **Automatic runs are opt-in per workspace** (`auto_checks`, default off). The switch carries this text: "Checks run the code in the worktree, including code an agent wrote, without asking. Turn on only for agents and presets you'd let run their own tests." With the switch off, `run_after = turn` behaves as `manual`, and the thread header says so.

### 6.4 Never automatic; what leaves the machine

- **Never automatic.** Push, PR creation, merge, worktree removal and branch deletion never run on their own: no setting, trigger or agent call starts them.
  - Push and merge run only against a preview the user confirmed.
  - Removal states what will be deleted.
- **What Atrium sends.** Atrium itself sends nothing off the machine, except the push or PR the user starts, through the user's own `git` and `gh`. There is no telemetry and no background fetch.
- **What other programs send.** Programs that Atrium starts for the user can use the network as any of the user's programs can: agents, checks, hooks, filter programs, terminals. Settings → Security says so.
- **Check logs** stay in Atrium's data folder (mode 0600) and are never readable by agents.

### 6.5 Rendering untrusted output

Terminal output, check logs, diffs and `atrium.toml` are untrusted input.
- **Terminals and check logs** are shown in xterm.js with:
  - OSC 52 (clipboard write) off;
  - no image protocols;
  - OSC 8 links opened only on a click, under `m1.md` §12's rules: http, https and mailto, with the full URL on hover;
  - titles cut to 80 characters and shown as text.
- **No such string selects** a Tauri command, a window label or a capability.
- **File names** are shown as text.

## 7. Frontend

Every view follows M1's tokens and layout. Shortcuts are proposals; M2S1-10 checks them against the app's existing table, and the palette lists every one. **Only what the move-in needs is promised here.**

### 7.1 Sidebar and workspace settings

**Sidebar.** Under Inbox and Home, one section per workspace. Each section lists its worktrees: `Main` first, then owned, then discovered (collapsed).
- Each row shows the branch, `+a −d`, and a checks badge (none, queued or running, passed and current, passed with files changed since, failed).
- A thread card is nested under its worktree.
- Worktree states have their own marks: `Missing`, `Failed`, `Locked` and `CleanupUnverified`, each with its message and, for the last, an "I checked, continue" action.
- Roots that are `cloud_synced` or `manual_refresh` carry a notice icon.

**Add folder…** (`⌘⇧O`) opens the native folder picker and sends `AddWorkspace`; an error shows inline.

**The workspace menu:**
- Rename;
- Settings;
- Remove ("nothing on disk is deleted").

**Workspace settings:**
- the name;
- roots (add, remove);
- the default preset (Careful, Normal or Trusted);
- reviewing and trusting `atrium.toml`, with its errors and notices;
- automatic checks, with §6.3's text;
- runner concurrency for this machine;
- notifications for failed checks.

### 7.2 New thread

`⌘N` opens it.
- **Fields:** the first message, provider, model and effort, and the preset (the workspace's default preselected).
- **Location:**
  - **New worktree** (the default): a name, plus a base as free text (the default is shown, and the daemon validates it);
  - **Existing worktree**, picked from a list;
  - **Main checkout**.
- **What happens:** the thread opens in `Starting` with "Creating worktree…". A failure shows git's message.
- **Hooks:** the dialog lists the `post-checkout` hook when present.

### 7.3 Thread header

- **Location chip:** the branch, the worktree's short path, the base name, `ahead_of_base`, and the changed-file count.
- The preset.
- The checks mode: "automatic" or "manual (automatic runs are off for this workspace)".

### 7.4 Right panel: Details, Changes, Checks, Terminal

The tabs are reached with `⌘⌥1`–`⌘⌥4`, and `` ⌃` `` toggles Terminal. They follow the thread's worktree, or the worktree selected in the sidebar. Focusing one of these tabs sends `RefreshWorktree`.

**Changes.**
- **Scope switch:** Since base (owned worktrees only) or Uncommitted.
- **File list:** status, path, `+a −d`; `j`/`k` to move, `Enter` to open. Binary, too-large, conflicted and omitted files are labelled; conflicted files say "resolve in the terminal".
- **File view:** read-only CodeMirror 6, unified diff, highlighted by file extension; `n`/`p` for the next and previous hunk; a "Show whole file" action. A truncated diff says so.
- **Refreshing:** the view refreshes when `GitSummary.computed_at_ms` changes, keeping the open file. `r` refreshes now; on a `manual_refresh` root it is the only way to refresh.
- **States:** loading, no changes, git error with Retry, worktree missing.
- **Actions:**
  - Commit… (`⌘⇧C`);
  - Push…;
  - Create PR… (shown only when `gh` is `Ready` and the branch has an upstream);
  - Merge into… (on linked worktrees).

**Commit dialog.**
- Changed files with checkboxes (all checked). Both sides of a rename toggle together.
- The message, with the subject length shown.
- The author.
- "Runs hooks: …" and a Skip hooks toggle (off).
- **Commit** (`⌘Enter`). Errors, such as a hook's output or a precondition, appear in the dialog without losing the message.

**Push dialog.** It shows `PreparePush`'s preview: "Push `<commit short>` (`N` commits) on `<branch>` to `<remote>` (`<url>`) as `<dest_ref>`". Push and Cancel buttons.
- While running: progress, with Cancel.
- A `Changed` refusal re-prepares and asks again.
- `Unknown` says "The push may have reached the remote. Check before pushing again".

**PR dialog.** Base (defaulting to the base name), title (defaulting to the last commit's subject), body, and Draft. The result is a link, shown in the dialog.

**Merge dialog.** It shows `PrepareMerge`'s preview: "Merge `<branch>` (`<commit>`) into `<into>` (`<commit>`) in `<path>`, `<mode>`". It also shows the blockers as a list and the hooks, with Skip hooks. A conflict lists the files and whether the checkout was cleaned.

**Checks.**
- **Run list:** the trigger, the outcome, the "current" wording (§5.3), status chips per check, and the duration.
- **Actions:** Run checks (`⌘⇧R`: all checks, or pick some from a menu) and Cancel (`⌘.`).
- **Output:** selecting a check opens its output in a read-only xterm.js, which follows live output. Stored head and tail output is separated by "[atrium: N bytes omitted]".
- **Config banner:** missing, errors (with their lines), untrusted ("Review atrium.toml"), or notices.

**Terminal.**
- **Tabs:** one per terminal of the worktree. `+` (`⌘T` while the panel has focus) opens one. Closing a running terminal asks first; `⌘W` does it from the keyboard.
- **Rendering:** xterm.js with the WebGL addon, falling back to its DOM renderer when WebGL is unavailable, plus the fit addon and 10,000 lines of client scrollback. Bracketed paste is on. Copy and paste are `⌘C`/`⌘V` (Linux `Ctrl+Shift+C/V`).
- **Lag:** a `Lagged` close reattaches automatically and shows "output skipped while the window was behind".
- **Dropped input:** `StreamInputDropped` shows "N bytes of input dropped (the shell isn't reading)".
- **Exit:** an exited terminal stays readable, with "Exited (code)" and a Restart button.

### 7.5 Inbox and archive

**`ChecksFailed` cards** show the thread, the failing checks and the last 3 lines of the first failure, with Open and Re-run actions. `⌘J` reaches them.

**Archiving a thread** whose owned worktree has no other thread asks what to do with the worktree:
- **Keep worktree and branch** (the default);
- **Remove worktree** (disabled when there are uncommitted changes, unless "Discard N changed files" is checked);
- "Delete branch if merged".

Main and discovered worktrees are never offered for removal.

## 8. Performance acceptance

Every number comes from a committed command on Linux (rodrigo, M2S1-14) and macOS (Pedro), on the **stage candidate** (§9). The machine conditions are D-111's. Frames are read with D-111/D-196's rule.

**M1's §14 rows are re-run unchanged** and gate as in M1: cold start, idle memory per launch, pop-outs, 10-thread token streaming, reconnect with 1,000 events behind, and daemon idle RSS. The added load:
- the store holds 5 workspaces, 50 worktrees and 200 threads;
- for reconnect: 4 terminals are attached as well.

The new rows are proposals. p95 is computed over 20 runs unless a row says otherwise.

| Row | Fixture | Start → end | Gate |
|---|---|---|---|
| Terminal echo | one terminal running `cat` | keydown dispatched in the webview → the echoed glyph's frame presented (rAF timestamp) | p95 < 30 ms idle; p95 < 50 ms while a second terminal in the same window prints `yes` |
| Terminal throughput | `head -c 75000000 /dev/urandom \| base64` (≈ 100 MB), one terminal, window visible | the producer's first write → xterm.js reports the last byte parsed | < 10 s, **every byte reaches xterm.js** (a `Lagged` close fails the run), ≤ 5 % frames over 33 ms during it; 3 runs, all must pass |
| Terminal memory | 4 idle terminals, each with a full ring | — | daemon idle RSS < 50 MB + 4 × 3 MB |
| Diff | the Atrium repo plus a committed synthetic change: 300 files, 20k changed lines | `GetDiff` sent → file list painted; file click → first hunk painted | p95 < 250 ms; p95 < 150 ms |
| Diff scrolling | a 10,000-line file diff, scripted scroll top → bottom, 5 runs | — | ≤ 1 % frames over 16.7 ms |
| Status | the Atrium repo, 3 modified files | `Git::status` call → return | p95 < 150 ms |
| Worktree creation | the Atrium repo (~1.5k files), 10 runs | `CreateWorktree` sent → `WorktreeUpdated(Ready)` received | p95 < 2 s |
| Runner overhead | empty queue, one `true` check | `RunChecks` sent → the check's process spawned (recorded `started_ms`) | p95 < 200 ms |
| Check output | a check printing 50 MB, Checks tab following it | — | the 10-thread streaming rule holds in another window; no `Lagged` close |

## 9. The move-in (PLAN §8.7, D-195)

1. **A stage candidate, then `main`.** The rehearsal uses an immutable tag `m2s1-rc<N>` on `dev`, cut once every task has merged and `dev` is green. After sign-off, `main` moves, and the stable Atrium is reinstalled from `main`.
2. **The stable Atrium is the isolated one.** `scripts/install-stable <ref>`:
   - builds `<ref>` with `--profile perf` (release daemons refuse the app until M8, D-200/D-202);
   - installs it to `~/.local/opt/atrium/<commit>/` (on macOS, `~/Applications/Atrium Stable.app`);
   - writes a launcher that sets `ATRIUM_HOME=~/.local/share/atrium-stable` (on macOS, `~/Library/Application Support/Atrium Stable`) and execs the app.
   
   `ATRIUM_HOME` is honoured by debug-assertion builds, which the perf profile is. So the stable socket, lock, identity file and database never meet a development run, which keeps the default paths (`m1_demo.py` is unchanged). Its "keep agents running after quitting" option stays off: the service-unit names would collide. Upgrading from one stable commit to the next uses M1's replacement flow inside that home.
3. **The workspace.** `~/atrium` is added, with a committed `atrium.toml`:
   - checks: fmt, clippy, the protocol TS check, `cargo test --workspace`, `pnpm typecheck`, `pnpm test`, `pnpm build`;
   - `concurrency = 1`;
   - `CARGO_TARGET_DIR` set to `${ATRIUM_SHARED_DIR}/target`.
   
   rodrigo's machine sets `runner_concurrency = 3` (D-211). M2S1-15 confirms that the budget tests pass under the slot path.
4. **The orchestrator thread.** Claude Code on Opus 5.5, in `~/atrium`'s main checkout on `dev`, in a preset the driver picks. It dispatches workers as today. **M2S1-01's report must be "go" before the rehearsal**, with every adapter change it finds merged (M2S1-16).
5. **Workers' worktrees.** Folders made by `git worktree add ../atrium-wt/<id>` show up as discovered worktrees. The driver opens Changes, Checks and a terminal on them without starting a thread.
6. **Verification (D-123).** A worker branch's Definition of Done runs from the Checks panel, one run per slot. The driver copies the result into the handoff.
7. **Landing work.** Merge into `dev` in the main checkout, then push `dev`, both from Atrium.
8. **The inbox** shows the orchestrator's approvals and failed checks; `⌘J` works across them.
9. **Fallbacks stay unchanged and keep working:** Claude Code on its own, `scripts/handoff`, `scripts/agent-run` and the `agy` hook.

The rehearsal runs one real small task end to end on Linux and on macOS and is recorded in `docs/demos/M2S1-move-in.md`. Friction goes into `docs/agents/move-in-friction.md`.

## 10. Tasks

**Routing and limits.**
- Routing follows PLAN §8.2. On rodrigo's shifts D-124/D-134 apply, and the driver may re-route.
- Limits: PLAN §8.4, and D-211's on rodrigo's machine. One Opus UI worker at a time (D-048).
- Every task's DoD includes PLAN §8.4's common items, and un-ignores its own `m2s1_*` stubs.

| ID | Task | Model | Reviewer | Depends on |
|---|---|---|---|---|
| M2S1-01 | Spike: the orchestrator loop inside Atrium (readiness gate) | Opus 5.5 | Codex | draft review |
| M2S1-02 | `atrium-git` | Sol 6.1 | Sonnet / Opus | freeze |
| M2S1-03 | `atrium-checks` | Sol 6.1 | Sonnet | freeze |
| M2S1-04 | PTY in `atrium-host` | Argon (rodrigo: Neon high) | Codex + Opus (`unsafe`) | freeze |
| M2S1-05 | Store: migration 0002, `WorkspaceStore` | Sonnet 5.5 | Neon / Argon | freeze |
| M2S1-06 | Policy: §6.2 | Opus 5.5 | Neon high + Codex | freeze, Pedro's §6.2 answer |
| M2S1-07a | Daemon: workspaces, worktrees, git operations, checks, sessions wiring, recovery | Sol 6.1 | Sonnet / Opus | 02, 03, 05, 06, 08 |
| M2S1-07b | Daemon: streams, lanes, terminals | Sol 6.1 | Neon / Argon | 04, 05 |
| M2S1-08 | Attention: `ChecksFailed` ranking, attention fields, notification switch | Sonnet 5.5 | Neon medium | freeze |
| M2S1-09 | Client and bridge: stream frames, per-window stream routing, binary channel | Sonnet 5.5 | Codex | freeze (07b for the live test) |
| M2S1-10 | UI: app wiring, sidebar, workspace settings, new thread, header, rules scope, archive | Opus 5.5 (D-048) | Codex + screenshots | 09, 07a |
| M2S1-11 | UI: Changes and the commit, push, PR and merge dialogs | Opus 5.5 | Codex + screenshots | 10 |
| M2S1-12 | UI: Terminal, Checks, inbox cards | Opus 5.5 | Codex + screenshots | 11, 07b |
| M2S1-13a | TS generation, serde shapes | Hydrogen / Neon medium | Sonnet | freeze |
| M2S1-13b | Adversarial suite | Argon / Neon high | Opus | 06, 07a, 07b |
| M2S1-14 | Performance harnesses and the Linux runs | Sonnet 5.5 | Codex | 12 |
| M2S1-15 | Move-in kit, demo, rehearsal | Sonnet 5.5 | Codex | 12, 13b, 16 |
| M2S1-16 | Adapter changes required by M2S1-01 (closes empty with a note if none) | Sonnet 5.5 | Codex | 01 |

That makes **18 tasks**. Owned paths are in §2.2.
- **First wave after the freeze:** 02, 03, 04, 05, 08, 13a. M2S1-01 can start once the draft is approved.
- **Then:** 06 (after Pedro), 07a, 07b, 09, then the UI tasks one at a time, then 13b, 14 and 15.

**Definitions of done (task-specific):**

**M2S1-01** is a report, "go" or "no-go", with recorded evidence. It answers:
- whether `Agent` and `run_in_background` completions reach an idle `claude -p` stream-json session, and how;
- the gate class and verdicts for `Agent` subagents' calls under Normal, Trusted and FullAccess;
- the asks per hour from D-218 and §6.2, replaying a past orchestrator session's commands;
- every adapter change needed, listed for M2S1-16.

**M2S1-02:** every `Git` method on temporary repositories, under git 2.39 and the current git, covering:
- §5.4's commit tests;
- push: argv asserted (no force form, exact `<commit>:<dest_ref>`), `Changed` when HEAD or the remote URL moved, `Unknown` on a kill after spawn;
- merge: conflict with `cleaned` true, a failing `--abort` with `cleaned` false, untracked files blocking, both tips bound;
- reads never run configured fsmonitor, ext-diff or textconv programs (marker programs); `configured_programs` detects filter and diff drivers in local, global and included config;
- `FileId`s with `..`, absolute paths, `.git/…` and `-` prefixes are refused;
- every timeout leaves no process in its group;
- `tree_fingerprint` leaves the real index unchanged;
- `delete_branch` refuses a moved tip.

**M2S1-03:**
- parser tables: every key, every default, every error and every notice;
- `env`'s closed list;
- the queue: FIFO, `Superseded`, Manual never superseded, slots;
- timeouts and the grace period;
- cancelling a queued run and a running one;
- `prepare`;
- `fail_fast`;
- the output cap keeps the head and tail exactly;
- `may_start` holds;
- snapshot execution: an edited file after enqueue changes nothing.

**M2S1-04:** on Linux and macOS:
- spawn, resize, wait;
- `hangup` kills a foreground job, a background job (`sleep 1000 &`), a stopped job and a pipeline, and reports `Verified`;
- a `setsid` child is outside the boundary, and the boundary is documented;
- no fd above 2 leaks into the shell.

**M2S1-05:**
- migrating an M1 database that holds data (a fixture); rollback on a forced failure;
- every `WorkspaceStore` method;
- `finish_run`'s inbox rule, including a late result that is ignored;
- pruning and the orphan sweep;
- read-only behaviour;
- `RuleScope::Workspace` round trips.

**M2S1-06:**
- §6.2's table as tests: each preset × each row × contained, outside, symlinked-out, move across, git metadata and nested `.git`;
- the Store-hit row;
- D-218 and rev 4's suites pass unchanged;
- `RememberScope::Workspace`;
- the Settings text for §5.4's and §5.5's limits.

**M2S1-07a:** socket tests for:
- every command, every error code and every `GitOpOutcome`;
- the `sessions.rs` wiring: a workspace thread's `cwd`, folder, git dirs, workspace id and provider mode;
- crash recovery, killing the daemon at each step of create and remove, during a run and during a commit;
- `CleanupUnverified` blocking;
- refresh triggers and `manual_refresh`;
- response caps with every limit filled.

**M2S1-07b:**
- stream frames in both directions;
- alternating lanes: a terminal flood doesn't delay a response or replay by more than one frame;
- `Lagged`, reattach and the reset-plus-ring order;
- a non-reading shell gives `StreamInputDropped`;
- the per-connection quota;
- client frames on closed, unknown and check streams;
- coalescing under a control flood;
- the terminal reader drains while no client is attached (the shell is never blocked);
- terminal recovery.

**M2S1-08:**
- ranking, including `CleanupUnverified` over `ChecksFailed`;
- attention fields;
- `notify_checks_failed`.

**M2S1-09:**
- codec and delivery for streams;
- input from a window goes only to streams that window attached;
- `needs_resync` doesn't lose a terminal's attachment;
- the bridge's binary channel.

**M2S1-10, 11, 12:**
- vitest for reducers and dialog logic;
- screenshots of every state in §7, light and dark;
- the keyboard flows driven by `m2s1_demo.py`;
- no long tasks over 50 ms during the diff and terminal benches.

**M2S1-13a:** the protocol TS check passes, and fails on drift; serde shapes for every new type, including `StartThread` without `location`.

**M2S1-13b:**
- worktree `dir`, name and base escapes (symlinks, `..`, other owners, group-writable ancestors);
- an agent edits a linked worktree's `atrium.toml`: nothing it wrote runs;
- an edited main-checkout file runs nothing until trusted, and a queued run executes its snapshot;
- stream frames from a non-App role, or on another window's streams;
- terminal OSC 52, OSC 8 links to `file:`/`javascript:`, and huge titles;
- a filter program configured makes the root `manual_refresh`, and agent activity runs no filter (a marker program);
- `RemoveWorktree` never touches a discovered worktree or a moved branch;
- §6.2's table against hostile paths.

**M2S1-14:** every §8 row by committed commands, Linux numbers in `docs/spikes/M2S1-perf.md`, and the macOS commands ready for Pedro.

**M2S1-15:**
- `m2s1_demo.py` drives §7's flows on a temporary repository and passes on both platforms;
- `install-stable` is idempotent and never touches the default paths;
- the rehearsal (§9) is recorded.

**M2S1-16:** the changes M2S1-01 lists, with fixtures; otherwise a handoff saying none were needed.

**Gate review plan.**
1. **Before dispatch:**
   - Astra reviews this contract until it approves;
   - rodrigo approves;
   - Pedro confirms §6.2, §6.3 and §5.4's automatic-refresh rule (the [D-013] items) and §11.
2. **Each task:** the D-120 task gate.
3. **Stage gate:**
   - `dev` is green on both platforms, with `m1_demo.py` at 27/27 and `m2s1_demo.py` passing;
   - §8 is met on both platforms;
   - M2S1-01 is "go" and M2S1-16 is merged;
   - the rehearsal on `m2s1-rc<N>` is recorded.
4. **Reviews:**
   - Astra: architecture and scope;
   - Neon high, in Argon's role: security of §5.4–§5.6, §6 and the adversarial suite;
   - Opus integrates; every finding is reworked or gets a driver exception.
5. **Sign-off:** the driver signs off, `dev` moves to `main`, the stable Atrium is reinstalled from `main`, and the move-in starts.

## 11. Open questions for the driver

1. **Workspace presets (§6.2) [D-013, Pedro].** Recommendation: adopt the table as written.
   - Normal allows only file-tool writes contained in the folder, outside git metadata.
   - Trusted allows the remaining Clear parts, including git metadata, but keeps Ask for Unread parts and credential stores.
   - FullAccess is never a default.
2. **`atrium.toml` trust and opt-in automatic checks (§6.3) [D-013, Pedro].** Recommendation: adopt as written.
   - Commands come only from the main checkout.
   - Trust is by the hash of the exact bytes, and runs execute the frozen snapshot.
   - Automatic runs are off until the user turns them on per workspace.
3. **Automatic git reads and filter programs (§5.4) [D-013, Pedro].** Recommendation: turn automatic refresh off for roots that configure filter or diff programs (this includes Git LFS users), and refresh only on the user's click or inside a check run. This is the one exception to "no program runs without a human click or an opt-in", and it is bounded. Suppressing filters during reads instead would need git 2.40's `--attr-source`, and macOS ships 2.39.
4. **Daemon authentication by the app.** Draft 1 proposed it, and Astra agreed it is needed but more than a path check. Recommendation: **defer to M8**, with code signing.
   - A same-user process can already replace Atrium's binaries (`m1.md` §4). A path check adds little until signatures exist.
   - Stage 1's binding of push and merge to previews the daemon recomputes doesn't depend on it.
   - The move-in doesn't need it.

Settled in the text, no longer open (proposals): one root per thread; worktree and branch defaults; the stable Atrium; "done" (removed: `done` = manual); archive keeps the worktree; local merge included.

## Appendix A. Changes since draft 1 (Astra round 1)

| # | Finding | Resolution |
|---|---|---|
| 1 | Shared interfaces unspecified | §2.4–§2.7: full `WorkspaceStore`, `RunRequest`, `RunError`, `RunConfig`, `RunnerConfig`, `ChecksPolicy`, `WorktreeConfig`, `GitConfig` with defaults and errors, plus `ProcessRecorder`. `PolicyInput` and `SessionGateConfig` gain `workspace_id` (§6.2). |
| 2 | Ownership gaps and overlaps | §2.2: one owner per path, including `sessions.rs` (07a), daemon init and recovery (contract call sites, 07a/07b bodies), `hub.rs`, app entry, Settings and rules UI (10), and dependencies (orchestrator at freeze, §2.3). 13a no longer edits protocol sources; 14 owns its report; 15 no longer touches 14's scripts. |
| 3 | Preset contradictions | §6.2: one normative table after rev 4's steps and D-218; canonical containment, moves, symlinks and nested `.git`; Trusted's behaviour is stated consistently (§5.4 points to it); `default_preset` refuses FullAccess and Home. Pedro: §11 question 1. |
| 4 | Automatic git reads run filter programs; privacy claim | §5.4: a table of every operation's executable config surfaces; automatic refresh is off for roots with filter or diff programs (§11 question 3, [D-013]). §6.4 replaces the absolute claim. |
| 5 | Commit commits pre-staged excluded files | §5.4: `git commit --only` with literal pathspecs and `FileId`s; intent-to-add registration undone on failure; `cleaned` reported; listed tests. |
| 6 | Push not bound to the confirmation | §3.2, §5.4: `PreparePush` → `PushPreview` (commit, remote, URL, dest ref), recomputed and compared at `Push`; `<commit>:<dest_ref>`; remote names validated; `Unknown` outcome. |
| 7 | Merge guarantees too strong | `MergePreview` binds both tips; untracked files block; hooks and merge drivers listed with Skip hooks; abort, then a verified `cleaned` flag, never an unconditional "nothing changed". |
| 8 | Worktree path and recovery | §5.2: trusted-ancestor rule (user- or root-owned, not group- or world-writable), `openat` walk, leaf created by Atrium with device and inode persisted in `op`; branch deletion bound to the recorded tip; removal intent persisted. |
| 9 | Shared-folder deletion | Removed the user-chosen path and the Clear button. Managed per-workspace slots under the cache dir, one run per slot; concurrency = slots (D-123 = 1, D-211 = 3). |
| 10 | Checks state machine not implementable | Removed the checks `ThreadState`s, Mark ready and `ReadyForReview`. One stored field (`checks_failed_run`) with a set and clear rule in `finish_run`'s transaction, late results rejected by `(incarnation, turn)`, ranked below `CleanupUnverified`. `next_state` is unchanged. |
| 11 | Passed ≠ current | `ChecksSummary.current` is defined (complete, unchanged endpoints, trusted config, equals the latest tree); the endpoint-only limit is stated; readiness was removed. |
| 12 | Coalescing erases intent; removal conflict | Only queued `AfterTurn` runs supersede each other (`Superseded`, reported); Manual is never replaced; attribution per run; one removal policy (refuse while active). |
| 13 | Trust snapshot, defaults, `prepare`, special cases | §5.3: the frozen `RunConfig` is executed; `may_start` re-checks the trust hash; every default is listed; `prepare` is result 0 with the same lifecycle; refusal table for missing, invalid, untrusted, empty or unknown; fingerprint failure gives `None` and not current. |
| 14 | Process records and unverified cleanup | `processes` keyed per process; `ProcessRecorder` with record-before-wait; reads unrecorded (stated why); structured `cleanup` on runs and terminals; `CleanupUnverified` blocks the worktree until acknowledged. |
| 15 | Terminal cleanup boundary | §5.5: the boundary is the shell's session, enumerated per platform; setsid'd processes are outside (stated); tests for foreground, background and stopped jobs and pipelines; draining moved to 07b. |
| 16 | Stream resync ambiguity | Lag closes the stream; reattach gets a new id; queued frames are discarded after `StreamClosed`; replay is `ESC c` plus the ring from a newline boundary; check logs carry an omitted marker; streams hold their file open across pruning (§4). |
| 17 | Input unbounded; lanes | Terminal input queue cap with `StreamInputDropped`; "input never lost" removed; per-window stream routing in the client (09); control-lane coalescing; frame-by-frame alternation with the worst case stated. |
| 18 | Snapshot and response sizes | Lower caps (§3.9), `MAX_RESPONSE_BYTES` and `MAX_SNAPSHOT_BYTES` with omitted counts; the snapshot carries `ChecksSummary`, not full runs; tested with every limit filled. |
| 19 | UI promises without API | Removed: branch list, commit history, deferred-config notice (now `ConfigState.notices`), shared-folder size and Clear, terminal child status, stored PR URL, worktree focus (`RefreshWorktree` instead). Added: `GetCommitInfo` with `gh` status and hooks. §3.8 lists what isn't carried. |
| 20 | Diff semantics | §3.2: `SinceBase` (owned only, merge-base with `base.commit`) and `Uncommitted` (HEAD, or the empty tree when unborn); `Commit` scope removed; lossless `FileId`; conflicted, binary, symlink and truncation behaviour defined. |
| 21 | Errors, cancellation, deadlines | Long writes are `GitOpId` operations with `GitOpUpdated`; `CancelGitOperation { op_id }`; the error mapping table; every command answers within the bridge's 10 s; stdin exceptions stated; unknown outcome without retries. |
| 22 | Durable vs transient; log lifecycle | §4 lists durable, transient and not kept; recoverable pruning with an orphan sweep; disk-error and read-only behaviour; snapshots exclude logs (stated). |
| 23 | Daemon auth and stable lifecycle | Daemon authentication deferred to M8 (§11 question 4). The stable install is isolated by its own `ATRIUM_HOME` via a launcher, so development runs need no guard and keep default paths; upgrades use M1's flow inside that home. |
| 24 | Performance reproducibility | §8: fixtures, repetitions and start/end points per row; runner overhead on an empty queue; every byte must render; M1's rows (reconnect with 1,000 events, 10-thread streaming, per-launch memory) re-run with workspace and terminal load; Linux (14) and macOS (Pedro) assigned. |
| 25 | Move-in readiness in the task graph | M2S1-01 is a go/no-go readiness gate; M2S1-16 owns adapter changes; 07a depends on 06; the rehearsal uses tag `m2s1-rc<N>`, and `main` is installed only after sign-off. |
