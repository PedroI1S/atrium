# M2 stage 1 contracts (move-in)

Status: **frozen 2026-12-13 (draft 8, D-245).** Changes go through `change-requests.md`. Draft 7 was approved by rodrigo on 2026-12-08 (D-222); draft 8 applies D-245 and CR-27 (Appendix B), and Astra approved it in round 3 with no findings. Written by an Opus 5.5 orchestrator subagent under rodrigo's go (D-221). Amended at contract-code review round 1 (`docs/agents/reviews/M2S1-contract-code-round1.md`): workspace policy scopes and `PolicyInput` fields frozen with fail-closed handling, `ConfigFile`/`StreamOpened`/update payload names and four limits recorded, `protocol.ts` regenerated at freeze, stub ownership for UI, installer and bridge tests (§2, §3.4, §3.7, §5, §8).
- **Reviews:** Astra reviewed drafts 1 to 7 (`reviews/M2-stage1-contract-round{1,…,7}.md`): rework four times (25, 25, 14 and 5 findings), approve with fixes twice (1 finding each), then **approve, no findings** (round 7).
- **Method (since draft 3).** The contract freezes only four things:
  - (a) interfaces that cross task boundaries;
  - (b) safety and security promises, each one with its test;
  - (c) ownership of every path;
  - (d) numeric limits and performance rows.

  Behaviour inside one task's paths is no longer described in prose. It is a numbered acceptance requirement in that task (§8). Conveniences that the move-in doesn't need were cut further.
- Appendix A maps the round 6 finding to its resolution (earlier maps: drafts 3–6, `b114e02`, `4479cb2`, `3e8bc23`, `1d267d2`).
- **Freeze conditions (§8), met:** Astra approved draft 8 and the contract code. The items marked **[D-013]** (S1, S2, S16) were adopted by rodrigo (D-245) and confirmed by Pedro (D-P002). S16's macOS demonstration gates M2S1-18, not the freeze. After the freeze, changes go through `change-requests.md`.

**Builds on:** D-011, D-012/D-044, D-045, D-046, D-120, D-123/D-211, D-195, D-200/D-202, D-218 to D-220, rev 4 (`m1-policy-rev4.md`) and M1's process supervision (`atrium_host::supervise`, `m1.md` §10). **(proposal)** marks a choice PLAN doesn't make.

## 1. Scope

**Stage 1 delivers** (D-195):
1. Git folders as workspaces.
2. Threads (Claude Code or Codex) in a new worktree and branch, in the main checkout, or in an existing worktree.
3. Checks from a trusted `atrium.toml`, run by hand or (opt-in) after each turn, one run per shared build folder (D-123).
4. A changes view and a terminal.
5. Commit of selected files, push of the current branch, an optional `gh` PR, and a local merge into the main checkout.
6. M1's inbox, approvals and rules for all of the above.
7. The models' thinking in the transcript (D-243, CR-27).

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
- **Cut for the move-in** (rounds 1–3):
  - Mark ready, thread states driven by checks, and a "current" verdict for check results;
  - single-commit diffs, a branch list, PR title defaults, hook lists in previews;
  - any **automatic** git read: Atrium reads repository content only when the user acts (S9);
  - terminal scrollback replay;
  - a "Skip hooks" option;
  - user-chosen build folders and their Clear button;
  - stored PR URLs;
  - pushing to a remote with more than one URL, or one whose URL git would rewrite again (S4);
  - the cloud-sync folder notice.
- **Never in stage 1:** force-push, amend, partial-hunk staging, stash, switching branches in a worktree, submodules, Git LFS.

## 2. Ownership and dependencies

**How ownership works.**
- **Contract files** (§3) are frozen declarations written by the orchestrator at freeze.
- **Stub bodies and test stubs.** Each function body there is stubbed `unimplemented!("M2S1-xx")`, and that body belongs to the named task. Each test stub is `#[ignore = "M2S1-xx"]`, and its body belongs to that task.
- **Exclusive paths.** No other path is shared: each one below has exactly one owner.

| Path | Owner |
|---|---|
| `crates/atrium-protocol/src/{workspace,git,checks,terminal}.rs` (new), `thread.rs`, `policy.rs`, `wire.rs`, `limits.rs`, `lib.rs`; `crates/atrium-git/src/lib.rs` and `crates/atrium-checks/src/lib.rs` declarations; `crates/atrium-host/src/{lib.rs (mod pty), pty.rs declarations, supervise.rs and peer.rs new items' declarations}`; `crates/atrium-checks/tests/fixtures/**` (§3.7); `crates/atrium-core/src/lib.rs`; `crates/atrium-core/src/policy/gate.rs` `SessionGateConfig` fields and the `PolicyInput` wiring only; in `policy/**`, the fail-closed arms for the new `RuleScope`/`RememberScope` variants and `PolicyInput`'s Home defaults at existing construction sites (behaviour is M2S1-06's); `crates/atrium-protocol/bindings/protocol.ts` regenerated at freeze (*); `crates/atrium-core/schema/0002_workspaces.sql` (the DDL; applying and testing it is M2S1-05's); daemon skeleton: `commands.rs` arms, `lib.rs` init/recovery call sites, `hub.rs` notification kind; root `Cargo.toml`/`Cargo.lock`, the daemon's dependencies on the new crates; `app/package.json`/`pnpm-lock.yaml`; mechanical `app/src` updates for new enum variants; every `m2s1_*` test stub (Rust `#[ignore = "M2S1-xx"]`, vitest `test.todo`, Python `unittest.skip("M2S1-xx")`) | orchestrator (contract) |
| `crates/atrium-git/**` (bodies, tests) | M2S1-02 |
| `crates/atrium-checks/**` (bodies, tests; not the fixtures) | M2S1-03 |
| `crates/atrium-host/src/pty.rs` bodies, `supervise.rs` new items' bodies (except `CancelToken`, `wait_exited`, `request_stop`, `wait_group_exited` and `spawn_recorded`: contract code, CR-29 and CR-33), the internals needed to cancel abandoned scans in `wait_group_exited` and to identify just-exited, unreaped children on macOS, unit tests for those two fixes in `supervise.rs` (#35), `crates/atrium-host/tests/m2s1_{pty,supervise}.rs` | M2S1-04 |
| `crates/atrium-core/src/store/**` (including the migration's registration), `tests/m2s1_store*.rs` | M2S1-05 |
| `crates/atrium-core/src/policy/**` (except `SessionGateConfig` fields), `tests/m2s1_policy*.rs`; `ApprovalLedger::resolve`'s signature in `crates/atrium-core/src/lib.rs` and its call sites; in `crates/atrium-daemon/src/commands.rs`, the `ResolveApproval` arm's remember scope and `create_rule`'s scope check, with their tests; in any crate, the tests and comments that D-P003 and D-P005 change; the hard-deny scope note in `app/src/ui/Security.tsx` and its test | M2S1-06 |
| `crates/atrium-core/src/attention/**`, `tests/m2s1_attention.rs` | M2S1-08 |
| `crates/atrium-daemon/src/{workspaces,worktrees,git_ops,checks,blocks}.rs`, `sessions.rs`, their arms' and recovery bodies, `hub.rs` posting, `tests/m2s1_{workspaces,worktrees,git,checks,sessions,recovery}.rs` | M2S1-07a |
| `crates/atrium-daemon/src/{streams,terminals}.rs`, `codec.rs`, `conn.rs`, `server.rs` (handshake; **from M2S1-19 when it merges**), their arms' and recovery bodies, `tests/m2s1_{streams,terminals}.rs` | M2S1-07b |
| `crates/atrium-client/**`, `app/src-tauri/src/{lib.rs,bridge.rs,streams.rs,upgrade.rs}`, `app/src-tauri/tests/m2s1_bridge.rs`, `crates/atrium-host/src/peer.rs` new items' bodies, `crates/atrium-host/tests/m2s1_daemon_peer.rs`, `app/src/daemon/{client,reduce}.ts` and tests | M2S1-09 |
| `app/src/{App.tsx,index.tsx,state.ts}`, `app/src/workspace/**`, `app/src/chat/rule-form.ts`, `app/src/ui/{Sidebar,ContextPanel,Settings,Security,RulesList,RuleEditor}.tsx` and tests | M2S1-10 |
| `app/src/changes/**` | M2S1-11 |
| `app/src/{terminal,checks}/**` (except `m2s1_adversarial*`), `app/src/ui/InboxCard.tsx`, `app/src/chat/inbox.ts` | M2S1-12 |
| `crates/atrium-protocol/{bindings/protocol.ts,examples/export-ts.rs,tests/**}` (*) | M2S1-13a |
| `crates/atrium-{daemon,core}/tests/m2s1_adversarial*.rs`, `app/src/terminal/m2s1_adversarial.test.ts` (hostile S11), `app/scripts/test_m2s1_adversarial_install.py` (hostile S17) | M2S1-13b |
| `app/scripts/{startup_bench,linuxmem,stream_bench}.py` (workspace load), new `app/scripts/{terminal_bench,diff_bench,worktree_bench,checks_bench}.py` and their `test_*.py`, `app/scripts/test_m2s1_perf_rows.py`, `app/src/{stream-bench,m2s1-bench}.ts`, `crates/atrium-daemon/examples/{perf,m2s1_perf}.rs`, `docs/spikes/M2S1-perf.md` | M2S1-14 |
| `atrium.toml`, `scripts/install-stable`, `app/scripts/{m2s1_demo,test_m2s1_demo,test_install_stable}.py`, `app/src/m2s1-demo.ts`, `docs/demos/M2S1-demo.md` | M2S1-15 |
| paths named in M2S1-01's accepted report (assigned by the orchestrator before "go"; a contract change there is a CR) | M2S1-16 |
| `crates/atrium-agents/**` (including the `Normalizer` trait, `fixture.rs` and `tests/m2s1_thinking.rs`); `fixtures/agents/**`: new recordings, and existing `*.events.json` expected outputs (requirement 6); `app/src/chat/{transcript.ts,transcript.test.ts,m2s1_thinking.test.ts}`, `app/src/ui/Transcript.tsx` and its styles. The agent paths assigned to M2S1-16 transfer to it when this task merges | M2S1-17 |
| S16 on macOS, **transferred from M2S1-09 when it merges:** `MACOS_DAEMON_CHECK`, the macOS arms of `peer.rs`'s new items (including the private `DaemonPin`), and the macOS rows of `crates/atrium-host/tests/m2s1_daemon_peer.rs`. On both systems: `own_daemon` and the removal of `own_install`; in `crates/atrium-client/src/lib.rs` `PeerCheck`, `CheckedPeer`, `CheckError` and `unverified`; `crates/atrium-client/src/connection.rs` (**from M2S1-19 when it merges**); `app/src-tauri/src/upgrade.rs`; in `app/src-tauri/src/bridge.rs` how the client is started, `daemon_executable` and `start_daemon_hook`; `crates/atrium-client/tests/m2s1_client.rs` and `app/src-tauri/tests/m2s1_bridge.rs`, their fixtures included; new `crates/atrium-host/tests/m2s1_daemon_peer_hostile_macos.rs` | M2S1-18 |
| `atriumd`'s rules 1 to 3 for S16's step 7: `crates/atrium-daemon/src/main.rs`; `crates/atrium-daemon/src/server.rs` (**then M2S1-07b's**); in `crates/atrium-daemon/src/lib.rs`, only the bounds on connections without a place (`MAX_REFUSALS`, `max_refusals`, `refusals`, the separate bound for the waiting app, and `refusals_in_flight`); new `crates/atrium-daemon/tests/m2s1_step7.rs`, in `tests/socket.rs` the tests of those bounds, and in `crates/atrium-daemon/Cargo.toml` the dev-dependency on `atrium-host`'s `test-support`; in `crates/atrium-host/src/process.rs`, `drop_inherited_sockets` with its tests, which #61 then calls from the app's `main`; in `crates/atrium-client/src/connection.rs` (**then M2S1-18's**), `ANSWER_TIMEOUT` and the tests that compare it with `APP_PLACE_WAIT` | M2S1-19 |
| `atriumd`'s rule 4 for S16's step 7: `without_sockets` in `crates/atrium-host/src/inherit.rs`, with `DescriptorList` moved there from `pty.rs`; its use in `spawn_recorded` (`crates/atrium-host/src/supervise.rs`), in the two version queries of `crates/atrium-agents/src/{claude,codex}/adapter.rs` (not while M2S1-16 has these files) and in `CommandNotifier` (`crates/atrium-daemon/src/upkeep.rs`), with their unit tests; new `crates/atrium-host/tests/m2s1_own_connections.rs` | M2S1-20 |
| #68's declarations and bodies after M2S1-02, 03 and 04: in `crates/atrium-host/src/supervise.rs` `ProcessRecorder::start`; in `crates/atrium-git/**` and `crates/atrium-checks/**` the runners' use of it; in `crates/atrium-git/**` `OwnedTree`, `BranchDelete`, the marks and the changed signatures; all with their tests. The recorders in `atrium-daemon` belong to M2S1-07a, and the terminals' use of `start` to M2S1-07b | #68 (rodrigo) |
| `spikes/m2s1-orchestrator/**`, `docs/spikes/M2S1-01-orchestrator.md` | M2S1-01 |

(*) **`protocol.ts` at freeze** (D-222, contract code review round 1, finding 9): the contract code regenerates `bindings/protocol.ts` from the frozen declarations, so `scripts/check-protocol-ts` passes from the freeze on. M2S1-13a keeps the file afterwards: the comprehensive exports (types no command or message names yet, such as `ConfigFile` and `StreamOpened`) and the serde-shape tests.

**Dependencies.**
- Direction (as in M1, plus the two new crates): `atrium-protocol` ← `atrium-host` ← {`atrium-git`, `atrium-checks`}; `atrium-host` ← `atrium-agents` ← `atrium-core`; `atrium-daemon` depends on all of them. `atrium-core` depends on neither new crate.
- `atrium-host` can't use `atrium_agents::BoxFuture`, so it gets its own identical alias, `atrium_host::BoxFuture`. The new crates use only workspace dependencies already in the lock file (`tokio`, `serde`, `serde_json`, `thiserror`, `sha2`, `libc`), plus `toml` for `atrium-checks`.
- Added at freeze:
  - Rust: `toml` with `preserve_order` (MIT/Apache-2.0). `portable-pty` was dropped (CR-31): `atrium_host::pty` calls the system directly;
  - npm: `@xterm/xterm`, `@xterm/addon-webgl`, `@xterm/addon-fit`, and `@codemirror/{view,state,language,lang-rust,lang-javascript,lang-markdown,lang-json}` (all MIT).
- Added by CR-32 (D-251), both already in the lock file: `rustix` (MIT/Apache-2.0; features `fs` and `process`) and `tempfile` (MIT/Apache-2.0), for `atrium-git`.
- Anything else is a CR. `unsafe` stays limited to `atrium-host` and `app/src-tauri/src/macos.rs`.

## 3. Frozen interfaces

Rules for the types below:
- **Protocol types** (§3.1–3.4, including `CheckDef` and `RunConfig`) are `Serialize`/`Deserialize`, with `specta::Type` behind `ts`, as in M1.
- **Persisted records** (§3.6, and `ProcessOwner`, `ProcessIdentity`, `KernelId`, `WorktreeOp`, `LeafId` inside them) are `Serialize`/`Deserialize` (stored as JSON columns where they aren't plain columns), without `specta`.
- **Runtime types** are neither: `CancelToken`, `GitCtx`, `Repo`, `RepoInfo`, `OwnedTree`, `BranchDelete`, `WorktreeEntry`, `PushSpec`, `MergeSpec`, `GitError`, `PtySpec`, `Pty`, `DaemonInstall`, `OwnDaemon`, `VerifiedDaemon`, `BeforeHello`, `StandardSockets`, `RunnerConfig`, `RunRequest`, `StartDecision`, `RunError`, `AtriumToml`, `WorktreeConfig`, `Runner` and the traits.
- Enums with data use `#[serde(tag = "type", rename_all = "snake_case")]`.
- Ids are transparent strings: a prefix plus 16 lowercase hex digits from a CSPRNG. The prefixes are `ws_`, `rt_`, `wt_`, `run_`, `term_`, `op_`, `blk_` and `pv_`.

### 3.1 Protocol: workspaces, worktrees, blocks (`workspace.rs`)

```rust
pub struct WorkspaceSummary { pub workspace_id: WorkspaceId, pub name: String, pub roots: Vec<RootSummary>, pub settings: WorkspaceSettings, pub created_at_ms: u64, pub updated_at_ms: u64 }
pub struct RootSummary { pub root_id: RootId, pub path: String, pub config: ConfigState, pub omitted_worktrees: u32 }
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
    pub base: Option<BaseRef>,                               // Owned: from creation; Main/Discovered: SetWorktreeBase or the default (S18)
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
pub enum BlockedResource { Worktree { worktree_id: WorktreeId }, Root { root_id: RootId }, Slot { workspace_id: WorkspaceId, slot: u32 },
    Path { path: String } /* a probe before the root was registered: AddWorkspace/AddRoot of that path refuse */ }
pub enum BlockKind {
    CleanupUnverified { message: String },   // acknowledgeable
    LockFile { path: String },               // clears only when a refresh finds the file gone
    MergeResidue { op_id: GitOpId, message: String },  // acknowledgeable
}
```

### 3.2 Protocol: git (`git.rs`)

```rust
pub struct GitSummary { pub changed_files: u32, pub additions: u32, pub deletions: u32, pub untracked: u32, pub conflicted: u32,
    pub ahead_of_base: Option<u32>, pub upstream: Option<UpstreamStatus>, pub operation: Option<GitOperation>,
    pub overflow: bool /* status output passed MAX_GIT_OUTPUT_BYTES: counts are lower bounds */, pub computed_at_ms: u64 }
pub struct UpstreamStatus { pub name: String, pub ahead: u32, pub behind: u32 }  // local refs only; never fetches
pub enum GitOperation { Merge, Rebase, CherryPick, Revert, Bisect }
pub enum DiffScope { SinceBase, Uncommitted }
pub enum DiffContext { Lines { n: u32 }, Full }                           // n ≤ 100
#[serde(transparent)] pub struct FileId(pub String);                       // lowercase hex of the path bytes, relative
pub struct DiffSummary { pub scope: DiffScope, pub from_commit: Option<String>, pub files: Vec<DiffFile>, pub omitted_files: u32, pub additions: u32, pub deletions: u32 }
pub struct DiffFile { pub id: FileId, pub path: String, pub old_id: Option<FileId>, pub old_path: Option<String>, pub status: FileStatus,
    pub additions: u32, pub deletions: u32, pub binary: bool, pub too_large: bool, pub symlink: bool }
pub enum FileStatus { Added, Modified, Deleted, Renamed, TypeChanged, Untracked, Conflicted }
pub struct FileDiff { pub id: FileId, pub hunks: Vec<Hunk>, pub truncated: bool, pub truncated_lines: u32 }   // S14: cut by serialized size
pub struct Hunk { pub old_start: u32, pub old_lines: u32, pub new_start: u32, pub new_lines: u32, pub header: String, pub lines: Vec<DiffLine> }
pub struct DiffLine { pub kind: LineKind, pub old_no: Option<u32>, pub new_no: Option<u32>, pub text: String, pub cut: bool }  // text ≤ MAX_DIFF_LINE_BYTES
pub enum LineKind { Context, Added, Removed, NoNewlineMarker }
pub struct CommitInfo { pub author: String, pub head: Option<String>, pub branch: Option<String>, pub operation: Option<GitOperation>, pub gh_installed: bool }
pub struct CommitRequest { pub files: Vec<FileId>, pub message: String, pub expected_head: Option<String> /* None = unborn; checked under the write lock (S3) */ }
#[serde(transparent)] pub struct PreviewId(pub String);
pub struct PushPreview { pub preview_id: PreviewId, pub branch: String, pub commit: String, pub remote: String,
    pub url_display: String /* userinfo removed */, pub dest_ref: String, pub remote_tip: Option<String>, pub commits: Option<u32>, pub expires_at_ms: u64 }
pub enum MergeMode { NoFf, FfOnly }
pub struct MergePreview { pub preview_id: PreviewId, pub branch: String, pub branch_commit: String, pub into: String, pub into_commit: String,
    pub main_worktree_id: WorktreeId, pub mode: MergeMode, pub blockers: Vec<String> /* ≤ MAX_BLOCKERS */, pub omitted_blockers: u32, pub expires_at_ms: u64 }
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
    Conflict { paths: Vec<String> /* ≤ MAX_CONFLICT_PATHS */, omitted: u32, cleaned: bool },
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
pub struct CheckDef { pub name: String, pub command: String, pub timeout_s: u32 }
pub struct RunConfig { pub sha256: String, pub checks: Vec<CheckDef>, pub prepare: Option<CheckDef>, pub fail_fast: bool, pub env: Vec<(String, String)> }
pub enum CheckTrigger { Manual, AfterTurn { thread_id: ThreadId, incarnation: u32, turn: u32 } }
pub enum CheckRunState { Queued, Running { position: u32 }, Finished { outcome: RunOutcome } }
pub enum RunOutcome { Passed, Failed, Cancelled, Superseded { by: CheckRunId }, Interrupted, Error { message: String } }
pub struct CheckRunSummary { pub run_id: CheckRunId, pub seq: u64, pub workspace_id: WorkspaceId, pub worktree_id: WorktreeId, pub thread_id: Option<ThreadId>,
    pub trigger: CheckTrigger, pub state: CheckRunState, pub results: Vec<CheckResult>, pub complete: bool, pub config_sha256: String,
    pub slot: Option<u32>, pub changed_during_run: Option<bool>, pub cleanup: Option<Cleanup>,
    pub queued_at_ms: u64, pub started_at_ms: Option<u64>, pub finished_at_ms: Option<u64> }
pub struct CheckResult { pub name: String, pub status: CheckStatus, pub duration_ms: Option<u64>, pub output_bytes: u64, pub dropped_bytes: u64, pub log_error: bool }
pub enum CheckStatus { Pending, Running, Passed, Failed { exit_code: Option<i32>, signal: Option<i32> }, TimedOut, Cancelled, Skipped, Error { message: String } }
pub struct CheckRunList { pub runs: Vec<CheckRunSummary> /* every active run of the worktree, then ≤ CHECK_RUNS_KEPT_PER_WORKTREE finished, newest first */ }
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
- **`policy.rs`:** `RuleScope::Workspace { workspace_id }` and `RememberScope::Workspace`. Precedence: thread, then workspace or Home, then global. Home threads are offered Home, workspace threads Workspace; any other pairing is `Invalid`. The daemon checks the pairing and turns the `RememberScope` into a `RuleScope` from the thread's `Location`; `ApprovalLedger::resolve` takes `remember: Option<RuleScope>`, because the ledger doesn't know a thread's workspace. Until M2S1-06, a Workspace rule never matches, and the daemon refuses to create one or to remember with `RememberScope::Workspace` (fail closed).
- **`agent.rs`** (CR-27): `AgentEvent::MessageCompleted` gains `#[serde(default, skip_serializing_if = "Option::is_none")] elapsed_ms: Option<u64>`.
  - It is set only for `MessageKind::Reasoning`, as the block's end minus its start.
  - **Clock:** both are observation times, taken once when the adapter reads the provider's record, monotonic within an incarnation, and handed to the normalizer with the record. A normalizer never reads a clock. Replaying a recording uses the recorded times, so it always gives the same events.
  - **Start:** the first record that names the block. **End:** the record that completes it, or the turn's or session's end, whichever comes first.
  - **Interleaved blocks** are timed separately, by `message_id`. A new incarnation starts with no open block.
  - **Unknown:** when no record before the completion named the block, or when the daemon closes an open message after a crash, `elapsed_ms` is `None`. It is never guessed and never 0 in place of unknown.
  - A reasoning block whose text the provider doesn't expose is one `MessageCompleted` with `Inline { text: "" }` and `elapsed_ms` set, with no delta before it. A reasoning message with neither text nor time is never emitted.
  - The store, the client cache and the JSONL export keep the field. Events stored before this change read back as `None`.
  - The Markdown export writes the time in the heading, `### Reasoning (4.2 s)`, also for a block with no text. Without a time the heading is M1's.
- **`wire.rs`:** `PROTOCOL_VERSION = 3`.
  - `StartThread` gains `#[serde(default)] location: LocationRequest`.
  - `Hello` gains `#[serde(default)] replace: Option<StopMode>` (`StopMode { WhenIdle, Now }`, S16). From protocol 3 on, `Hello`'s `protocol_version`, `role` and `replace` and all of `Incompatible` keep their shape in every later version.
  - `ClientMessage::SubscribeWorkspaces { request_id }` answers `{}` and then streams the snapshot as ordinary updates, one item per message: every `WorkspaceUpdated`, `WorktreeUpdated`, `TerminalUpdated`, `BlockUpdated`, and `GitOpUpdated` (running ops and the last one per worktree), then `WorkspacesSynced`. They are produced under the hub's lock, so no update is lost or reordered around them. Updates follow.
  - Every new command needs `HumanControl`.

```rust
pub enum LocationRequest { #[default] Home, Existing { worktree_id: WorktreeId }, NewWorktree { workspace_id: WorkspaceId, root_id: RootId, name: String, base: Option<String> } }
// Commands (Value in comments). Each answers within COMMAND_DEADLINE (S14).
AddWorkspace { name: Option<String>, roots: Vec<String> }                    // WorkspaceSummary
UpdateWorkspace { workspace_id, name: Option<String>, settings: Option<WorkspaceSettings> } // WorkspaceSummary
AddRoot { workspace_id, path: String } / RemoveRoot { workspace_id, root_id } / RemoveWorkspace { workspace_id }
GetConfig { workspace_id, root_id }                                         // ConfigFile { text: Option<String>, sha256: Option<String>, state: ConfigState }: the complete file (S14)
TrustConfig { workspace_id, root_id, sha256: String }                       // ConfigState
RefreshWorktree { worktree_id }                                             // WorktreeSummary (S9)
AcknowledgeBlock { block_id }
CreateWorktree { workspace_id, root_id, name: String, base: Option<String> } // WorktreeSummary (Creating)
RemoveWorktree { worktree_id, discard_changes: bool, branch: BranchDeletion } // BranchDeletion = Keep | IfMerged | Force
SetWorktreeBase { worktree_id, base: String }                              // WorktreeSummary (S18)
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
CancelCheckRun { run_id } / ListCheckRuns { worktree_id }                   // CheckRunList
OpenCheckOutput { run_id, position: u32 }                                   // StreamOpened { stream_id: u32 }
OpenTerminal { worktree_id, thread_id: Option<ThreadId>, cols: u16, rows: u16 } // TerminalSummary
AttachTerminal { terminal_id, cols: u16, rows: u16 }                        // StreamOpened { stream_id: u32 }
ResizeTerminal { terminal_id, cols, rows } / DetachStream { stream_id: u32 } / CloseTerminal { terminal_id }
// Server messages (control lane): WorkspaceUpdated { workspace: WorkspaceSummary }, WorkspaceRemoved { workspace_id },
// WorktreeUpdated { worktree: WorktreeSummary }, WorktreeRemoved { worktree_id }, BlockUpdated { block: Block }, BlockRemoved { block_id },
// CheckRunUpdated { run: CheckRunSummary }, GitOpUpdated { op: GitOpSummary }, TerminalUpdated { terminal: TerminalSummary }, WorkspacesSynced,
// StreamClosed { stream_id, reason: StreamEnd }, StreamInputDropped { stream_id, bytes: u64 }.
// ConfigFile is in workspace.rs, StreamOpened in terminal.rs.
// RemoveRoot / RemoveWorkspace answer Busy or Blocked while S13's removal rule refuses them.
// ErrorCode additions: UnknownTarget, Precondition, GitFailed, Untrusted, LimitReached, Busy, Blocked, DeadlineExceeded.
```

**Stream frames.**
- `FrameKind::Stream` frames carry at most `STREAM_FRAME_BYTES` either way.
- The daemon numbers streams per connection and never reuses a number.
- After `StreamClosed`, no frame of that stream is sent.
- A client may write only to a terminal stream it attached. A frame on an unknown or closed stream is dropped. A frame on a check stream, or over the size limit, closes the connection.

### 3.5 Crate interfaces used by another task

```rust
// atrium_host::supervise (new items; M1's spawn_group / terminate / kill_recorded keep their signatures)
/// What the kernel gives to one process only, and what that process keeps when it runs another program (#117; the rule is in `m1.md` §10).
/// `ProcessIdentity` gains `#[serde(default, skip_serializing_if = "Option::is_none")] pub kernel_id: Option<KernelId>`. Only `spawn_group`,
/// `spawn_recorded` and `Pty::spawn` fill it, while the child is unreaped; if the number can't be read, it is `None` and the spawn still succeeds.
/// `None` also in an older record, and where the system has no such number. `identify` always leaves it `None`: whoever writes a newer `identify`
/// over a record must copy the record's `kernel_id` into it, or the write erases it; whoever compares the two must leave the field out.
pub struct KernelId { pub boot: String /* Linux `boot_id`, macOS `kern.bootsessionuuid` */, pub number: u64 /* macOS `p_uniqueid`; Linux 6.9 or later, 64-bit: the inode of a pidfd */ }
pub struct ProcessId(pub i64);
#[derive(Clone, Default)] pub struct CancelToken(/* Arc<tokio::sync::watch::Sender<bool>> */);
impl CancelToken { pub fn cancel(&self); pub fn is_cancelled(&self) -> bool; pub async fn cancelled(&self); }
// CR-29. Neither reaps the leader, so S13 holds: `terminate` must still follow.
pub struct LeaderExit { pub exit_code: Option<i32>, pub signal: Option<i32> }   // both None: exited in a way the system didn't report
pub async fn wait_exited(child: &SupervisedChild) -> io::Result<LeaderExit>;     // safe to drop; select it against a deadline, a cancel or the output
pub fn request_stop(child: &SupervisedChild) -> io::Result<()>;                  // SIGTERM to the group; an exited group isn't an error
// CR-33: `spawn_group` for a caller with a recorded intent. Clear the record only if `cleanup` is `Verified` (no process was started); otherwise `unverified`.
pub struct SpawnFailure { pub error: io::Error, pub cleanup: Cleanup }
pub fn spawn_recorded(command: tokio::process::Command) -> Result<SupervisedChild, SpawnFailure>;
pub async fn wait_group_exited(child: &SupervisedChild) -> io::Result<()>;       // no member alive; never early; late or never when it can't be sure (doubt counts as alive), so always give it a deadline; safe to drop. `terminate`'s grace covers only the leader
pub enum ProcessOwner { Git { op: Option<GitOpId>, root: Option<RootId> /* None: probe of `path` before registration */, worktree: Option<WorktreeId>, path: PathBuf }, CheckRun { run: CheckRunId, worktree: WorktreeId, slot: u32 }, Terminal { terminal: TerminalId, worktree: WorktreeId } }
pub trait ProcessRecorder: Send + Sync {
    /// Durable before return. Called BEFORE spawn: a crash after it and before `confirm` leaves a row with no identity (S13).
    fn intent(&self, owner: &ProcessOwner) -> BoxFuture<'_, Result<ProcessId, String>>;
    /// The last decision, right before the process starts (#68). `cleanup` is true only for a process that undoes or verifies a write
    /// which this call has already begun; everything else passes false. Either runs `spawn` exactly once, on this thread, and answers
    /// true, or never runs it and answers false: then nothing was started, and the caller clears the row. What the implementation
    /// closes is closed for good when its closing returns: no `spawn` is running then, and none runs later.
    /// Synchronous and short: it looks at no disk, and its own lock is a leaf, never held while calling into a runner. Several may
    /// run at once, and one waits only for a closing. `spawn` only starts the process.
    fn start(&self, id: ProcessId, cleanup: bool, spawn: &mut dyn FnMut()) -> bool;
    fn confirm(&self, id: ProcessId, identity: &ProcessIdentity) -> BoxFuture<'_, Result<(), String>>;
    /// Only after `terminate` returned a verified-empty group (or session), or a failed `spawn_recorded` said `Verified` (CR-33).
    fn clear(&self, id: ProcessId) -> BoxFuture<'_, ()>;
    /// Cleanup couldn't be verified. One store transaction adds the S13 blocks and retires the row
    /// (`process_retire_unverified`): the blocks now carry the uncertainty, and nothing recreates it on restart.
    fn unverified(&self, id: ProcessId, message: &str) -> BoxFuture<'_, ()>;
}

// atrium_host::pty
pub struct PtySpec { pub program: PathBuf, pub args: Vec<OsString>, pub cwd: PathBuf, pub env: Vec<(OsString, OsString)>, pub cols: u16, pub rows: u16 }
pub struct Pty { pub identity: ProcessIdentity }           // the shell: session leader
impl Pty {
    pub fn spawn(spec: PtySpec) -> io::Result<(Pty, PtyReader, PtyWriter)>;   // PtyReader: AsyncRead, PtyWriter: AsyncWrite
    pub fn resize(&self, cols: u16, rows: u16) -> io::Result<()>;
    /// CR-30. The shell's exit, without reaping it: `close` must still follow, and may be called while this is pending. Safe to drop.
    pub fn wait_exited(&self) -> BoxFuture<'static, io::Result<LeaderExit>>;
    /// SIGHUP then SIGKILL every member of the session, re-enumerating until empty or GROUP_DRAIN_TIMEOUT; also after natural exit.
    pub fn close(&mut self, grace: Duration) -> BoxFuture<'_, Cleanup>;
}
/// Recovery: `kill_recorded`'s rules with the session in place of the group.
pub fn kill_recorded_session(recorded: &ProcessIdentity) -> Cleanup;
/// CR-30. The passwd entry's shell (S10). An empty field is `/bin/sh` (passwd(5)); no entry, or a relative path, is an error. Blocks.
pub fn login_shell() -> io::Result<PathBuf>;

// atrium_host::peer (new; S16). M1's verify_app_peer is unchanged.
pub enum DaemonInstall { Dev { dir: PathBuf }, Stable { root: PathBuf } }
pub struct VerifiedDaemon { pub pid: u32, pub executable: PathBuf, pub identity: ProcessIdentity /* + the pidfd (Linux) or audit token (macOS), kept */ }
#[cfg(target_os = "linux")]
impl VerifiedDaemon { pub fn signal(&self, sig: i32) -> io::Result<()>; }   // pidfd_send_signal only; ESRCH once it has exited. No macOS signal (S16)
pub fn verify_daemon_peer(stream: &tokio::net::UnixStream, install: &DaemonInstall) -> Result<VerifiedDaemon, PeerError>;
#[cfg(target_os = "macos")]
impl VerifiedDaemon {
    pub fn before_hello(&self, stream: &tokio::net::UnixStream) -> Result<BeforeHello, PeerError>;   // step 7, the last thing before `Hello` is written; nothing was read from `stream` yet
    pub fn after_reply(&self, stream: &tokio::net::UnixStream) -> Result<(), PeerError>;             // step 7, on the same stream, once the first frame is read whole, before any use of it
    pub fn is_same_process(&self, other: &VerifiedDaemon) -> bool;   // the same pid, and no `exec` in between: the two tokens are equal. `identity` alone doesn't show an `exec` of the same file
}
#[cfg(target_os = "macos")]
pub enum BeforeHello { Ready, Closed }   // Closed: unreachable, not a failed check
pub const LINUX_DAEMON_CHECK: bool; pub const MACOS_DAEMON_CHECK: bool; pub const fn daemon_check_active() -> bool; // S16's interim rule
// PeerError gains Unsupported: macOS only, while MACOS_DAEMON_CHECK is false; and Closed: only from after_reply, for ENOTCONN. It is a refusal (T3)
/// This app's own daemon, both from one look at the app's own path. `executable` is `atriumd` next to the app's file, in every kind of install.
pub struct OwnDaemon { pub install: DaemonInstall, pub executable: PathBuf }
pub fn own_daemon() -> io::Result<OwnDaemon>;   // M2S1-18. Until then own_install() -> io::Result<DaemonInstall>, which it removes

// atrium_host::process and ::inherit (S16, "What `atriumd` does for step 7")
#[cfg(target_os = "macos")]
pub enum StandardSockets { Replace /* atriumd: a socket on 0, 1 or 2 becomes /dev/null */, Keep /* the app: it stays (`m1.md` §4, rule 4; #61) */ }
/// Rule 3. The first thing in `main`, while there is one thread. Closed standard streams become /dev/null, inherited sockets above 2 are closed.
/// Every open descriptor is looked at, however high its number. `Err` if any of it couldn't be done: the program must then exit without output.
#[cfg(target_os = "macos")]
pub fn drop_inherited_sockets(standard: StandardSockets) -> io::Result<()>;
/// Rule 4. On macOS the child marks every socket above 2 close-on-exec, between `fork` and `exec`; if it can't look at all of them, the program doesn't
/// start. Descriptors that aren't sockets stay as they are, so `inherit` still works. On other systems it does nothing: sockets are close-on-exec from birth.
pub fn without_sockets(command: &mut tokio::process::Command) -> io::Result<()>;

// atrium-git. Every process: ProcessRecorder.intent(ctx.owner) → start(spawn_recorded) → confirm → terminate (S13); never a direct reap.
// `start` answering false is `Cancelled { cleaned }`: true if no earlier process of the call changed anything (no cleanup is tried then), or what it changed was undone.
// The caller (the daemon) holds the root write lock (S3) for every method marked W, until the future has ended: to stop one, cancel its token
// and await it. A dropped future acts as a cancel, but its cleanup goes on without the caller, and so without the lock (CR-38).
pub const GIT_MIN_VERSION: (u32, u32) = (2, 39);
pub struct GitCtx { pub owner: ProcessOwner, pub deadline: Instant, pub cancel: CancelToken }
pub struct Repo { pub main: PathBuf /* canonical main worktree */, pub common_dir: PathBuf }
pub struct RepoInfo { pub repo: Repo, pub is_main: bool, pub version: (u32, u32, u32), pub head: Option<String>, pub branch: Option<String> }
/// S7: what a folder must show before Atrium deletes it.
pub struct OwnedTree<'a> { pub ino: u64 /* LeafId's */, pub mark: &'a str }
pub enum BranchDelete { Deleted, Missing /* no ref has this name */, NotMerged /* `if_merged` was asked and doesn't hold */ }
pub struct WorktreeEntry { pub path: PathBuf, pub head: Option<String>, pub branch: Option<String> /* None: detached, or a name that isn't UTF-8 */, pub bare: bool, pub locked: bool, pub prunable: bool }
impl Git {
    pub fn new(program: Option<PathBuf>, base_env: Vec<(OsString, OsString)>, empty_hooks: PathBuf, recorder: Arc<dyn ProcessRecorder>) -> Self;
    pub async fn discover(&self, ctx: &GitCtx, path: &Path) -> Result<RepoInfo, GitError>;                    // automatic-safe (S9)
    pub async fn worktrees(&self, ctx: &GitCtx, repo: &Repo) -> Result<Vec<WorktreeEntry>, GitError>;        // automatic-safe
    pub async fn resolve(&self, ctx: &GitCtx, repo: &Repo, name: &str) -> Result<String, GitError>;          // automatic-safe; a commit
    pub async fn create_branch(&self, ctx: &GitCtx, repo: &Repo, branch: &str, at: &str, mark: &str) -> Result<(), GitError>;  // W, automatic-safe; fails if it exists; Invalid for a name with `]`; Ok only once it is marked (S7)
    pub async fn delete_branch(&self, ctx: &GitCtx, repo: &Repo, branch: &str, expected_tip: Option<&str>, if_merged: bool, mark: &str) -> Result<BranchDelete, GitError>; // W, automatic-safe; every condition of S7, in its order; nothing is changed unless `Deleted` or an error says so. No tip (it couldn't be read before the removal) deletes nothing: `Missing` if no ref has this name, not even a symbolic or unreadable one, otherwise an error
    pub async fn verify_branch(&self, ctx: &GitCtx, repo: &Repo, branch: &str, mark: &str) -> Result<(), GitError>; // S7. Automatic-safe; Precondition, and why, unless the branch exists, isn't symbolic and has this mark once
    pub fn create_leaf(&self, repo: &Repo, path: &Path) -> Result<(u64, u64) /* dev, ino: the daemon's LeafId */, GitError>;  // CR-36. W, automatic-safe (no git); S7's walk, missing parents, then the empty leaf; fails if it exists
    pub fn remove_empty_leaf(&self, path: &Path, leaf: (u64, u64)) -> Result<bool /* removed */, GitError>;  // CR-36. W, automatic-safe (no git); only if it is still that folder and empty
    pub async fn add_worktree(&self, ctx: &GitCtx, repo: &Repo, path: &Path, branch: &str) -> Result<WorktreeEntry, GitError>; // W; `path` is an empty leaf from `create_leaf`, `branch` an existing local branch
    pub fn mark_worktree(&self, repo: &Repo, path: &Path, owned: OwnedTree<'_>) -> Result<(), GitError>;      // S7. W, automatic-safe (no git); Ok if it has this mark already; Precondition if it has another, the folder has another ino, or git's folder for it has no `index` yet (the checkout isn't finished)
    pub fn verify_worktree(&self, repo: &Repo, path: &Path, mark: &str) -> Result<Option<u64> /* the folder's ino */, GitError>; // S7. Automatic-safe (no git). None: nothing is at `path`, and no link or unreadable folder on the way leaves that open. Precondition, and why, if what is there isn't the worktree with this mark
    pub async fn remove_worktree(&self, ctx: &GitCtx, repo: &Repo, path: &Path, owned: OwnedTree<'_>, discard_changes: bool) -> Result<(), GitError>; // W; compares `owned` last, right before git starts; Ok, and no git, if nothing is at `path` (as `verify_worktree` has it)
    pub async fn status(&self, ctx: &GitCtx, wt: &Path, base_commit: Option<&str>) -> Result<GitSummary, GitError>;
    pub async fn diff_summary(&self, ctx: &GitCtx, wt: &Path, scope: DiffScope, base_commit: Option<&str>) -> Result<DiffSummary, GitError>;
    pub async fn file_diff(&self, ctx: &GitCtx, wt: &Path, scope: DiffScope, base_commit: Option<&str>, file: &FileId, context: DiffContext) -> Result<FileDiff, GitError>;
    pub async fn tree_fingerprint(&self, ctx: &GitCtx, wt: &Path) -> Result<String, GitError>;
    pub async fn commit_info(&self, ctx: &GitCtx, wt: &Path) -> Result<CommitInfo, GitError>;
    pub async fn commit(&self, ctx: &GitCtx, wt: &Path, req: &CommitRequest) -> Result<String, GitError>;   // W
    pub async fn push_spec(&self, ctx: &GitCtx, wt: &Path, remote: Option<&str>) -> Result<PushSpec, GitError>; // daemon-held, unredacted
    pub async fn push(&self, ctx: &GitCtx, wt: &Path, spec: &PushSpec) -> Result<bool /* upstream_set */, GitError>; // W
    pub async fn merge_spec(&self, ctx: &GitCtx, main: &Path, branch: &str, into: &str, mode: MergeMode) -> Result<MergeSpec, GitError>;
    pub async fn merge(&self, ctx: &GitCtx, main: &Path, spec: &MergeSpec) -> Result<String, GitError>;     // W
    pub async fn create_pr(&self, ctx: &GitCtx, wt: &Path, req: &PullRequestRequest) -> Result<String, GitError>;
}
pub struct PushSpec { pub branch: String, pub commit: String, pub remote: String, pub url: String, pub dest_ref: String, pub remote_tip: Option<String>, pub commits: Option<u32> }
pub struct MergeSpec { pub branch: String, pub branch_commit: String, pub into: String, pub into_commit: String, pub mode: MergeMode, pub blockers: Vec<String> }
pub enum GitError { VersionTooOld((u32,u32,u32)), NotARepository, NotMainWorktree, Invalid(String), Precondition(String), Changed(&'static str), HeadMoved,
    Conflict { paths: Vec<String>, cleaned: bool }, Timeout { cleaned: bool }, Deadline, Cancelled { cleaned: bool }, Unknown(String),
    Failed { code: Option<i32>, stderr_tail: String, cleaned: bool }, Record(String), Spawn(io::Error) }

// atrium-checks (CheckDef and RunConfig are atrium_protocol::checks types, §3.3; the file grammar is §3.7)
pub struct AtriumToml { pub checks: Vec<CheckDef> /* file order */, pub run_after: RunAfter, pub fail_fast: bool, pub prepare: Option<CheckDef>,
    pub env: Vec<(String, String)>, pub worktree: WorktreeConfig, pub merge: MergeMode, pub notices: Vec<String> }
pub struct WorktreeConfig { pub dir: Option<String>, pub branch_prefix: String, pub base: Option<String> }
pub fn parse(text: &str) -> Result<AtriumToml, Vec<ConfigError>>;
pub fn sha256_hex(bytes: &[u8]) -> String;
pub fn run_config(toml: &AtriumToml, sha256: &str) -> RunConfig;
pub struct RunRequest { pub run_id: CheckRunId, pub seq: u64, pub workspace_id: WorkspaceId, pub worktree_id: WorktreeId, pub thread_id: Option<ThreadId>,
    pub worktree_path: PathBuf, pub root_path: PathBuf, pub trigger: CheckTrigger, pub selected: Vec<String>, pub complete: bool, pub config: RunConfig }
pub enum StartDecision { Start, Hold, Reject { message: String } }
pub enum RunError { QueueFull }
pub struct RunnerConfig {
    pub data_dir: PathBuf,    // canonical ATRIUM data dir: logs at <data_dir>/checks/<run_id>/<position>.log (S15); hashed into slot names (S8)
    pub slots_root: PathBuf,  // <cache>/atrium (S8): slots at <slots_root>/<12 hex>/<n>
}
impl Runner {
    pub fn new(config: RunnerConfig, sink: Arc<dyn RunSink>, recorder: Arc<dyn ProcessRecorder>) -> Self;
    pub fn set_slots(&self, workspace: &WorkspaceId, slots: u32);
    pub fn wake(&self);    // re-asks may_start for held runs: the daemon calls it on block removal, store writable again, and set_slots
    pub fn enqueue(&self, req: RunRequest) -> Result<CheckRunSummary, RunError>;   // req already stored (persist-before-enqueue)
    pub fn cancel(&self, run: &CheckRunId) -> bool;
    pub fn shutdown(&self, grace: Duration) -> BoxFuture<'_, ()>;
}
pub trait RunSink: Send + Sync {
    /// Order per run, each awaited before the next: may_start → fingerprint (before) → updated(Running)
    /// → [per check: updated(check Running) → output* → updated(check done)] → fingerprint (after) → updated(Finished).
    /// A failed `updated` pauses the runner. After the pause, `may_start` is asked again before the next check process
    /// (`prepare` included) of a run whose `Start` was asked for before it, also of a running one. No fingerprint (after)
    /// if the run started no check process.
    fn may_start(&self, run: &CheckRunId, worktree: &WorktreeId, slot: u32, config_sha256: &str) -> BoxFuture<'_, StartDecision>;
    /// Ok only once persisted. Err: the runner stops the run's processes (S13), starts nothing more until `wake`,
    /// and leaves the stored row as it was; recovery finishes it Interrupted.
    fn updated(&self, run: &CheckRunSummary) -> BoxFuture<'_, Result<(), String>>;
    /// Live output only (the runner writes the log itself, S15). Never blocks: in order per check; the daemon drops it for lagging streams.
    fn output(&self, run: &CheckRunId, position: u32, bytes: &[u8]);
    fn fingerprint(&self, worktree: &WorktreeId, path: &Path) -> BoxFuture<'_, Result<String, String>>;
}
```

`Hold` keeps a queued run queued until `wake`. `Reject` finishes it `Error`.

For a run that is already running (#99), `Hold` keeps it running, in its slot, without a process or a process record, until `wake`; a cancel or `shutdown` ends the wait. `Reject` ends its current check and the run as `Error`. S2's four conditions decide here too. That the daemon starts no new runs while it waits for running turns to finish before it stops (`WhenIdle`, `SIGTERM`) is no reason to hold a run that is already running. Once it is stopping, S13 allows no new check process, and `Hold` is right for every run.

### 3.6 Store (`atrium-core`; `Store::workspaces() -> Arc<dyn WorkspaceStore>`)

```rust
pub struct RootRecord { pub root_id: RootId, pub position: u32, pub path: PathBuf, pub common_dir: PathBuf, pub trusted_sha256: Option<String> }
pub struct WorkspaceRecord { pub workspace_id: WorkspaceId, pub name: String, pub settings: WorkspaceSettings, pub roots: Vec<RootRecord>, pub created_ms: u64, pub updated_ms: u64 }
pub struct LeafId { pub dev: u64, pub ino: u64 }
pub enum WorktreeOp { Create { branch: String, branch_created: bool, base_commit: String }, Remove { discard_changes: bool, branch: BranchDeletion, branch_tip: Option<String> } }
pub struct WorktreeRecord { pub worktree_id: WorktreeId, pub root_id: RootId, pub path: PathBuf, pub kind: WorktreeKind, pub branch: Option<String> /* Owned: the branch Atrium made, for the record's life (S7); the one checked out now is only in WorktreeSummary */,
    pub base: Option<BaseRef>, pub leaf: Option<LeafId> /* Owned: kept for the record's life */, pub state: WorktreeState, pub op: Option<WorktreeOp>,
    pub verdict_seq: u64 /* S12 watermark; only finish_run changes it */, pub created_ms: u64, pub updated_ms: u64 }
pub struct RunRecord { pub summary: CheckRunSummary, pub config: RunConfig /* atrium_protocol::checks */, pub selected: Vec<String> }
pub struct TerminalRecord { pub terminal_id: TerminalId, pub worktree_id: WorktreeId, pub thread_id: Option<ThreadId>, pub state: TerminalState, pub created_ms: u64 }
pub struct ProcessRecord { pub id: ProcessId, pub owner: ProcessOwner, pub identity: Option<ProcessIdentity>, pub started_ms: u64 }

pub trait WorkspaceStore: Send + Sync {
    fn create_workspace(&self, ws: WorkspaceRecord) -> BoxFuture<'_, StoreResult<()>>;
    fn update_workspace(&self, id: &WorkspaceId, name: Option<String>, settings: Option<WorkspaceSettings>) -> BoxFuture<'_, StoreResult<WorkspaceRecord>>;
    fn add_root(&self, id: &WorkspaceId, root: RootRecord) -> BoxFuture<'_, StoreResult<WorkspaceRecord>>;
    /// Refuses (new `StoreError::Busy(String)`) if a queued or running run, a running git op, a running terminal, a process row or a block
    /// belongs to it (S13). Finished history doesn't refuse: in the same transaction it is deleted, the threads archived, and the log dirs returned.
    fn remove_root(&self, id: &WorkspaceId, root: &RootId) -> BoxFuture<'_, StoreResult<Vec<PathBuf>>>;
    fn remove_workspace(&self, id: &WorkspaceId) -> BoxFuture<'_, StoreResult<Vec<PathBuf>>>;          // same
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
    fn process_retire_unverified(&self, id: ProcessId, blocks: &[Block]) -> BoxFuture<'_, StoreResult<()>>;  // one transaction
    fn processes(&self) -> BoxFuture<'_, StoreResult<Vec<ProcessRecord>>>;
    fn add_block(&self, block: &Block) -> BoxFuture<'_, StoreResult<()>>;
    fn remove_block(&self, id: &BlockId) -> BoxFuture<'_, StoreResult<()>>;
    fn blocks(&self) -> BoxFuture<'_, StoreResult<Vec<Block>>>;
}
```

**Schema.** `0002_workspaces.sql`, a new migration (never an edit to `0001`):
- one table per record above: `workspaces`, `roots`, `worktrees`, `check_runs` (`seq INTEGER PRIMARY KEY AUTOINCREMENT`, `run_id UNIQUE`), `check_results`, `git_ops`, `terminals`, `processes` and `blocks`;
- three new columns on `threads`: `worktree_id`, `checks_failed_run` and `reply_since_ms` (CR-34); `worktrees.verdict_seq INTEGER NOT NULL DEFAULT 0`;
- unique live paths for `roots` and `worktrees`.

The exact DDL is in the file at freeze. Check logs are files under `data_dir/checks/<run_id>/<position>.log` (S15). **Transient, never stored:**
- `GitSummary`;
- `omitted_worktrees`;
- previews;
- terminal size and title;
- stream state.

### 3.7 `atrium.toml` (frozen grammar)

Shared by the parser (03), the settings UI (10) and the move-in file (15). It is a superset of PLAN §3.5's example.

```toml
[checks]                              # run order = file order; names [a-z0-9_-]{1,64}
fmt  = "cargo fmt --check"            # string form: timeout CHECK_DEFAULT_TIMEOUT
test = { command = "cargo test --workspace", timeout = "45m" }   # table form: exactly these two keys

[checks.policy]                       # optional
run_after = "manual"                  # "turn" | "done" | "manual" (default)
fail_fast = false                     # default
# auto_fix_attempts = 2               # stage 2: a notice

[checks.prepare]                      # optional; runs as result 0
command = "pnpm install --frozen-lockfile"
timeout = "10m"

[checks.env]                          # optional; string values
CARGO_TARGET_DIR = "${ATRIUM_SHARED_DIR}/target"

[worktree]                            # optional
dir = "/home/me/atrium-wt"            # absolute or ~/…; default <root parent>/<root name>-wt
branch_prefix = "atrium/"             # default
base = "dev"                          # default: the main checkout's current branch
# copy, setup, teardown               # stage 2: notices

[merge]
mode = "no-ff"                        # "no-ff" (default) | "ff-only"
```

- **Reserved:** `policy`, `prepare` and `env` are not check names. `timeout` is `<n>s`, `<n>m` or `<n>h`, from 1 s to `CHECK_MAX_TIMEOUT`.
- **Unknown keys:** an unknown key inside one of these tables is an error, except the stage-2 keys named above, which become `notices`. An unknown top-level table (`preview`, `review`, `schedules`, …) is a notice.
- **Errors:** a wrong type, a duplicate name, more than `MAX_CHECKS_PER_ROOT` checks, a command over `MAX_CHECK_COMMAND_BYTES`, non-UTF-8 text, or more than `ATRIUM_TOML_MAX_BYTES`.
- **Selections:** `RunChecks { checks: None }` runs every check in file order, `complete = true`. A selection runs the named checks in file order, with `complete` true only if it names all of them.
- **New worktree base:** the request's `base`, else `[worktree] base`, else the main checkout's current branch.
- **Fixtures (contract-owned):** `crates/atrium-checks/tests/fixtures/{valid,invalid}/*.toml`, each with its expected `.json` (an `AtriumToml` or the `ConfigError` lines). Valid: minimal, full, mixed forms, stage-2 keys, unknown table, boundaries (a 64-byte name, a command of exactly `MAX_CHECK_COMMAND_BYTES`, a `1s` timeout). Invalid: duplicate name, bad name, a 65-byte name, reserved name, bad timeout, `0s`, over 6 h, refused `env` key, unknown `env` variable, unknown key, an extra key in a check's table form, wrong type, 33 checks, a command one byte over the limit, non-UTF-8. `non_utf8` and the size limit are checked where the bytes are loaded (the daemon), since `parse` takes `&str`.

## 4. Safety and security promises

Every promise here is frozen. Each **Test** line is part of the owning task's Definition of Done, and M2S1-13b repeats the hostile cases.

**S1. Presets for workspace threads [D-013].** rev 4 §1's decision procedure stays **exactly** as written, including the per-part authorization in step 6:
- a covering Allow rule authorizes a Store hit;
- a rule that names the program authorizes Unread (program);
- an unscoped Any rule covers no Unread part, so the call asks (D-223, D-225);
- the D-218/D-219 directory-change floor applies;
- the D-220 exceptions stay as recorded and are not resolved here.

This table only replaces "the preset" for a part that **no rule covers**:

| Uncovered part | Careful | Normal | Trusted | FullAccess |
|---|---|---|---|---|
| Clear file read or search; Clear command on Home's read-only list | Allow | Allow | Allow | Allow |
| Clear file-tool write, delete or move, every path contained, none git metadata | Ask | Allow | Allow | Allow |
| any other Clear part | Ask | Ask | Allow | Allow |
| Store hit | Ask | Ask | Ask | Allow |
| Unread | Ask | Ask | Ask | Allow\* (rev 4 §2, D-P003), except a whole-tree read of home: Ask (D-P007) |

Definitions:
- **Contained:** the gate's resolved path (`m1.md` §9) is the thread's folder or inside it. The folder is the worktree's path; for a `Main` worktree it is the root. A move must have both its source and its destination contained; a move that names only one path isn't contained. Two limits:
  - The **entry the path names** (its folder resolved, plus its last name) must be contained too, because deleting or moving a link acts on the link, not on what it points to.
  - The folder itself isn't a contained target, nor is a folder that holds the gitdir or the common dir.
- **Git metadata:** the resolved path, or the entry, is inside the worktree's gitdir or the common dir, or any of its components is named `.git` (compared as rev 4 §5 compares protected names, so `.GIT` counts).
- **Recursive reads:** a recursive search, by a file tool or by a command on Home's read-only list, is in the table's first row only if none of its roots is the home folder, holds the home folder, or holds one of Atrium's paths or a credential store, whether it exists or not. Otherwise it is "any other Clear part", unless rev 4 already says more: a root that holds a store that asks is a Store hit (so a search of the home folder asks in Trusted too), and one that holds Atrium's data is a hard deny. Home's other root rule (a root is named, and strictly inside home) doesn't apply: a root may be the thread's working directory, or outside home.

Presets that can't be chosen:
- Workspace threads refuse `Preset::Home`.
- `default_preset` refuses Home and FullAccess.

`SessionGateConfig` and `PolicyInput` gain `folder`, `git_dirs` and `workspace_id` (owned in the config: `Option<PathBuf>`, `Vec<PathBuf>`, `Option<WorkspaceId>`; borrowed in the input: `Option<&'a Path>`, `&'a [PathBuf]`, `Option<&'a WorkspaceId>`; `None`/empty for Home threads).

**Test:** the table as rows × presets × {contained, outside, symlinked out, move across, `.git`, nested `.git`}, each with and without a covering rule. rev 4's and D-218's suites pass unchanged, except the FullAccess rows that D-P003 moves from Ask to Allow.

**S2. Checks run only trusted, frozen config [D-013].**
- **Where commands come from:** only the root's main-checkout `atrium.toml`, never a linked worktree's copy.
- **Trust:** `TrustConfig` stores the SHA-256 of the bytes the user saw.
- **Enqueue:** a request is accepted only if the current bytes hash to the trusted value and parse. Otherwise:
  - no file, or a file with errors: `Precondition`;
  - untrusted bytes: `Untrusted`;
  - an empty selection or an unknown check name: `Invalid`.
- **What a run executes:** exactly its stored `RunConfig`.
- **At start**, and when asked again after a pause (§3.5), `may_start` checks four things:
  - the root's trusted hash still equals the run's; otherwise `Reject` ("configuration changed since it was queued");
  - the folder of an `Owned` worktree is still that worktree (S7, Use); otherwise `Reject`, with the reason;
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
  - it holds the lock through execution;
  - the id must not have expired when the locked recomputation is done and the daemon calls `push` or `merge`. What `atrium-git` looks at again inside that call doesn't make it expire.
- **Write domain:** one write lock per root (in the daemon). Every method marked W in §3.5, the upstream step of S4, recovery's ref operations and push/merge revalidation run under it; reads don't take it. `Commit` checks `expected_head` under the lock (`None` means unborn) and refuses with `Precondition` ("HEAD moved") on a mismatch. Git processes Atrium didn't start are outside this lock (a documented limit).

**Test:** `Push` and `Merge` refuse a reused, expired or changed preview, with argv asserted to be absent; a commit landing between `PrepareMerge` and `Merge` gives `PreviewChanged`; two commits with the same `expected_head`, the second refused; unborn HEAD.

**S4. Push effects are bounded.** The remote must:
- be a configured name matching `[A-Za-z0-9._-]{1,64}` that doesn't start with `-`;
- have **exactly one** push URL after git's rewriting (`git remote get-url --push --all`);
- not have `mirror` set;
- give an expanded URL that is a **fixed point**: no `url.<base>.insteadOf` or `url.<base>.pushInsteadOf` value in the worktree's effective config is a prefix of it (so git can't rewrite it a second time), and no remote in that config has the URL itself as its name (git looks for a remote of that name first, and would push to *its* URL; CR-36). The URL must also not start with `-`, contain no control character, be ≤ `MAX_PATH_BYTES`, and not use the `ext::` or `fd::` transports.

Otherwise the result is `Precondition`. So is a symbolic `refs/remotes/<remote>/<b>`, or any other symbolic ref that git itself would update after this push because a fetch refspec names it: newer git follows the link and moves another ref (#70).

The push runs as `git -c push.pushOption= push --porcelain --no-follow-tags --recurse-submodules=no -- <url> <commit>:refs/heads/<branch>`:
- `<url>` is the previewed URL itself, unredacted and held only by the daemon; the fixed-point rule is re-checked in the locked revalidation (S3);
- no force, mirror, all, tags or delete form, ever.

After a confirmed success, the daemon:
1. re-validates that the branch is unchanged;
2. sets `branch.<b>.remote`, `branch.<b>.merge` and `refs/remotes/<remote>/<b>` (giving `Pushed { upstream_set: true }`);
3. on failure in step 2, reports `upstream_set: false`.

After the spawn, git's own nonzero exit gives `Failed`. Anything else that isn't a success (a cancel, a timeout, a kill, a failed `confirm`) gives `Unknown`. Nothing retries. Credentials are the user's own: Atrium never reads, stores or prompts for them (`GIT_TERMINAL_PROMPT=0`).

**Test:**
- argv asserted;
- a two-URL remote is refused;
- a single `pushInsteadOf` rewrite shows in the preview, and the commit lands in that (file://) repository and in no other;
- a chained rewrite (`a:` → `b:` → `c:`) is refused, and so is a URL that is also a remote's name;
- an explicit `pushurl` is used;
- option-shaped (`-oProxyCommand=…`) and `ext::` URLs are refused;
- a symbolic tracking ref is refused, and so is a symbolic ref that a fetch refspec names;
- a new branch gets its upstream;
- a hook-rejected push gives `Failed` and no upstream.

**S5. Commit commits exactly the selected files.**
- **Selection:** every `FileId` must decode to a regular file or symlink path, or to a tracked deletion, relative and inside the worktree, not inside `.git`. Directories and gitlinks are refused. Leading-dash names are accepted. A rename needs both ids: the commit is refused if only one is selected and the index records the rename, or the selected new path is a rename of an unselected deletion. Otherwise the server doesn't look at unselected content (CR-37): the dialog, which has the summary, selects both sides of every rename it lists.
  A file that became a folder (or a folder that became a file) is one change: the commit is refused if a selected path lies below a tracked file that isn't selected, or the other way round (CR-39).
- **Command:** `git commit --only -F - --pathspec-file-nul --pathspec-from-file=<private file>`, each path in it as `:(top,literal)<path>` (CR-36: `GIT_LITERAL_PATHSPECS` would reach the hooks). Selected untracked paths are first added with `git add --intent-to-add`.
- **What gets committed:** the working-tree content of exactly those paths. Content already staged for a selected path is replaced by its working-tree content (the dialog says so). Content staged for other paths isn't committed and stays staged. The one exception: a hook that changes the index or files can widen the commit, and the dialog says that hooks run.
- **On failure:** the intent-to-add entries Atrium added are removed, and `cleaned` means HEAD is unchanged and the index matches its state before the commit.
- **Who made the commit (CR-38, CR-39):** `Ok` names a commit that this operation made, on `expected_head`.
  - **On exit 0** it is the commit that git names in its own output, if its only parent is `expected_head`. A hook may have committed again on top of it. If the named commit has disappeared from HEAD’s first-parent history, a replacement on the same parent counts only with proof that this operation made it. Without that proof return `Unknown`, even for a possible hook amendment. Matching commit metadata, trees or reflog entries alone cannot prove attribution. Leave the replacement intact and tell the user that a commit may have landed. If its parent is another commit, somebody committed in between: the answer is `Unknown`, and the message says that the commit landed on top of another one. If the output doesn't name it, the proof below is needed.
  - **A nonzero exit** is never a success.
  - **After an interruption,** `Ok` needs proof: a commit on HEAD whose only parent is `expected_head`, with exactly the selected paths changed and the requested message, both compared after git's own cleanup (`git stripspace`). A hook that changes the message or adds files makes this proof fail.
  - If HEAD moved without that proof, the answer is `Unknown`; a HEAD that had moved before git ran is always `HeadMoved`.
- **Hooks run as git runs them; there is no skip option.**

**Test:**
- an excluded pre-staged file stays staged and uncommitted;
- a staged deletion and a staged rename are excluded;
- a partially staged selected file commits its working-tree content;
- names `-n`, `*`, `:(glob)x` and a non-UTF-8 name;
- a directory id is refused;
- a hook failure and a cancel during a hook both report `cleaned` correctly.
- a hook commit on top preserves the named commit’s success. Indistinguishable hook and external amendments return `Unknown` and leave the replacement intact, with reflogs enabled or disabled.

**S6. Merge changes only the previewed checkout, honestly reported.**
- **Where it runs:** in the root's `Main` worktree. The operation is recorded against that worktree.
- **Preconditions:**
  - the main worktree is `Ready`, with no block on it or on the root;
  - it is on `into` at `into_commit`;
  - it has no staged, unstaged or untracked (not ignored) change and no operation in progress;
  - `branch` is at `branch_commit`;
  - `FfOnly` is a fast-forward;
  - `branch` isn't merged into `into` already (CR-39).
- **Command:** `git merge --no-ff -m "Merge branch '<branch>' into <into>" <branch_commit>`, or `--ff-only <branch_commit>`, under the root write lock.
- **On a conflict, failure, cancel or timeout:**
  1. `git merge --abort` runs if a merge is in progress;
  2. `cleaned` is true only if HEAD equals `into_commit` and status is clean;
  3. if not, a `MergeResidue` block goes on the main worktree.

  Nothing claims "nothing changed" unless that check passed.
- **A success (CR-38)** is checked too: HEAD is on `into`, no operation is in progress, and HEAD is the merge whose parents are exactly `into_commit` and `branch_commit` (`NoFf`), or `branch_commit` itself (`FfOnly`). After exit 0 that commit may also lie further down HEAD's first-parent path, because a hook may have committed on top (CR-39). If git ended well and this doesn't hold, the answer is `Unknown`. A cancel that comes after the merge landed doesn't change a success.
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
  - the leaf is created empty by Atrium (`create_leaf`), and its `LeafId` is stored, before git runs, for the record's whole life. A creation that fails or is recovered removes the leaf only if it is still that folder and empty (`remove_empty_leaf`; CR-36). After a crash between `create_leaf` and storing the `LeafId`, the empty folder stays and that path is refused until the user removes it.
- **Branch:** Atrium creates it explicitly (`create_branch`) and stores `branch_created = true` only after that succeeds: a branch that exists already, or that somebody else makes at the same moment, is an error, even at the same commit. Then `add_worktree`, which is a success only if the registered worktree is complete: not locked, not prunable, and its folder belongs to this repository and branch (CR-38). That holds for a nonzero exit too: git passes on the status of a failing `post-checkout` hook after the worktree is complete, and the leaf was Atrium's, empty and not registered just before git ran (CR-39).
- **Marks (#68).** A path, a name, a time or an inode says what is there now, not that Atrium made it. So Atrium leaves a mark, the `WorktreeId`, where git keeps the thing, and the mark goes when the thing goes:
  - **the worktree:** a file `atrium`, the id as text, in git's own folder for it (`<common dir>/worktrees/<name>/`). It is written in one step, once the worktree is complete and before it is `Ready`. To find it, `<path>/.git` must be a regular file that names a direct child of `<common dir>/worktrees`, and that folder's `gitdir` file must name `<path>/.git` back. Both can hold relative paths. No link is followed on the way: not in any part of `<path>`, nor for `worktrees`, `<name>`, these files or the mark. The mark stays through `git worktree move`, `repair` and `gc`. It is gone after a remove or a prune, also when a worktree is then added again in the same folder;
  - **the branch:** `branch.<name>.atrium-id` in the repository's own configuration file and no other (`git config --local --no-includes`), written right after Atrium has created the branch, in place of any value it finds. It counts only if it is there exactly once. `git branch -m` takes it along to the new name, and `git branch -D` removes it. Atrium makes no branch with `]` in its name, because git then leaves the configuration behind.
- **What each mark allows.** A missing, unreadable, double or different mark never allows anything, and nothing restores one:
  - **Use:** every session, terminal, check and git operation in an `Owned` worktree first requires the worktree at its path to have its mark, a queued check again when it starts. An agent may switch, rename or rebase the branch there, and the user may restore the folder. A `Main` or `Discovered` worktree is whatever git has at its path: there `expected_head` and the previews (S3) bind a write to what the user saw.
  - **Deleting the folder:** the mark, and the inode of the stored `LeafId`. The device isn't compared: Linux can number its disks anew at each start. (`remove_empty_leaf`, which has no mark to go by, still compares both.)
  - **Deleting the branch:** only under the name in the record, which discovery and refresh never change for an `Owned` worktree, not symbolic, and with its mark.
- **Removal** of `Owned` worktrees only, with no live session, terminal, run or operation there:
  - **the folder** is looked at again right before git removes it. If nothing is at its path, this step is done. If what is there can't be shown to be Atrium's to delete, nothing is deleted and the worktree becomes `Failed`, with the reason and what the user can do;
  - **the branch** is deleted only if the user asked for it. If no ref has its name, there is nothing to delete (`Missing`). Otherwise, in this order, it must be Atrium's, checked out nowhere, at the recorded tip, and merged if that was asked (if not, `NotMerged`). Only then is the mark removed, and the branch after it (`update-ref --no-deref -d`), so that no mark outlives its branch. If that last step fails, the branch stays and is the user's;
  - `IfMerged` means merged into the branch that is checked out in the main checkout at that moment, as git names it. If that is none or the same one, it is `NotMerged`. The base chosen for Changes (S18) decides nothing here. `Force` gives up only this condition;
  - **the record** goes once the folder is gone and the branch is `Deleted`, `Missing`, `NotMerged` or wasn't asked for. If the branch stays for another reason, the worktree is `Failed` with that reason;
  - **nobody gets stuck:** if a worktree is already `Failed` and what is at its path can't be shown to be Atrium's to delete, `RemoveWorktree` with `discard_changes: false` and `Keep` removes only the record and touches no folder and no branch. That holds whatever it failed for, as nothing is deleted. A `Missing` one becomes `Failed` first, so that the user reads why. Where the folder is still Atrium's, it is an ordinary removal. Blocks still refuse both (S13).
- **Never:** Atrium never runs `git worktree prune`, and never removes a `Main` or `Discovered` worktree or a branch it didn't create.
- **Recovery** acts only on a record's own `op`, `LeafId`, `branch_created` and marks. A creation that ended between git and the mark becomes `Ready`, and is marked then, if all of this holds: `branch_created` is stored, the branch has this mark, and the worktree is complete, on that branch, with the stored inode and without another mark. Otherwise it is `Failed`, and a folder that isn't empty stays. A branch that was created and not yet marked stays too. An interrupted removal goes on with the branch and the record if nothing is at the path. If something is, it is `Failed`, which says whether that can still be shown to be Atrium's, and nothing more is deleted: a folder is only ever removed when the user asks (S9).
- **Outside this promise:** somebody with the user's account who copies or forges a mark on purpose, a copy of the whole repository or a snapshot of the folder's disk put in its place, a folder replaced by one with a copy of its `.git` file (Use takes it for the worktree, deleting doesn't), a branch that got the old name again although its configuration stayed (copied with `git branch -c`, overwritten with `-M`, `-C`, `-f` or `checkout -B`, deleted with `update-ref`, or deleted or renamed while the configuration was locked, or in other letter case on a file system that ignores it), and another program that changes the folder or the ref while git is already running (S3).

**Test:**
- symlink, `..`, other-owner and group-writable ancestors are refused;
- a folder replaced before removal is refused, also between the last listing and the removal, with a copied `.git` file, and when a worktree was pruned and added again in the same folder;
- a worktree that git moved away, with another one moved into its place, gets no commit, push, session or terminal, and no check, also none that was queued before;
- relative worktree paths work, and a link is refused wherever it is: the worktree's path or a folder above it, `worktrees`, git's folder for it, `.git`, `gitdir` or the mark;
- a branch name with `]` is refused;
- a mark in the global, an included or a worktree's own configuration counts for nothing, and neither does a double one;
- a folder that was replaced, restored from a copy, or left half made can be taken off the list, and everything at its path stays;
- a removal that git refused because of changes deletes the folder once they are gone, and doesn't just forget it;
- a link or an unreadable folder above the path is never taken for a folder that is gone;
- with the folder already gone, `IfMerged` and `Force` still delete the branch by its own rule, also after a crash or a failed deletion;
- another device number changes nothing for a marked worktree;
- a branch renamed, deleted or replaced under its old name stays, at the same commit and at another one, and so does one in another repository at the root's path;
- a symbolic branch under the recorded name is refused, also with the mark, and the branch it points to stays;
- an agent renames the branch, then a refresh and a restart: the removal keeps it;
- `IfMerged` keeps the branch if it is the base for Changes itself, if the main checkout is detached or unborn, and if the main checkout is on that same branch, also through a symbolic one;
- a deletion that fails after the mark was removed leaves the branch;
- a slow creation, a rebased branch and a file system without birth times change nothing;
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
- **Without a user action**, the daemon runs only the methods marked automatic-safe in §3.5 (`version`, `rev-parse`, `worktree list --porcelain`, `config --get`, `symbolic-ref` and `show-ref` to read, `check-ref-format`, `config --local --no-includes` to read, write and remove a branch's mark, and `branch`/`update-ref` for recovery's ref operations). This covers daemon start, discovery, recovery and any agent event.
- **Every** git command Atrium runs, automatic or not, adds `-c core.hooksPath=<empty dir> -c core.fsmonitor=false`, except `commit`, `merge`, `push` and `worktree add`, whose hooks run as the user's git runs them: those four get no variable of Atrium's that changes what a hook's own git does (`GIT_LITERAL_PATHSPECS`, `GIT_OPTIONAL_LOCKS`, `LC_ALL`); `GIT_TERMINAL_PROMPT=0` (S4) is the one exception. The empty dir is `<data_dir>/empty-hooks`, created 0700 and checked empty at start.
- **Inherited variables:** no git command gets the repository variables of the daemon's own environment (the list of `git rev-parse --local-env-vars`: `GIT_DIR`, `GIT_INDEX_FILE`, `GIT_CONFIG_PARAMETERS` and the rest) nor `GIT_{LITERAL,GLOB,NOGLOB,ICASE}_PATHSPECS`, so it acts on the repository it was given (CR-36).
- **On a user action** it may run status, diff, fingerprint, add, commit, merge and push. A user action is:
  - `RefreshWorktree`, which the app sends only for a click or shortcut, or when the user opens the Changes or Checks tab, or one of the commit, push or merge dialogs;
  - one of the commands named in §3.4;
  - a check run the user started or opted into (S2).
- **Read flags:** reads also add `--no-ext-diff --no-textconv` and `GIT_OPTIONAL_LOCKS=0`.
- **What may still run:** filter drivers, hooks and credential helpers can run inside those actions, as the user's `git` would run them. Settings → Security lists them.

**Test:**
- marker programs configured as a filter, fsmonitor, textconv, an external diff and every hook (`reference-transaction` included);
- daemon start, discovery, 100 agent tool events, and recovery of a creation and a removal interrupted at each step produce no marker.

**S10. Terminals.**
- **Ownership:** the daemon owns them. Only App and Dev connections attach or write.
- **The shell:** the login shell from the passwd entry, `-l`, cwd = the worktree, environment without `ATRIUM_*`.
- **Boundary:** the terminal owns the shell's session. `setsid`'d processes are outside it, and Settings says so.
- **Close** (an explicit close, a natural shell exit, worktree removal, or daemon stop) runs `Pty::close`. A crash is followed by `kill_recorded_session`. An unverified cleanup blocks the worktree (S13).
- **macOS (CR-35, D-256):**
  - terminals need macOS 14.2 or later, the first version that can signal a process by pid and version. On an older one no terminal is opened (the error says why), and recovery signals nobody and answers `Unverified`;
  - one known limit: a close can very rarely answer `Verified` while a process is left, if one thread of a process is inside `fork` while another calls `setsid` or exits, and that `fork` outlasts every look at the process list. Settings says so next to the session boundary.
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
- **What counts as a verdict:** a run counts only if it is complete and finished `Passed` or `Failed`, **and** its `seq` is greater than the worktree's stored `verdict_seq`, which `finish_run` raises in the same transaction and pruning never lowers. Older verdicts are ignored. `Cancelled`, `Superseded`, `Interrupted`, `Error` and incomplete runs set nothing and clear nothing.
- **What a verdict does** (in `finish_run`'s transaction):
  - a `Failed` AfterTurn verdict whose `(incarnation, turn)` is still its thread's latest completed turn sets that thread's `checks_failed`;
  - any verdict clears `checks_failed` on that worktree's threads where it points to a lower seq.
- **Also cleared by:** `TurnStarted`, `MarkRead`, and the pruning of the referenced run.
- **Ranking:** below `CleanupUnverified`.
- **Notification:** M1's rules, with `notify_checks_failed`.

**Test:**
- a slow early failure finishing after a later pass sets nothing;
- a late result for an old turn sets nothing;
- a superseded run clears nothing;
- a restart plus pruning of the newer verdict, then a slow older failure finishing, sets nothing.

**S13. Every process is cleaned up as M1 cleans up, and an unverified one blocks what it could touch.**
- **Recording:** every git, check and terminal process (reads included) goes through `ProcessRecorder`:
  1. `intent` (durable);
  2. `start`, with `spawn_recorded` (or `Pty::spawn`) inside it. Once the daemon is stopping, it allows only a `cleanup` whose write still holds its root's lock; once its work is closed, nothing. So no process starts after that, whatever was waiting between `intent` and here. A refusal starts nothing and is followed by `clear`. If the spawn fails, `clear` only when its `cleanup` is `Verified`, otherwise `unverified` (CR-33);
  3. `confirm`;
  4. completion **only** through `supervise::terminate` (or `Pty::close`), on natural exit as well as on cancel, never by reaping directly;
  5. `clear` after a verified-empty group or session.

  A failing `confirm` kills the group, and the operation fails with `Record` (a push with `Unknown`, S4; a commit or merge that landed all the same is the success that S5 or S6 can prove).
- **At start:** every row is handled with `kill_recorded` (or `kill_recorded_session`): `Verified` clears it; `Unverified`, or a row with no identity (a crash between `intent` and `confirm`), is retired with its blocks (`process_retire_unverified`). A process that has run another program since it was recorded is still the recorded one if its pid, group, start time and `KernelId` match (`m1.md` §10).
- **Disposition:** a process row exists only while its cleanup is pending. Once retired unverified, the uncertainty lives only in its blocks, one per affected resource, each acknowledged on its own. A restart never recreates a block that was acknowledged, and never claims a verified cleanup that didn't happen.
- **What an unverified cleanup blocks** (persisted `CleanupUnverified` blocks):
  - for a check: its worktree, its root and its slot;
  - for git: its root, and its worktree if any;
  - for a terminal: its worktree;
  - for a git probe before registration (`root: None`): a `Path` block on its path.
- **What a block stops:**
  - a root block: git writes, run starts, and worktree creation and removal in that root;
  - a worktree block: run starts, git writes and new terminals there;
  - a slot block: runs are no longer assigned to it.
- **Lifting a block:**
  - `AcknowledgeBlock` removes only that one block;
  - `LockFile` blocks (a lock file left by an interrupted write) clear only when a refresh finds the file gone, and **Atrium never deletes lock files**. `RefreshWorktree` looks for them first, without git, so it clears them also where S7 then refuses the rest (a worktree that is gone or was replaced);
  - blocks are independent records, so recovery steps never overwrite one another.
- **Blocks are never dropped.** There is no cap on recording them. At `BLOCKS_STOP_ALL` blocks, no new process starts anywhere until some are cleared.
- **Removal:** `RemoveRoot` and `RemoveWorkspace` refuse (`Busy`/`Blocked`) while any live session, queued or running run, running git op, running terminal, process row or block belongs to the root or workspace (its worktrees and slots included). Finished history never refuses. `RemoveWorktree` already refuses the same for its worktree (S7). So no block loses the resource it names.

**Test:**
- a stop, and the closing of the daemon's work, between `intent` and `start`: nothing starts, and no row stays, for git, checks and terminals. While stopping, a write's cleanup still runs, and a read of the same root doesn't;
- a commit or merge that was refused before it began is `cleaned` and leaves no block;
- the daemon killed between `intent` and `confirm`, during a check, during a commit, and during a terminal session;
- a leader that exits while children remain;
- each block stops exactly its resources;
- acknowledging one block leaves the others;
- a worktree with a `LockFile` block is removed or replaced from outside: a refresh lifts the block, and its record can go;
- removing a root with a block or a queued run is refused, and with finished history only it succeeds;
- acknowledging a block, then restarting, doesn't bring it back;
- two unverified processes sharing a root give two root blocks, and acknowledging one leaves the other;
- more than `BLOCKS_STOP_ALL` unverified cleanups are all recorded.

**S14. Bounded wire and commands.**
- **Size limits (counted in serialized bytes):**
  - **identifiers and semantic inputs are never truncated.** Over its cap, an input is refused with `Invalid`; an output item (a worktree, diff file or conflict path) is left out and counted (`omitted_worktrees`, `omitted_files`, `omitted`). They are: ids, `FileId`, paths and URLs (`MAX_PATH_BYTES`), ref, branch, base and remote names (`MAX_REF_BYTES`), commit hashes, check names (64), commands (`MAX_CHECK_COMMAND_BYTES`), env keys and values (`MAX_TEXT_BYTES`), names (`MAX_NAME_CHARS`), commit messages, PR titles and bodies, `sha256` values and `GetConfig.text`. A worktree whose path or branch is over its cap isn't recorded;
  - **`GetConfig.text`** is the complete file, returned only when it is UTF-8 and ≤ `ATRIUM_TOML_MAX_BYTES`, with the `sha256` of exactly those bytes. `TrustConfig` takes that `sha256`, so trust always covers what was shown;
  - **display fields** are cut at a char boundary with `…`: every `message`, `ConfigError.message` (256 bytes), `CheckStatus::Error.message` and `RunOutcome::Error.message` (`MAX_CHECK_ERROR_BYTES`, cut by whoever creates them), `notices` and `blockers` entries, `Hunk.header`, `DiffLine.text` (with `cut`), `CommitInfo.author`, `url_display`, `attention_detail`, stderr tails (`GIT_STDERR_TAIL_BYTES`); all at most `MAX_TEXT_BYTES` unless given another cap;
  - **collections:** `roots` ≤ `MAX_ROOTS_PER_WORKSPACE`; `ConfigState.errors` ≤ `MAX_CONFIG_ERRORS`; `ConfigState.checks`, `RunChecks.checks`, `RunConfig.checks` ≤ `MAX_CHECKS_PER_ROOT`; `CheckRunSummary.results` ≤ `MAX_CHECKS_PER_ROOT` + 1; `RunConfig.env` ≤ `MAX_ENV_VARS`; `notices` ≤ `MAX_NOTICES`; `WorktreeSummary.threads` ≤ `MAX_THREADS_LISTED_PER_WORKTREE`; `DiffSummary.files` ≤ `MAX_DIFF_FILES`; `CommitRequest.files` ≤ `MAX_COMMIT_FILES`; `MergePreview.blockers` ≤ `MAX_BLOCKERS` (`omitted_blockers`); `Conflict.paths` ≤ `MAX_CONFLICT_PATHS`; `FileDiff.hunks` and `Hunk.lines` by the byte rule below;
  - `FileDiff` takes lines until the next would push its JSON past `MAX_FILE_DIFF_RESPONSE_BYTES`, then sets `truncated` and counts `truncated_lines`; `DiffSummary` likewise with `MAX_DIFF_SUMMARY_BYTES` and `omitted_files`; a long line is cut with `cut: true`;
  - status output past `MAX_GIT_OUTPUT_BYTES` gives `overflow: true`;
  - the snapshot is one message per item (§3.4), so its total size is unbounded but each message is bounded; worktrees past `MAX_WORKTREES_TOTAL` aren't recorded (creation refused, `omitted_worktrees` counts them);
  - `CheckRunList` is at most `CHECK_RUNS_KEPT_PER_WORKTREE + MAX_QUEUED_RUNS_PER_WORKSPACE + MAX_RUNNER_SLOTS` runs;
  - a test builds the largest legal instance of every new response and message type, with worst-case JSON escaping (control characters in every string), and asserts ≤ `MAX_RESPONSE_BYTES`.
- **Deadlines:** every command answers within `COMMAND_DEADLINE`, all subprocesses included. Past it, they are cancelled and the answer is `DeadlineExceeded`. Long writes (commit, push, merge, PR, worktree create and remove, terminal close) answer at once and report their outcome through `GitOpUpdated`, `WorktreeUpdated` or `TerminalUpdated`.
- **Lanes:** the writer serves at most 4 control frames, then 1 stream frame, then 1 event frame, whenever the other lanes have data. Control updates are coalesced per id, so the control queue is bounded by the number of ids.

**Test:** the largest instances; every semantic input one byte over its cap is refused and never truncated (path, ref, `FileId`, message, title, check name, a 257 KiB config); a 1 GB `GetDiff` repository hitting the deadline; a control flood with a terminal and a replay running alongside.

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

**S16. The app checks its daemon [D-013] (kept, as Astra asked).** It uses `atrium_host::peer::verify_daemon_peer`, which pins the connected process exactly as M1's `verify_app_peer` does (`m1.md` §4): `SO_PEERCRED` plus the `SO_PEERPIDFD` pidfd on Linux 6.5+ (no `pidfd_open` fallback), `LOCAL_PEERTOKEN` and the audit token on macOS 11+. Through that pin it reads the executable path the kernel reports (`/proc/<pid>/exe`, then `pidfd_send_signal(0)`; on macOS `SecCodeCopyGuestWithAttributes` with the audit token, then its path). It requires:
- the uid is the user's;
- the path has the exact shape of the app's install (`own_daemon()`; until M2S1-18 `own_install()`):
  - development: `<dir of the app's own executable>/atriumd`;
  - stable: `<stable root>/<40-hex commit>/atriumd` on Linux, `<stable root>/<40-hex commit>/Atrium.app/Contents/MacOS/atriumd` on macOS (S17);
  - `own_daemon()` looks at the app's own path: on Linux the canonical one, on macOS the one that `proc_pidpath` gives for the app's own pid, which isn't always `realpath`'s;
  - the app calls it once, when it starts, and keeps the answer for as long as it runs: `install` for every check, `executable` for every start of the daemon. If the call fails, for example because the app's file was already deleted, this app starts no daemon and sends no `Hello`, and the window says "Atrium can't verify its daemon. Start Atrium again.";
- every folder from that root down is owned by the user or root and isn't group- or world-writable;
- the executable backing the verified process is owned by the user or root and isn't group- or world-writable. Pathname metadata alone is never trusted: the file checked must be shown to be the one the pinned process runs.
  - **Linux:** open `/proc/<pid>/exe` (the process's own executable, deleted or not) and `fstat` that descriptor, then the `pidfd_send_signal(0)` re-check.
  - **macOS:** each step must pass, or the peer is refused:
    1. read the audit token from the socket (`LOCAL_PEERTOKEN`) and keep it; the uid, `pid` and `pidversion` come from this copy. The kernel makes the token when it is asked, for the process that last used the daemon's end, so the token alone doesn't show who holds the connection: step 7, around the handshake, does;
    2. `proc_pidinfo(PROC_PIDUNIQIDENTIFIERINFO)` must give `p_idversion == pidversion`; keep `p_uniqueid`;
    3. `SecCodeCopyGuestWithAttributes` with the audit token, then `SecCodeCopyPath`, give the path;
    4. open it `O_RDONLY | O_NOFOLLOW`, and `fstat` that descriptor for the owner, the mode, the device and the inode;
    5. the main executable mapping is the lowest-addressed file-backed executable region found by walking `PROC_PIDREGIONPATHINFO` from address 0. Its `vip_path` must equal the path, and its `vst_dev`/`vst_ino` must equal the **same descriptor's** device and inode. A missing region, or one with other metadata, is refused;
    6. `PROC_PIDUNIQIDENTIFIERINFO` again must give the same `p_uniqueid` and `p_idversion`, so a peer with an exit, a pid reuse or an `exec` between steps 2 and 6 never passes.

    Until M2S1-18 merges, macOS follows **the interim rule** below instead of these steps.

    The steps that take a bare pid (2, 5, 6) are bracketed by 2 and 6, so they are tied to the audit token's process generation. Step 7 brackets the look at the standard streams in the same way, with the token after the reply. Why not a simpler `SecCode` comparison: Security's static-code APIs take a path, not a descriptor, so they can't bind the owner and mode check to the file that was hashed. **Demonstrated on macOS 27.0.1: `docs/spikes/S16-macos-identity.md`, which also lists what stays open.**
- a replaced binary: Linux's ` (deleted)` suffix is accepted on a path of that shape (the kernel reports it; it is not a claim), and the executable check still applies to the deleted file the process runs. On macOS, a binary replaced at the same path fails step 5 and is refused until the user quits that daemon. The stable install never replaces in place (S17).

Then the handshake: `Welcome.daemon_pid` or `Incompatible.daemon_pid` must equal the verified pid, or the connection is dropped. The lock file only corroborates (its identity must match too); it never stands in for a failed check, and there is no other fallback.

**macOS, step 7: the handshake must come from the verified process.**
1. *The standard streams.* None of the verified process's descriptors 0, 1 and 2 may be the daemon's end of this connection (`proc_pidfdinfo(PROC_PIDFDSOCKETINFO)`: its `soi_so` against the `unsi_conn_so` of the app's own end). A descriptor that isn't open (`EBADF`), isn't a socket (`ENOTSOCK`) or isn't a Unix socket (`soi_kind`) isn't it. If one is, that is a failure. Any other error, an answer of another size, and an app's end without a peer leave the question open.
2. *The look, after all three and right before `Hello` is written,* with no wait in between: `recv` with `MSG_PEEK | MSG_DONTWAIT`, which takes nothing out.
   - Bytes are a failure, also when the peer has closed since.
   - The end of the stream (or `ECONNRESET`) means that the daemon is unreachable.
   - `EAGAIN` means that nothing waits. `Hello` may be sent if point 1 cleared all three descriptors; if it left one open, that is a failure.
   - Any other error is a failure.
3. *After the first frame is read whole,* on the same connection, and before anything in it is parsed, used or shown, `LOCAL_PEERTOKEN` is read again. The whole token must equal step 1's. Any other token and any error, `ENOTCONN` included, is a failure. So is a first frame that isn't a control frame or is over its limit.

*What this shows.* The same program of the same process was named before and after. A reply that somebody else queued before the look is seen by the look. One queued later names its sender, unless the verified process uses the connection again after it. It can't do that through descriptor 0, 1 or 2: none of them was the connection when the app looked.

*What stays open:*
- the verified process uses the connection through another descriptor, such as `/dev/fd/20`: an older `atriumd` without rule 3 below, or, before `main`, one without the hardened runtime (M8);
- code that was put into `atriumd` itself (the hardened runtime, M8);
- a silent copy. Step 7 is about the first reply only, and whoever has a copy can read the whole session and write into it. That nobody gets one from `atriumd` is rule 4 below; an older daemon doesn't have it;
- a process of the user that sits on the socket keeps the app from its daemon.

**What `atriumd` does for step 7** (1 to 3: M2S1-19; 4: M2S1-20; all in before `MACOS_DAEMON_CHECK` becomes `true`):
1. It sends nothing before it has read `Hello`. That includes a refusal because it is full.
2. Every `Incompatible` is written, and the sending half closed, within `REFUSAL_PATIENCE`. If that fails, the connection is closed at once. Otherwise the daemon keeps it until the client closes it, for at most `REFUSAL_CLOSE_WAIT`. What the client still sends is thrown away, through a buffer of fixed size, and doesn't extend the wait. Once the daemon is stopping, all connections together have `FINISH_PATIENCE` for what is left of this.
3. On macOS the first thing in `main`, before the arguments are read, anything is written, a thread exists or another file is opened, is `drop_inherited_sockets(Replace)`: each of the descriptors 0, 1 and 2 that is a socket or is closed becomes `/dev/null`, and every other inherited socket is closed. Descriptors that aren't sockets stay. If any part fails, `atriumd` exits with a failure and writes nothing, because its standard error may be the connection. So nobody can give `atriumd` a socket to log to or to listen on.
4. **It keeps its connections to itself.** It passes neither its listener nor a connection to another process, and no program that it starts has a copy of one. On macOS a new socket exists for a moment before it can be marked close-on-exec, and a program started in that moment would keep it. So from `bind` on the daemon starts programs only with `without_sockets` (`spawn_recorded` adds it itself) or through `Pty::spawn`, whose child does the same for every descriptor above 2. This takes no lock: accepting and starting never wait for each other.

**Replacing an older daemon.** The pin authenticates the connection; it does not make a later pid-directed signal safe (on macOS the pid can be reused between a re-check and `kill`). So replacement sends no pid signal:
- **protocol ≥ 3, the app:** it opens a fresh connection and verifies it again. Before `Hello`, the peer must be the very process that was refused before (on macOS `is_same_process`) and hold the lock. It sends `Hello { replace: Some(mode) }`, reads `Incompatible` and checks it (on macOS with step 7 and the fresh connection's token; the lock may be free by then). It closes that connection, and only then waits for the lock to be released. Only the message "replacement accepted" means that the daemon stops. After any other answer nothing is waited for.
- **protocol ≥ 3, the daemon:** it acts on `replace` only if `role` is `App`, the client's protocol is another one and at least 3, and `verify_app_connection` passes, which is M1's check that the app holds its connection (`m1.md` §4, rule 1). `verify_app_peer` alone only gives a place in the line. If the check fails, the answer is "unverified client" and nothing stops. If it passes, the daemon answers `Incompatible` with the message "replacement accepted", closes its sending half, and then stops itself as M1's SIGTERM (`WhenIdle`) or SIGINT (`Now`) would, without waiting for the app to close first. If the answer can't be written, nothing stops. In every other case `replace` is ignored. This is the same with a place, and without one for the app that waited for it (M2S1-19, requirement 2). A connection without a place that isn't the app's is only told "too many clients".
- The words "replacement accepted", "too many clients", "unverified client" and "protocol version mismatch" are fixed from protocol 3 on, like the frame that carries them.
- **protocol 2** (M1 development daemons only; no stable install ever runs one): on Linux the app signals through the connection's pidfd (`VerifiedDaemon::signal`). On macOS it sends nothing: the window names the older daemon (pid, path) and asks the user to quit it.

**Unreachable or refused.** The two tables say how an attempt without success ends, on both systems unless a line names one. The first line that fits decides. *Unreachable:* the app tries again by itself, and the window says no more than that it is connecting. *Refused:* no command is sent, no process is signalled, nothing in the frame is acted on or shown, and the app stops until the user asks for another try. The window then says one text. Three of them are for a failed check. T1's path is in the table; T2 has the path and the pid that `verify_daemon_peer` gave:
- **T1:** "Atrium couldn't verify its daemon (<path>)"
- **T2:** "Atrium couldn't verify its daemon (<path>, process <pid>)"
- **T3:** T2, followed by ". Quit that process and try again."

A peer has *ended* only if the system proves it: its connection gives the end of the stream or `ECONNRESET`, or the pinned process has exited. After the reply this counts only at the second look at the lock. On macOS that look comes after `after_reply` has passed, and an error of `after_reply` is never such a proof.

| An ordinary connection, in this order | Outcome |
|---|---|
| `own_daemon()` gave no answer | refused before any connection: "Atrium can't verify its daemon. Start Atrium again." |
| no socket file, or the connection can't be made | unreachable |
| after an attempt that was unreachable, `atriumd` can't be started | refused: one line of the start's own error |
| the socket's file isn't safe to use | refused: "the daemon's socket at <socket> isn't safe to use: <why>" |
| the peer's user: `ENOTCONN` | unreachable |
| the peer's user: another one, or any other error | refused: T1 with the socket's path |
| `verify_daemon_peer` or the lock fails, and the peer has ended | unreachable, except after another user's process or `Unsupported` |
| `verify_daemon_peer` fails otherwise (macOS: steps 1 to 6), or an active check gives no pid | refused: T1 with the path that the app looked for, `<dir>/atriumd` or the stable root |
| the lock is free, unreadable, or another process's | refused: T2 |
| macOS, `before_hello`: `Closed` | unreachable |
| macOS, `before_hello` fails, also if the peer has ended since | refused: T2 |
| `Hello` is too long for a frame (never with the app's own name) | refused: "the client's name is too long for a frame" |
| `Hello` can't be written; the connection ends, or `ANSWER_TIMEOUT` passes, before the first frame is whole | unreachable |
| the first frame isn't a control frame, or is over its limit | refused: T2 on macOS. On Linux as today: "the daemon's handshake is invalid: <reason>", or "the daemon exceeded the handshake size limit" |
| macOS, `after_reply`: `ENOTCONN`, which is what a daemon without rule 2 causes | refused: T3, although the peer may have ended |
| macOS, `after_reply` fails otherwise | refused: T2 |
| the frame can't be parsed | refused: "the daemon's handshake is invalid". On Linux the parser's message still follows it, as today; that has an issue of its own |
| the reply's `daemon_pid` is another | refused: T2 |
| the second look at the lock (not for a replacement) fails, and the peer has ended | unreachable |
| the second look fails otherwise | refused: T2 |
| `Welcome` with another version or role; another message than `Welcome` or `Incompatible` | refused: "the daemon welcomed the client with another protocol version or role"; "the daemon answered `Hello` with something else" |
| `Incompatible`, the app's own version, "too many clients" | unreachable |
| `Incompatible`, the app's own version, any other message | the banner "The background service refused this app", with the message |
| `Incompatible`, another version | the window offers the replacement |

| A replacement, in this order | Outcome |
|---|---|
| no daemon of another version had refused the app | "the daemon is not an older one" |
| the check is active, and nothing is pinned | T1 with the path that the app looked for |
| the older process has exited, or the lock is free | nothing is sent, and the app connects again. If the signal or the fresh connection fails, the app looks for this once more before it says a text |
| its protocol is below 3, and it isn't protocol 2 in a development install on Linux | "Please quit the older Atrium daemon (pid <pid>, <path>)". If the lock is that daemon's, the app waits for it and connects again |
| the lock is unreadable or another process's; on Linux, the signal for protocol 2 fails | T2 |
| the fresh connection fails a check, or its first frame isn't valid or is another message | the text of the table above |
| another process answers on it than before | T2 with that process |
| everything that is unreachable in the table above, up to the first whole frame | "The older daemon didn't answer. Try again." |
| `Incompatible` with another version than before, or a valid `Welcome` | "the daemon's handshake is invalid" |
| `Incompatible` with "too many clients", "unverified client" or "protocol version mismatch" | "The older daemon didn't accept the replacement (<message>)" |
| `Incompatible` with any other message but "replacement accepted" | "The older daemon didn't accept the replacement" |
| accepted, and the lock isn't free after `REPLACE_LIMIT` (45 s) | "the older daemon is still running; Atrium connects again when it stops", and the wait goes on. No text while turns that the user let finish still run |
| accepted, and the lock can't be looked at any more | T2 |
| a newer request, or a new connection, takes its place | no text |

If the app refuses the reply to a replacement, the daemon may still have accepted it and stop. The check doesn't protect against a same-user process that rewrites files inside the root (`m1.md` §4); it stops a stray process on the socket from driving the UI and its previews.

**The interim rule on macOS (D-245), `dev` only.** `atrium_host::peer` holds two constants, each on a line of its own, and `daemon_check_active()`, which reads the one for the running system:
- `pub const LINUX_DAEMON_CHECK: bool`, `false` until M2S1-09 sets it;
- `pub const MACOS_DAEMON_CHECK: bool`, `false` until M2S1-18 sets it.

While `MACOS_DAEMON_CHECK` is `false`, `verify_daemon_peer` on macOS answers `Unsupported` and nothing else, and the app does this:
- **Handshake:** it connects as M1 does. There is no verified pid to compare with `Welcome.daemon_pid`, so that comparison is skipped; M1's checks stay.
- **Replacing, protocol ≥ 3:** it opens a fresh connection, skips only the verification, and sends `Hello { replace }`. The daemon still verifies the app before it stops itself.
- **Replacing, protocol 2:** as in the final rule: nothing is sent, and the window names the daemon and asks the user to quit it. M1's pid-directed signal on macOS is removed by M2S1-09.
- **Only `Unsupported` on macOS takes this path.** Every other error, and `Unsupported` on Linux, is a failure as described above.

Everything that depends on the rule reads the constants, so no other task has to edit its work when M2S1-18 lands:
- the bridge exposes `daemon_check_active()`, and the Security page (M2S1-10) has a text for each value;
- `install-stable` reads the constant at the commit it installs (S17).

**Test (Linux and macOS; the macOS rows are M2S1-18's, except the interim rule's, which are M2S1-09's, and those that name another task). Where the order of steps matters, a test holds each step until the one before is done; it never waits for a lucky moment:**
- interim rule, macOS: `Unsupported` connects; `replace` is sent on protocol ≥ 3 and nothing on protocol 2; any other error is refused; no pid signal in any case;
- the sibling daemon is accepted;
- an older stable daemon in another commit folder is accepted and replaced through `replace`, only from a verified App connection;
- a copy outside the root, and `<stable root>/foo/atriumd`, are refused and nothing is killed;
- a group-writable root is refused;
- inside an otherwise valid install tree, a group-writable, a world-writable and a foreign-owned `atriumd` are each refused, and nothing is killed. The owner rule is also tested alone, with made-up owners, because a real foreign file needs a test that runs as root;
- a rebuilt (replaced) development daemon is accepted on Linux and refused on macOS;
- macOS: a peer with an exit or a pid reuse between the Security lookup (step 3) and the region inspection (step 5) isn't accepted; a missing main-executable region, or one with another path, device or inode, is refused;
- macOS, step 7, with a test program at the install's path in place of `atriumd`, so that rule 3 doesn't hide what the app checks. Each is refused:
  - a child replies after its parent became that program by `exec`;
  - the pid stays and the program runs again by `exec` between step 6 and the reply;
  - the reply waits before `Hello`, and also when its sender has closed since;
  - the connection is the program's descriptor 0, 1 or 2 (one test each);
  - the connection is the program's descriptor 2. The test holds `before_hello` between its two reads, in the order in which the code makes them. Meanwhile a child replies, the program uses the connection through descriptor 2 and then puts `/dev/null` there. *Catches* a look that comes before the descriptors, which finds nothing in either read;
- macOS, step 7, the same test program with a file, a pipe and another Unix socket as descriptors 0, 1 and 2, and with none of them open: it is accepted;
- macOS, step 7, with a `test-support` hook in `atrium-host` that puts one wrong answer in place of the system's, while the peer lives and nothing waits. No `Hello` is sent, and the app is refused, after each of these: the query for one descriptor gives another error, or an answer of another size; the app's own end names no peer; the look gives an error that isn't `EAGAIN` or `ECONNRESET`. With `ECONNRESET` the daemon is unreachable. If the second token can't be read, for another reason than `ENOTCONN`, the reply is refused. *Catches* a query that fails and counts as "not the connection";
- macOS, the reply that is refused is each of `Welcome`, `Incompatible`, a frame that can't be parsed, one that isn't a control frame and one over the limit, on an ordinary connection and on one that asks for a replacement. The text is T2, and nothing of the frame reaches the window, the parser's message included. *Catches* a return before `after_reply`;
- macOS, a peer that closes before `Hello` is unreachable, not refused, also when it closes before the first question for its user or between two steps; an `Incompatible` followed by a half-close is accepted, and one followed by a close is refused with nothing of it shown;
- the peer writes a good `Welcome`, and ends and frees the lock before the second look, which the test holds until then (on macOS after `after_reply` has passed): the app tries again. If the lock is free and the peer lives on, it is refused. *Catches* a second look that counts every failure as a refusal, or every failure as an end;
- macOS, `own_daemon()`: the app started through a link and through `/System/Volumes/Data`; its file deleted before the call: no daemon is started, no `Hello` is sent, and the window says to start Atrium again;
- both systems, `own_daemon()`: a development and a stable install each give their own `atriumd`; after the call the app's file is renamed or deleted, and the start hook still starts that `atriumd`. *Catches* a second look at the app's path;
- both systems, every line of the two tables under "Unreachable or refused": the outcome, and the text word for word. After "unreachable" the app connects again by itself; after a refusal it doesn't until it is asked to, and it has sent nothing after `Hello`. Another user's process is a made-up uid, because a real one needs root;
- both systems, replacement: only "replacement accepted" makes the app wait for the lock. A made-up message is refused without a word of it in the text. The fresh connection of another process, or of the same pid after an `exec` (macOS), gets no `Hello`;
- M2S1-19, with the real `atriumd`:
  - it sends nothing before `Hello`, also when it is full: a client that only connects reads no byte; once it sends `Hello`, it gets the refusal. A part of a `Hello`, and one that can't be parsed, get no answer;
  - after `Incompatible` the client reads the end of the stream while the connection still exists (on macOS `LOCAL_PEERTOKEN` still answers); `atriumd` lets go when the client closes, and after `REFUSAL_CLOSE_WAIT` when the client doesn't, also when the client keeps sending;
  - an `Incompatible` whose write fails, and one whose write a test holds for longer than `REFUSAL_PATIENCE`: the connection is closed at once, without `REFUSAL_CLOSE_WAIT`;
  - the bounds of its requirement 2, each with the other one full and with both full; apps that got a place and keep it don't count any more;
  - with every place held by connections that send a refused `Hello` late and never close, the app's own client (`atrium-client`) gets its place before it gives up;
  - it stops within its limits while connections are in each of the waits and one refusal can't be written;
  - macOS: a test reads the source of `atriumd`'s `main`: `drop_inherited_sockets(Replace)` is its first statement. *Catches* a thread or a file before it, which the next rows don't see;
  - macOS: started with a socket as descriptor 2, others as 20 (a listener) and as a number above 1,000, a copy of one of them, a pipe and a file, and with descriptors 0 and 1 closed: it has `/dev/null` as 0, 1 and 2, no socket is left, and the pipe and the file are, before it does anything else;
  - macOS: with `--help` and a socket as descriptor 1, nothing reaches the socket. *Catches* rule 3 after the arguments;
  - macOS: with a socket as descriptor 2, a hook makes `drop_inherited_sockets` fail, once while it lists the descriptors and once while it replaces one: `atriumd` exits with a failure and nothing reaches the socket. *Catches* an error that is logged or ignored. The hook exists only with `atrium-host`'s `test-support` feature;
- M2S1-20, macOS. The test process has a socket open that isn't close-on-exec, which is what a program started in the wrong moment sees:
  - the programs that `spawn_recorded`, each of the two version queries and `CommandNotifier` start (a test program in place of `claude`, `codex` and `osascript`) don't have the socket. *Catches* each place without `without_sockets`;
  - a file passed on with `inherit` still arrives. *Catches* a child that marks every descriptor;
  - if the child can't list its descriptors, the program doesn't start. *Catches* an ignored error;
  - while a test holds one child before its `exec`, a start on another thread finishes. *Catches* a lock inside `without_sockets`;
- M2S1-20, both systems: a test reads the sources of the crates that `atriumd` is made of and fails if a process is started in a place that isn't on its list. *Catches* a new place that nobody looked at;
- M2S1-07b, with the real `atriumd`:
  - both modes of `replace`, with a place and without one. From a `Dev` connection, from a peer that isn't the app, and with the same protocol version nothing stops; an answer that can't be written stops nothing; the app can still check the answer of a daemon that is stopping;
  - macOS: the app's process asks for a replacement, but a byte waits after its `Hello`, or the connection is its descriptor 2: "unverified client", and nothing stops, with a place and without one. *Catches* `verify_app_peer` in place of `verify_app_connection`;
  - macOS: after `Welcome` a child of the app sends input for a terminal in a binary stream frame: the terminal gets nothing, and the connection is closed. *Catches* stream frames that skip `still_holds`. For the other messages `m1_65_app_peer_holder.rs` does this already;
- the rows that need a really reused pid on macOS are ignored tests in `m2s1_daemon_peer_hostile_macos.rs`, started by hand: the reuse took 95 to 183 s in the spike. They are the one exception to §8's rule on un-ignored stubs. The two pid-reuse stubs in `m2s1_daemon_peer.rs` run in CI, with an exit or an `exec` in place of the reuse;
- a fabricated handshake whose `daemon_pid` differs from the peer is dropped, with no signal;
- a peer that exits between accept and inspection (pid reused) isn't accepted;
- a lock file naming another process doesn't help;
- the old daemon exits and its pid is reused between the re-check and the stop: on Linux `pidfd_send_signal` gets `ESRCH` and the reused process is untouched; with `replace` nothing is signalled at all.

**S17. The stable Atrium is isolated.** `scripts/install-stable <ref>`:
- builds `--profile perf`;
- installs binaries mode 0755 and folders mode 0755, owned by the user (S16 refuses anything group- or world-writable);
- installs one versioned layout per OS under a dedicated **stable root** that holds `.atrium-install-root` and nothing but commit folders:
  - Linux: `~/.local/opt/atrium-stable/<commit>/{atrium,atriumd}`;
  - macOS: `~/Library/Application Support/Atrium Stable/<commit>/Atrium.app` (both binaries in `Contents/MacOS`);
- keeps the 3 newest commits, and never deletes the folder of a running daemon (checked through the lock file);
- installs a launcher, `~/.local/bin/atrium-stable` (a script; it is not part of the trust check), that sets `ATRIUM_HOME` to `~/.local/share/atrium-stable` (macOS: `~/Library/Application Support/Atrium Stable Data`) and runs the newest commit's app.

**It installs only a commit that checks its daemon (S16).** After resolving `<ref>`, it reads `crates/atrium-host/src/peer.rs` **at that commit** and requires the running system's line, exactly `pub const LINUX_DAEMON_CHECK: bool = true;` or `pub const MACOS_DAEMON_CHECK: bool = true;`. If the file or the line is missing, or the value is `false`, it refuses before building anything. The installer's own revision doesn't matter.

Development runs keep the default paths; the stable socket, lock, identity, database and slots (S8) never meet them. "Keep agents running" stays off for the stable install.

**Test:** idempotent installs; two retained versions; upgrade then pruning to 3 with the running one kept; an unrelated folder in the stable root is ignored by S16; a development run alongside the stable one changes no file under the stable home; on each system, a commit whose constant is `false` or missing is refused, also when a newer checkout runs the installer.

**S18. Changes can show committed work in any worktree.** `DiffScope::SinceBase` works for every kind of worktree that has a `base`. It compares against `merge-base(HEAD, base.commit)`, or gives `Precondition` when there is none.
- `Owned`: the base recorded at creation.
- `Discovered`: on discovery, the main checkout's current branch and its commit (automatic-safe `rev-parse`). `Main`: none.
- `SetWorktreeBase` (any kind) resolves a ref name the user picked to a commit and stores it; the dialog offers "re-resolve" by sending it again.

**Test:** an external worker creates a worktree, commits, and the user picks `dev`: `SinceBase` lists exactly the committed files; a base with no merge-base gives `Precondition`.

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
| `GIT_STDERR_TAIL_BYTES` | 16 KiB | | `MAX_GIT_OUTPUT_BYTES` | 64 MiB (status: `overflow`; diff: `omitted_files`/`truncated`) |
| `MAX_DIFF_FILES` | 1,000 | | `MAX_FILE_DIFF_BYTES` / `MAX_DIFF_LINE_BYTES` | 4 MiB / 16 KiB |
| `MAX_COMMIT_MESSAGE_BYTES` / `MAX_COMMIT_FILES` | 64 KiB / 1,000 | | `PREVIEW_TTL` | 10 min |
| `MAX_TERMINALS` / `MAX_TERMINALS_PER_WORKTREE` / `TERMINALS_EXITED_KEPT` | 32 / 8 / 32 | | `TERMINAL_INPUT_QUEUE_BYTES` | 256 KiB |
| `TERMINAL_HANGUP_GRACE` | 2 s | | `TERMINAL_COLS` / `TERMINAL_ROWS` | 2..=1000 / 1..=500 |
| `MAX_STREAMS_PER_CONNECTION` | 64 | | `STREAM_FRAME_BYTES` / `MAX_STREAM_QUEUE_BYTES` | 64 KiB / 4 MiB |
| `BLOCKS_STOP_ALL` | 64 (blocks are never dropped) | | `MAX_TEXT_BYTES` | 4 KiB |
| `MAX_FILE_DIFF_RESPONSE_BYTES` / `MAX_DIFF_SUMMARY_BYTES` | 4 MiB / 4 MiB (serialized) | | `MAX_CONFLICT_PATHS` / `MAX_NOTICES` | 100 / 20 |
| `MAX_BLOCKERS` / `MAX_ENV_VARS` | 20 / 32 | | `MAX_REF_BYTES` | 255 |
| `MAX_PR_TITLE_BYTES` / `MAX_PR_BODY_BYTES` | 256 / 64 KiB | | `MAX_REMOTE_NAME_BYTES` / `MAX_CHECK_NAME_BYTES` | 64 / 64 |
| `MAX_CONFIG_ERROR_BYTES` / `MAX_CHECK_ERROR_BYTES` (CR-28) | 256 / 256 | | `CHECK_OUTPUT_HEAD_BYTES` | 1 MiB (the head of `MAX_CHECK_OUTPUT_BYTES`) |

**The handshake's limits (S16),** on every system. M2S1-19 sets the ones that aren't M1's:

| Constant | Where | Value | What it bounds |
|---|---|---|---|
| `HELLO_TIMEOUT` (M1) | `limits.rs` | 5 s | the wait for a whole `Hello`, from the moment the daemon starts to read |
| `REFUSAL_PATIENCE` (M1) | `server.rs` | 2 s | writing the whole `Incompatible` and closing the sending half |
| `REFUSAL_CLOSE_WAIT` | `server.rs` | 2 s | after that, the wait for the client's close |
| `APP_PLACE_WAIT` | `server.rs` | 10 s | the waiting app's wait for a place: 5 + 2 + 2, the longest that a refused connection holds one, and 1 to spare |
| `ANSWER_TIMEOUT` | `connection.rs` (client) | 14 s | from the client's `Hello` to the whole first frame, for a replacement too: 10 + 2 (`APP_PLACE_WAIT`, then `REFUSAL_PATIENCE`), and 2 to spare. The app's `Hello` is there before its wait ends, so `HELLO_TIMEOUT` isn't part of the sum |
| `FINISH_PATIENCE` (M1) | `server.rs` | 2 s | once the daemon is stopping, everything that is left of all connections together. No connection gets a time of its own on top |
| `max_refusals` (M1: `MAX_REFUSALS`) | daemon `lib.rs` | 8 | each of the two groups without a place (§8, M2S1-19) |

A test computes both sums from the constants themselves, so a change of one fails it.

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
   - workers' worktrees appear as discovered worktrees, with `dev` as their base (S18);
   - the task's Definition of Done runs from Checks;
   - Changes reviews it;
   - it reaches `dev` through a pull request (`docs/agents/WORKFLOW.md`);
   - inbox and `⌘J` are used throughout.

   Record it in `docs/demos/M2S1-move-in.md`, and friction in `docs/agents/move-in-friction.md`.
5. After sign-off, `main` moves and the stable install is redone from `main`.

Claude Code on its own, `scripts/agent-run` and the `agy` hook stay unchanged.

## 7. Open questions (for the driver)

1. **S1, the presets [D-013, Pedro].** Recommendation: adopt the table. Rules keep rev 4's per-part authority, and the table only fills uncovered parts.
2. **S2, trust and opt-in automatic checks [D-013, Pedro].** Recommendation: adopt.
3. **S16, daemon identity [D-013, Pedro].** Recommendation: keep it in stage 1, as Astra asked, pinned to the connection as M1's peer check is. Replacement uses no pid signal on macOS, so no residual signal race is left to accept. The alternative is to defer it to M8, which would need an explicit security exception: until then a stray process on the socket could fabricate UI state and previews.

**All three were adopted by rodrigo on 2026-12-13 (D-245) and confirmed by Pedro on 2026-12-14 (D-P002).**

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
| M2S1-06 | Policy (S1) | Opus 5.5 | Neon high + Codex | freeze |
| M2S1-07a | Daemon: workspaces, worktrees, git ops, checks, blocks, sessions, recovery | Sol 6.1 | Sonnet / Opus | 02, 03, 04, 05, 06, 08, #68 |
| M2S1-07b | Daemon: streams, lanes, terminals | Sol 6.1 | Neon / Argon | 04, 05, 07a, 19, #68 |
| M2S1-08 | Attention: `ChecksFailed` | Sonnet 5.5 | Neon medium | freeze |
| M2S1-09 | Client, bridge, daemon identity (S16, Linux) | Sonnet 5.5 | Codex | freeze; 07b for live tests |
| M2S1-10 | UI: wiring, sidebar, settings, new thread, header, rule scope, archive | Opus 5.5 | Codex + screenshots | 07a, 09 |
| M2S1-11 | UI: Changes, commit, push, PR, merge | Opus 5.5 | Codex + screenshots | 10 |
| M2S1-12 | UI: Terminal, Checks, inbox card | Opus 5.5 | Codex + screenshots | 11, 07b |
| M2S1-13a | TS generation, serde shapes | Hydrogen / Neon medium | Sonnet | freeze |
| M2S1-13b | Adversarial suite (every §4 Test, hostile) | Argon / Neon high | Opus | 06, 07a, 07b, 09 |
| M2S1-14 | Performance harnesses, Linux runs | Sonnet 5.5 | Codex | 12 |
| M2S1-15 | `atrium.toml`, `install-stable`, demo | Sonnet 5.5 | Codex | 12, 13b |
| M2S1-16 | Follow-ups from M2S1-01 (empty with a note if none) | per its paths | cross-provider | 01, 17 |
| M2S1-17 | Thinking in the transcript (CR-27) | Sonnet 5.5 | Codex + screenshots | freeze |
| M2S1-18 | Daemon identity on macOS (S16) | on Pedro's machine; model per PLAN §8.2 | cross-provider | 09, 19, 20, S16's macOS demonstration |
| M2S1-19 | `atriumd`'s rules 1 to 3 for S16's step 7 | on Pedro's machine; model per PLAN §8.2 | cross-provider | #44 (merged) |
| M2S1-20 | `atriumd` keeps its connections to itself (S16, rule 4) | on Pedro's machine; model per PLAN §8.2 | cross-provider | freeze |

That makes **22 tasks**.
- **First wave after the freeze:** 02, 03, 04, 05, 08 and 13a. M2S1-01 starts once the contract is approved.
- **Then:** 06, 07a, 07b, 09 and 17; then 10 → 11 → 12; then 13b, 14 and 15. M2S1-18 runs on a Mac any time after 09, 19, 20 and the demonstration, and before the stage gate. M2S1-20 can run beside any of them. `server.rs` goes from M2S1-19 to 07b; any other issue that needs it takes a turn before, between or after them.

**M2S1-01** must:
1. report "go" or "no-go" with recorded evidence on:
   - whether `Agent` and `run_in_background` completions reach an idle `claude -p` stream-json session;
   - how `Agent` subagents' calls reach the gate, and with what verdicts under Normal, Trusted and FullAccess;
   - the asks per hour from S1 and D-218, from a replayed session's commands;
2. list every change needed, with paths, so that the orchestrator can assign them to M2S1-16 (or file a CR) before "go".

**M2S1-02** must:
1. follow S4–S7 and S9 and their Tests, under git 2.39 and the current git;
2. treat every path the client gives literally (`GIT_LITERAL_PATHSPECS=1`, or `:(top,literal)` in a command that runs hooks) and apply the `FileId` checks to it;
3. diff:
   - `SinceBase` follows S18;
   - `Uncommitted` compares against HEAD, or against the empty tree when HEAD is unborn;
   - symlinks show their target text;
   - `Full` context is capped by `MAX_FILE_DIFF_BYTES` with `truncated`;
4. handle conflicted files: listed, with no hunks;
5. leave the real index untouched in `tree_fingerprint`;
6. honour every deadline and cancel token, leaving no process behind (S13).

**M2S1-03** must:
1. parse §3.7 exactly, passing every fixture;
2. report errors on `env` values that reference anything beyond `${ATRIUM_SHARED_DIR}`, `${ATRIUM_WORKTREE}`, `${ATRIUM_ROOT}` and `${HOME}`, and on the refused `env` keys (`PATH`, `HOME`, `SHELL`, `LD_*`, `DYLD_*`, `ATRIUM_*`);
3. follow the `RunSink` order and its `updated` failure rule, tested with cancel during `prepare` and a store that fails mid-run;
4. queue FIFO per workspace:
   - a queued AfterTurn run is `Superseded` by a newer AfterTurn run of the same worktree;
   - Manual runs are never superseded;
5. run `prepare` as result 0;
6. run each check under `/bin/sh -c`, with stdin `/dev/null`, one pipe for output, the daemon's environment without `ATRIUM_*` plus the `ATRIUM_*` run variables and the config's `env`;
7. on timeout, SIGTERM then SIGKILL after `CHECK_KILL_GRACE` for the whole group: `request_stop`, then `wait_group_exited` for at most that long, then `terminate` with no grace. Take the exit code or signal from `wait_exited`;
8. compute `changed_during_run` from the before and after fingerprints, or `None` if either one failed or the run started no check process;
9. follow S8, S13, S15 and the `RunSink` order;
10. keep two runners with distinct `RunnerConfig.data_dir`s in one process fully apart: logs, slot folders and markers.

**M2S1-04** must:
1. implement `Pty` and `kill_recorded_session` to S10 and S13, on Linux (`/proc` session ids) and macOS (`proc_listallpids` / `proc_pidinfo`);
2. leak no fd above 2 into the shell;
3. document the boundary.

**M2S1-05** must:
1. register and apply the frozen migration 0002 (DDL changes are a CR), tested from an M1 database with data, with rollback on a forced failure;
2. implement every `WorkspaceStore` method, including the S12 rule and S15's pruning order;
3. keep closing writes (run and terminal ends, `process_clear`) working while read-only.

**M2S1-06** must:
1. implement S1 and its Test;
2. leave rev 4's and D-218's suites unchanged and passing, except the FullAccess rows that D-P003 moves from Ask to Allow, each citing it;
3. implement §3.4's workspace rules: precedence, the pairing check, remembering an approval for the workspace, and creating a Workspace rule only for a workspace that exists;
4. update the Security page's note to rev 4 §9's text.

**M2S1-07a** must:
1. validate roots:
   - absolute, canonical, a main worktree;
   - git at least 2.39;
   - not `/`, `~` or Atrium's folders;
   - not already in a live workspace;
2. run discovery up to `MAX_WORKTREES_TOTAL`, setting S18's default base;
3. hold the root write lock as S3 says;
4. wire `sessions.rs`: cwd, the gate's `folder`/`git_dirs`/`workspace_id`, and `PermissionPolicy::Ask` for Careful, Normal and Trusted;
5. implement S2, S3, S6, S7, S9, S12, S13, S14 and S18 through the daemon, with socket tests for every command and every error code;
6. run recovery in this order: processes, operations, worktree intents, lock files, orphan logs, discovery.

**M2S1-07b** must:
1. implement stream frames in both directions;
2. implement S10 and S14's lanes, and their Tests;
3. drain the terminal reader while no client is attached;
4. act on `Hello.replace` as S16's "Replacing an older daemon" says, in `server.rs`, with its Test rows. There is one decision, used with a place and without one. The check is `verify_app_connection`, never `verify_app_peer` alone;
5. ask `VerifiedApp::still_holds` for every message from the app after `Welcome`, the binary stream frames included (`m1.md` §4, rule 2);
6. pass its S16 rows on a Mac, and write the hostile versions of the macOS ones; if it merges after M2S1-18, also run a real replacement of an older `atriumd` by the app there.

**M2S1-08** must: rank `ChecksFailed` below `CleanupUnverified`, keep the attention fields, and honour `notify_checks_failed`.

**M2S1-09** must:
1. route each stream to the window that attached it, accepting input only from that window;
2. keep a terminal attached across `needs_resync`;
3. carry binary data over the Tauri channel;
4. register its commands in `src-tauri/src/lib.rs`;
5. implement S16 on Linux (`verify_daemon_peer` and the handshake and upgrade binding) and its Test's Linux rows; set `LINUX_DAEMON_CHECK`; on macOS, implement the interim rule and its Test rows. This machine can't run those: the handoff lists them, and they run on a Mac before M2S1-18 starts.

**M2S1-10, 11, 12** must:
1. build the views listed below, each with its loading, empty, error and blocked states, screenshotted light and dark;
2. send `RefreshWorktree` only on the gestures S9 lists;
3. route every shortcut through the palette and avoid collisions with existing ones;
4. let no UI-thread task exceed 50 ms during the benches.

The views:
- **10:**
  - **Sidebar:** workspaces → worktrees (`Main`, owned, discovered) → threads, with a checks badge and blocks with their actions;
  - **Add folder** (`⌘⇧O`);
  - **Workspace settings:** name, roots, preset, review and trust of `atrium.toml`, `auto_checks` with S2's text, slots, notifications;
  - **New thread** (`⌘N`): provider, preset, and location (new worktree with name and free-text base, existing worktree, or main checkout);
  - **Thread header:** branch, base, ahead count, preset, checks mode;
  - the rule editor's Workspace scope (`rule-form.ts`);
  - the Security page's text for S9, S10 and S16, S16's in both versions (`daemon_check_active()`);
  - **Archive dialog:** keep (the default), remove, delete if merged.
- **11:**
  - **Changes:** scope switch, a base picker (S18), file list (`j`/`k`), unified CodeMirror view (`n`/`p`), Refresh (`r`);
  - **Commit dialog:** S5's wording, "hooks run"; selecting one side of a listed rename selects both (S5, CR-37);
  - **Push dialog:** the preview, `Unknown` wording;
  - **PR dialog:** base, title, body, draft;
  - **Merge dialog:** the preview with blockers, and the `cleaned` result.
- **12:**
  - **Terminal tabs:** WebGL with a DOM fallback, fit addon, 10k lines of client scrollback, S11, the "[earlier output not kept]" line on reattach, dropped-input notice;
  - **Checks:** the run list, Run (`⌘⇧R`), Cancel (`⌘.`), the output view (S15), and the config banner;
  - the **`ChecksFailed` inbox card**, showing `attention_detail` with an Open action, and its rows in `inbox.ts`'s rank and group tables.

**M2S1-13a** must: keep `protocol.ts` generated and checked, and add serde shapes for every new type, including `StartThread` without `location`.

**M2S1-13b** must: write hostile versions of every §4 Test, including the rows of S1's table against hostile paths, S11 in `app/src/terminal/m2s1_adversarial.test.ts` and S17 in `app/scripts/test_m2s1_adversarial_install.py`. S16's macOS rows are not part of it: M2S1-18 writes their hostile versions, and M2S1-07b, 19 and 20 those of their own macOS rows, so this task doesn't wait for them.

**M2S1-14** must: commit a command for every §5 performance row, extend the M1 harnesses with the workspace load, and record the Linux numbers in `docs/spikes/M2S1-perf.md`.

**M2S1-15** must:
1. commit `atrium.toml` (§6);
2. commit `install-stable` to S17;
3. commit `m2s1_demo.py`, which drives the §8 views on a temporary repository, including an external worker worktree that commits before review (S18), and passes on both platforms;
4. confirm that the project's budget tests pass under the slot path.

**M2S1-16** must make the changes M2S1-01 listed, with fixtures and tests.

**M2S1-17** must:
1. **Claude Code:** pass `--thinking-display summarized` only to a CLI version shown to accept it. The flag isn't in `--help`, so an older or newer CLI that refuses it must not stop a session from starting; without the flag, thinking shows as time only.
2. **Codex:** send `summary: "auto"` with `turn/start`, unless the user's Codex configuration sets a summary itself.
3. set `elapsed_ms` in both normalizers as §3.4 says, with tests for interleaved blocks, a completion without a start, a stopped turn, a session that ends mid-block, a new incarnation, and two replays of one recording that give identical events;
4. show a "Thinking" section with the time, closed by default. It expands only when there is text, works from the keyboard, and renders the text through the same sanitized markdown path as replies. When the time is unknown it shows no time; with neither text nor time it shows nothing;
5. record live fixtures for both agents, each with and without text, scrubbed as M1's are. If a provider can't produce one of the four, say so in the handoff and cover that case with a synthetic fixture named as such;
6. update existing expected outputs only where reasoning completions appear or gain a time. The recorded inputs stay byte-identical, and the handoff lists each changed file.

**M2S1-18** must:
1. implement S16's macOS steps 1–7 with `before_hello`, `after_reply` and `is_same_process`;
2. let the client finish the check itself. A `CheckedPeer` carries what its own connection still has to pass, so that `connection.rs` can't mix up two connections:
   - right before `Hello`, on the same stream (macOS: `before_hello`, whose `Closed` is `CheckError::Gone`);
   - after the first frame is read whole and before it is parsed (macOS: `after_reply`), for `Welcome` and `Incompatible`, on an ordinary connection and on one that asks for a replacement. On Linux nothing is added to what M2S1-09 checks;
   - once the check is active, a `CheckedPeer` always has a pid, and the reply's `daemon_pid` must equal it. An ordinary connection looks at the lock again before it is used; a replacement doesn't, because the daemon may have let go of it;
3. end every attempt as the two tables under "Unreachable or refused" say, on both systems. `CheckError::Refused` then carries what T1, T2 and T3 need: the path, an `Option<u32>` for the pid, and whether `after_reply` gave `PeerError::Closed`;
4. do the app's half of the replacement as S16 says, on both systems. An `atriumd` from before M2S1-07b never says "replacement accepted", so such a daemon isn't replaced, as today;
5. write `own_daemon()` and use its one answer as S16 says, on both systems, and remove `own_install()`. `ATRIUM_DAEMON` in debug builds stays as it is;
6. set `MACOS_DAEMON_CHECK` last, once M2S1-19 and 20 are in, and remove the interim rule's branches and tests;
7. pass its rows of the Test, on both systems, and write the hostile versions of the macOS ones (not those of M2S1-19, 20 and 07b);
8. if it merges after M2S1-07b, run a real replacement of an older `atriumd` by the app on a Mac. Otherwise 07b does.

**M2S1-19** must:
1. implement rules 1 to 3 under "What `atriumd` does for step 7", and their Test rows, with the hostile version of the macOS row in `m2s1_step7.rs`. Rules 1 and 2 hold on every system, rule 3 on macOS only;
2. keep the connections without a place bounded. The accept loop looks at one new connection at a time: with a free place and no app waiting, it gets the place. Otherwise `verify_app_peer` says at once, before any bound is touched, to which of two groups it goes. Each has `max_refusals` members, and past that a connection is closed at once, with no byte sent and no task started:
   - **not the app's:** it waits at most `HELLO_TIMEOUT` for `Hello`, and then every `Hello` is answered "too many clients". If anything else comes, or nothing, it is closed with no byte sent;
   - **the app's:** it waits at most `APP_PLACE_WAIT` for a place. The apps that wait get free places first, in the order in which they came. With the place it leaves the group and is an ordinary connection, with a whole `HELLO_TIMEOUT` for its `Hello`. If none frees, it is refused like the others;
3. make sure of what follows from that:
   - a connection holds a place (`MAX_CONNECTIONS`), or is a member of one group, never both, and keeps it until it ends, the wait after `Incompatible` included;
   - `refusals_in_flight` counts both groups, so it is never above 2 × `max_refusals`;
   - peers that fail `verify_app_peer` can't keep the app from waiting for a place (gate review N11). A peer that the app gave its connection to passes that check, as `m1.md` §4 says, and can take one of the app's 8; it still gets no `Welcome`;
   - when the daemon stops, a connection that still waits for a place or for `Hello` ends at once, and what is left of the others ends within `FINISH_PATIENCE`. Draining (`WhenIdle`) isn't stopping yet;
4. set §5's limits for the handshake, the client's `ANSWER_TIMEOUT` included, in the same pull request;
5. leave `replace` as it is: until M2S1-07b the daemon ignores it.

**M2S1-20** must:
1. implement `without_sockets` (§3.5) and use it at every place that §2 names. It makes the child look at its own descriptors, as `Pty::spawn`'s child does, so it needs no lock and changes nothing in this process;
2. leave the other starts as they are: `Pty::spawn` marks every descriptor itself, the login shell ends before the daemon binds, and the systemd command in `lifecycle.rs` exists only on Linux;
3. measure what a start costs with it and without it in a loaded `atriumd` on a Mac, and write both numbers in the handoff;
4. pass its Test rows, with their hostile versions, on a Mac.

M2S1-18 doesn't wait for 10 or 15: the stage gate checks that the Security page and `install-stable` followed the constant.

**Gate review plan.**
1. **Before dispatch:**
   - Astra approves this contract;
   - rodrigo approves;
   - S1, S2 and S16 are decided (rodrigo, D-245; Pedro, D-P002);
   - **S16's macOS mechanism is demonstrated on macOS (Pedro) before M2S1-18 starts:** a spike runs steps 1–6 against a sibling daemon, a replaced binary and a pid-reuse case. Done: `docs/spikes/S16-macos-identity.md`. Five of the six steps work as written. Step 1 needed a clarification, and S16 gained step 7 and `atriumd`'s rules for it (#43, with Astra's review before M2S1-18 starts);
   - Astra reviews the generated contract code (`lib.rs` files, the schema, the protocol, `peer.rs`/`supervise.rs` declarations, the §3.7 fixtures) before the freeze is declared.
2. **Each task:** the D-120 task gate.
3. **Stage gate:**
   - `dev` is green on both platforms, with `m1_demo.py` at 27/27 and `m2s1_demo.py` passing;
   - §5's performance rows are met on both platforms;
   - M2S1-18 is merged: no platform ships stage 1 without S16;
   - on a Mac, with 10, 15 and 18 merged, the orchestrator checks that the Security page shows S16's active text, that `install-stable` installs the current commit, and that it refuses a commit from before M2S1-18;
   - the §6 move-in rehearsal is recorded.
4. **Reviews:**
   - Astra: architecture;
   - Neon high, in Argon's role: §4 security;
   - Opus integrates.
5. **Sign-off:** the driver signs off; `main` moves.

## Appendix A. Round 6 findings → draft 7

| # | Resolution |
|---|---|
| 1 | S16's macOS step is rewritten. Every bare-pid inspection is bracketed by `PROC_PIDUNIQIDENTIFIERINFO` checks tied to the audit token's `pidversion`, and the token's `p_uniqueid` is kept. The main executable mapping is identified explicitly, and its device and inode are compared with the same open descriptor whose owner and mode are checked. "Never by reopening the path" becomes "pathname metadata alone is never trusted". Tests cover pid reuse between the Security lookup and the region inspection, a binary replaced at the same path, and missing or wrong-region metadata. A pre-freeze item has Pedro demonstrate the mechanism on macOS. A `SecCode`-only comparison was considered and rejected: the static-code APIs take a path, not a descriptor. |

## Appendix B. Draft 7 → draft 8 (D-245, CR-27)

| Change | Where |
|---|---|
| S1, S2 and S16 adopted by rodrigo; Pedro's confirmation open | status, §7, §8 |
| S16's macOS half moved to M2S1-18, gated by the demonstration; until then macOS on `dev` follows the interim rule, and `install-stable` refuses any commit without the check | §2, §3.5, S16, S17, §8 |
| `MessageCompleted.elapsed_ms` and the thinking section (M2S1-17) | §1, §2, §3.4, §8 |

Reviews of draft 8, all findings applied: `docs/agents/reviews/M2-stage1-contract-draft8-round1.md` (10) and `-round2.md` (3).

## Appendix C. S16 on macOS after the demonstration (#43)

| Change | Where |
|---|---|
| Step 7 ties the handshake to the verified process; steps 1 to 6 alone accept a connection that another process holds | §3.5, S16 and its Test, §8 |
| Three rules for `atriumd`, owned by the new task M2S1-19, which takes `server.rs` before M2S1-07b | §2, S16, §8 |
| The app's own path on macOS is in the kernel's spelling | S16 |

After Astra's round 4 (ten findings, `docs/agents/reviews/contract-s16-macos-round4-astra.md`), as reworked after round 5 (`contract-s16-macos-round5.md`):

| # | Change | Where |
|---|---|---|
| 1 | The look at the waiting bytes comes last, right before `Hello`. S16 says what step 7 shows and what stays open | §3.5, S16 |
| 2 | Rule 4: no program that `atriumd` starts gets a connection. New task M2S1-20, before M2S1-18 | §2, §3.5, S16, §8 |
| 3 | A replacement needs `verify_app_connection`; who may ask, and in which order the daemon answers and stops | S16, §8 (07b) |
| 4 | The client's side of step 7 has an owner, M2S1-18, with the paths it needs; `is_same_process` | §2, §3.5, §8 |
| 5 | One value for every wait, and the client's limit longer than the daemon's | §5 |
| 6 | The two groups without a place, and what N11 promises | §8 (19) |
| 7 | Unreachable or refused, as two tables with one text for each end (round 6); "replacement accepted" | S16 |
| 8 | `own_daemon()` gives the install and the daemon's path from one look, once | §3.5, S16, §8 (18) |
| 9 | `drop_inherited_sockets`, with its order and its failure | §3.5, S16 |
| 10 | More Test rows, with the order of steps forced | S16 |

Evidence: `docs/spikes/S16-macos-identity.md` (#7), and the experiments in `docs/agents/handoffs/contract-s16-macos.md`.
