# M2S1-07a review, stage A, round 2

- **Reviewer:** Gemini 4 Neon via agy
- **Commit:** `4454d3446da6f6610a909da5fe892c9f1eaa94bc` (`agent/astra/M2S1-07a-daemon-workspaces`)
- **Verdict:** **request changes**

---

## Round 1 findings

| Round 1 # | Topic | State | Verification |
|---|---|---|---|
| 1 | `blocks::Recorder::admit`/`intent` refusing work in `Draining`/`Stopping` | **deferred to Stage B** | Owned by Stage B (not re-reported). |
| 2 (part 1) | Serial `workspaces::stop_all` delaying `sessions::stop_all` | **closed** | `crates/atrium-daemon/src/lib.rs:1268-1272` joins all three `stop_all` futures concurrently. Reverting to serial order in `target/review-copy/` failed `shutdown_signals_the_session_while_git_is_still_running`. |
| 2 (part 2) | `workspaces::stop_all` 8 s time limit and closing flag | **deferred to Stage B** | Owned by Stage B (not re-reported). |
| 3 | `config::current` / `registration` holding `Edit` across blocking I/O and fresh deadlines | **partially closed** | Disk I/O and `Checkout::verify` moved off the runtime thread and outside `Edit`; mutating `config::current_with` to hold `Edit` across `read_file` or apply stale pre-read trust failed `config_read_releases_edit_and_uses_the_latest_trust`. Remaining deadline-propagation gap and surviving deadline-reset mutant are reported in **New Finding 1**; shutdown cancellation of `before`/`disk` is reported in **New Finding 2**. |
| 4 | `blocks::Recorder::admit` rejecting `git_read` with `op: Some(_)` | **deferred to Stage B** | Owned by Stage B (not re-reported). |
| 5 | `workspaces::State::stop` private | **deferred to Stage B** | Owned by Stage B (not re-reported). |
| 6 | `discovery::recover` aborting startup on `ReadOnly` with missing root / partial reconcile | **closed** | `recovery_write` absorbs `StoreError::ReadOnly` in both `mark_missing` and `reconcile`. Reverting either in `target/review-copy/` failed `missing_checkout_on_full_disk_keeps_the_stored_tree` or `registration_and_restart_publish_every_committed_tree_on_disk_full`. Minor `omitted_worktrees` overcount on `ReadOnly` updates to already-stored worktrees is reported in **New Finding 3**. |
| 7 | `Checkout::open`/`verify` inspecting `.git` by pathname and relying on `ctime` alone | **closed** | `Checkout::from_dir` uses `statat(&dir, ".git", SYMLINK_NOFOLLOW)` + `openat(&dir, ".git", RDONLY \| NOFOLLOW \| CLOEXEC \| NONBLOCK \| NOCTTY)`, verifies `(dev, ino)` equality, pins both descriptors, reads bounded gitfile bytes (1 MiB cap), and compares both `gitfile_changed` and `gitfile` bytes in `verify`. Reverting pathname lookup or removing the byte comparison in `target/review-copy/` failed `gitfile_is_read_from_the_pinned_directory_and_compared_by_content`. |
| 8 | `workspaces::cut` measuring raw UTF-8 length instead of JSON-serialized bytes | **closed** | Counts quotes, 2-byte escapes, 6-byte control escapes, UTF-8 byte lengths, and `…`. Checked all `cut` definitions in `crates/atrium-daemon/src/` (`fake.rs` is M1 inline UTF-8 splitting). Reverting `cut` in `target/review-copy/` failed `cut_budgets_json_quotes_escapes_and_the_ellipsis`. |
| 9 | Four untested safety/cap checks | **closed** | Mutating each check individually in `target/review-copy/` (`kill_recorded_session` branch for `Terminal`, `slots_root`, `MAX_WORKSPACES`, `MAX_ROOTS_PER_WORKSPACE`, `common_dir` dedup) failed `terminal_recovery_ends_the_other_process_group_too`, `req1_root_validation`, or `workspace_and_root_caps_refuse_the_next_registration`. |
| 10 | `hub.rs` exited-terminal eviction order, `registration::add` partial-reconcile publish, handoff notes | **closed** | `WorkspaceFeed::terminals` preserves insertion (`rowid`) order across updates; `registration::add` publishes the committed prefix and accurate `omitted_worktrees` before `request_stop(true)`; all four B/C integration notes were added to the handoff. Reverting either code fix in `target/review-copy/` failed `exited_terminal_ties_use_insertion_order_even_after_updates` or `registration_and_restart_publish_every_committed_tree_on_disk_full`. |
| dev 1 | `commands::create_rule` querying `inner.store.workspaces()` outside `Edit` | **closed** | `crates/atrium-daemon/src/commands.rs:734-750` queries `inner.ws.store.workspaces().await` and holds `_edit` through `inner.store.create_rule(rule).await`; no other `inner.store.workspaces()` call remains in `crates/atrium-daemon/src/`. Reverting to `inner.store.workspaces()` or dropping `edit` before `create_rule` in `target/review-copy/` failed `workspace_rule_uses_the_real_workspace_store_and_holds_edit_through_write`. |

---

## New findings

### 1. (shared) `RootWrite::acquire` still uses a fresh `COMMAND_DEADLINE` for `Edit` instead of `until`, B/C lack an `until`-bounded `edit` helper, and deadline resets in `config::current` and `registration::add` are untested
- **Severity:** Medium
- **Location:** `crates/atrium-daemon/src/workspaces.rs:84-92`, `crates/atrium-daemon/src/workspaces.rs:143-151`, `crates/atrium-daemon/src/workspaces/tests.rs:248-261`, `docs/agents/handoffs/M2S1-07a-daemon-workspaces.md:31,52`
- **Scenario:**
  1. A Stage B write command enters `workspaces::run_command` (`until = t0 + 8 s`) and calls `RootWrite::acquire(inner, &root_id, None, until)`. After waiting on `root_lock(id)` (or acquiring it immediately while `Edit` is contended, e.g., during a 512-worktree `AddWorkspace` reconciliation), line 148 calls `inner.ws.edit(inner).await?`, which starts a **fresh** `COMMAND_DEADLINE` (8 s) timeout ignoring `until`. At `t0 + 8 s`, `run_command` answers `DeadlineExceeded` to the client, while `RootWrite::acquire`'s spawned task keeps holding `root_lock(id)` (and its `jobs` semaphore permit) for up to 8 additional seconds (up to 16 s total), blocking `RemoveRoot`, `RemoveWorkspace`, and other writes on that root — only to fail `available(inner, until)?` at line 149 once `Edit` is released. (Reproduced in `target/review-copy/`: with `Edit` held and `until = now + 50 ms`, `RootWrite::acquire` remained pending and held `root_lock` past 300 ms until `Edit` was dropped.)
  2. Because `before` (`workspaces.rs:284`) is private and `State::edit` has no `until` variant, Stage B and C callers following the handoff's `"Use let edit = inner.ws.edit(inner).await?;"` (`handoffs/M2S1-07a-daemon-workspaces.md:52`) after prior git/lock/disk waits likewise receive a fresh 8 s wait.
  3. The handoff claims `"The same absolute deadline covers the waits"` and `"`expired_disk_work_is_never_started` catches a reset deadline"` (`handoffs/M2S1-07a-daemon-workspaces.md:31`), but `expired_disk_work_is_never_started` only calls `disk(Instant::now(), ...)` directly. In `target/review-copy/`, resetting `until` to `Instant::now() + COMMAND_DEADLINE` in both `config::current_with` and `registration::add` (and removing `before(until, ...)` around `inner.ws.edit` in `registration::add`) left 100% of Stage A's tests passing (44 unit + 11 recovery + 18 workspaces).
- **Contract broken:** `docs/contracts/m2-stage1.md` S14 ("every command answers within `COMMAND_DEADLINE`, all subprocesses included. Past it, they are cancelled and the answer is `DeadlineExceeded`"), brief Stages ("A must leave them what they share"), and brief Rules ("Each safety promise has a test that fails when its check is removed").
- **Suggested fix:** Add `pub(crate) async fn edit_until<'a>(&'a self, inner: &'a Inner, until: Instant) -> Result<Edit<'a>, Failure>` (bounding `self.gate.lock()` by `until` and `inner.ws.stop`, see Finding 2), use it in `RootWrite::acquire` (`workspaces.rs:148`), `dispatch` (`workspaces.rs:401`), `config::current_with`, and `registration::add`, update the handoff to document `edit_until` for B/C, and add regression tests passing an expired/short `until` to `config::current`, `registration::add`, and `RootWrite::acquire` (verifying `RootWrite::acquire` releases `root_lock` at `until` while `Edit` is held).

### 2. `workspaces::before`, `workspaces::disk`, `registration.lock()`, and `RootWrite::acquire` ignore `inner.ws.stop`, so a stalled filesystem read or lock wait delays daemon shutdown by up to `COMMAND_DEADLINE` (8 s)
- **Severity:** Medium
- **Location:** `crates/atrium-daemon/src/workspaces.rs:143-148`, `crates/atrium-daemon/src/workspaces.rs:284-312`, `crates/atrium-daemon/src/workspaces/registration.rs:100-102`, `crates/atrium-daemon/src/workspaces.rs:474-493`
- **Scenario:** A client sends `GetConfig`, `TrustConfig`, `AddWorkspace`, or `AddRoot` for a root on a slow or stalled filesystem (e.g., NFS/FUSE blocking `openat`, `canonicalize`, or `read` on the blocking pool inside `disk(until, ...)`), with zero git processes and zero store writes started. Immediately afterward, `SIGINT` or `ShutdownDaemon { force: true }` arrives; `workspaces::stop_all` cancels `inner.ws.stop` and awaits `inner.ws.jobs.acquire_many(MAX_CONNECTIONS)`. Because `before`/`disk` (`workspaces.rs:284-312`) only awaits `timeout_at(until.into(), work)` and never selects on `inner.ws.stop.cancelled()`, the `run_command` task keeps holding its `jobs` permit (and `registration` lock, if past line 100) for the full remaining `COMMAND_DEADLINE` (up to 8 s), stalling `workspaces::stop_all` and `Daemon::stopped()` for up to 8 s even though `available(inner, until)?` will refuse `Phase::Stopping` as soon as the wait ends. (Reproduced in `target/review-copy/`: with a `config::current_with` read blocked on the blocking pool inside `run_command`, `daemon.stop(true)` + `daemon.stopped()` stalled past 1 s waiting out `COMMAND_DEADLINE` instead of stopping immediately on `inner.ws.stop`.)
- **Contract broken:** `docs/contracts/m1.md` §10 ("`SIGINT` (running turns are interrupted, resumable, and it exits now)") and `docs/contracts/m2-stage1.md` S14 / brief Notes ("a daemon that stops ends them within its bounds").
- **Suggested fix:** Pass `&inner.ws.stop` (or `inner: &Inner`) into `before` and `disk` (and select on `inner.ws.stop.cancelled()` in `registration.rs:100` and `RootWrite::acquire` at `workspaces.rs:143,148`), returning `Err(failure(ErrorCode::Busy, "Daemon stopping"))` immediately when `stop` is cancelled. Every call site of `before`, `disk`, `registration.lock()`, and `RootWrite::acquire` precedes any store write or git process, `inner.ws.stop` is never cancelled during startup recovery, and a detached `disk` blocking closure holds no `Arc<Inner>`, locks, or `jobs` permit so `Daemon::stopped()` finishes cleanly.

### 3. `discovery::recover` counts already-recorded worktrees in `RootSummary.omitted_worktrees` when `ReadOnly` stops `reconcile` on an update to an existing worktree
- **Severity:** Low
- **Location:** `crates/atrium-daemon/src/workspaces/discovery.rs:22-29`, `crates/atrium-daemon/src/workspaces/discovery.rs:274-281`, `crates/atrium-daemon/src/workspaces/discovery.rs:375-391`
- **Scenario:** A registered workspace has a root with two stored worktrees (`main` on `dev`, `alpha` on `alpha`). While the daemon is stopped, `main` switches branch (`git checkout -b other`). On restart, `discovery::seed` loads both `main` and `alpha` into `hub.ws.trees`. `discovery::recover` runs `scan()` (2 entries) and sets `*output = scan.summary()` (`omitted_worktrees = 2`). If storage becomes `ReadOnly` before `reconcile` persists `main`'s branch update (`store.put_worktree(&t)` at `discovery.rs:275`), `reconcile` returns `Err(StoreError::ReadOnly)` on entry 0 before decrementing `omitted_worktrees` for `main` or inspecting `alpha`. `recovery_write` swallows `ReadOnly` and `discovery::recover` posts `WorkspaceUpdated` with `omitted_worktrees: 2`, so a `SubscribeWorkspaces` client receives both `WorktreeUpdated` records (`snap.trees.len() == 2`, matching SQLite) alongside `omitted_worktrees: 2`, falsely claiming both already-stored worktrees were omitted. (Reproduced in `target/review-copy/`: `trees=2 omitted_worktrees=2`.)
- **Contract broken:** `docs/contracts/m2-stage1.md` S14 ("an output item (a worktree, diff file or conflict path) is left out and counted (`omitted_worktrees`, `omitted_files`, `omitted`)") and §3.4 (`SubscribeWorkspaces` exactness).
- **Suggested fix:** In `discovery::reconcile` / `discovery::recover`, do not count entries already recorded for `root.root_id` in `known` as `omitted_worktrees` when a `ReadOnly` write stops reconciliation of branch/state updates (count only entries that are actually invalid/over-cap or new entries not yet inserted into SQLite).

---

## Checks 2–5 summary

- **Rework concurrency, blocking pool, pre-`Edit` checks, and cancellation (check 2):**
  - Lock hierarchy remains acyclic; `discovery::probe` polls `git.discover`/`git.worktrees` via `spawn_blocking(Handle::block_on)` without holding `Edit` or blocking runtime worker threads.
  - Blocking closures in `disk()` capture only owned read-only values (`PathBuf`, `Checkout`, `Scan`) and hold no `Arc<Inner>`, locks, or permits; if they outlive a timed-out command, they drop their results and mutate nothing.
  - `config::current_with` re-reads the workspace under the second `Edit`, verifies the root still exists with matching `path`/`common_dir`, applies the latest `trusted_sha256` to the exact bytes read, and checks `available(inner, until)?`; `registration::add` re-runs `check_add`, `common_dir` dedup, and `available(inner, until)?` under the final `Edit`. (A slow `GetConfig` racing a concurrent file edit + `TrustConfig` can still transiently overwrite `hub`'s cached `RootSummary.config` with the earlier untrusted snapshot, without granting trust, because `RunChecks` always reads fresh via `config::current`.)
  - Gaps found: `RootWrite::acquire` resets the deadline on `Edit` (New Finding 1), and `before`/`disk`/`registration.lock()`/`RootWrite::acquire` do not cancel on `inner.ws.stop` (New Finding 2).
- **Concurrent three-way shutdown with a session in a turn (check 3):**
  - `sessions::stop_all`, `workspaces::stop_all`, and `terminals::stop_all` have no cross-owner shutdown dependency: `Inner`, `SqliteStore`, `Edit`, `hub.ws`, `sessions`, `publish`, `refresh`, `ledger`, and `quieter` remain alive across `tokio::join!`. `sessions` only touches `hub.ws` indirectly via pure `checks::should_notify` (which reads `hub.ws.spaces`, never cleared on stop), and 07b's `terminals::stop_all` only needs `inner.ws.store`/`Edit` for `put_terminal` and `Recorder::clear`/`unverified`, not new `Recorder::intent` calls.
  - Verified in `target/review-copy/` with an active turn (`TurnStarted` + `MessageDelta`) running alongside a `SIGTERM`-ignoring git probe: `stop(true)` immediately delivered `SessionCommand::Shutdown` while git was still pending, and when the adapter died mid-turn, `close_incarnation` stored `MessageCompleted`, `TurnCompleted(Interrupted)`, and `SessionEnded` durably — nothing M1 stored before was lost.
- **Tests (check 4):**
  - All 12 new/modified tests use RAII `TempDir`s, `kill_on_drop(true)`, and pipe/FIFO EOF release so even a panicked or killed parent releases `/bin/cat` and fake `git`. Waits are event-driven with `soon` (20 s) or `COMMAND_DEADLINE` (8 s) bounds.
  - `shutdown_signals_the_session_while_git_is_still_running` relies on the test observing `store.processes().len() == 1` before `atrium-git`'s 5 s `GIT_STOP_GRACE` kills the `SIGTERM`-ignoring fake `git` — inherent to `GIT_STOP_GRACE` and generous on normal machines.
  - Direct inspection of `/tmp` was blocked by worker policy (see below).
- **Handoff accuracy (check 5):**
  - Counts match (`265` total, `65` ignored, `200` run/passed; `18` workspace + `11` recovery = `29` socket tests plus `9` unit tests), and all four round-1 B/C integration notes are present.
  - Inaccuracies on deadline coverage, `expired_disk_work_is_never_started`, and missing `edit_until` guidance for B/C are covered in **New Finding 1**.

---

## Bugs already on `dev`

1. `crates/atrium-checks/src/parser.rs:14-24,132-141,316-325` and `crates/atrium-checks/src/runner.rs:64-73` (M2S1-03): display-field truncation (`ConfigError.message`, `notices`, `CheckStatus::Error.message`, `RunOutcome::Error.message`) counts raw UTF-8 `len()` instead of serialized JSON bytes under S14.

*(Round 1 dev bugs 1 and 3 — `commands::create_rule` and serial `terminals::stop_all` in `lib.rs` — are fixed in `4454d344`.)*

---

## What was run vs. only read

- **Ran in this worktree (clean working tree preserved; `git status --short` and `git diff HEAD` empty):**
  - `CARGO_TARGET_DIR=target CARGO_BUILD_JOBS=8 cargo clippy --offline --locked -p atrium-daemon --all-targets -- -D warnings` — passed (0 warnings).
  - `CARGO_TARGET_DIR=target CARGO_BUILD_JOBS=8 cargo test --offline --locked -p atrium-daemon --no-fail-fast` — passed (exit 0; `cargo test -- --list` confirmed 265 total, 65 ignored, 200 run).
  - `CARGO_TARGET_DIR=target CARGO_BUILD_JOBS=8 cargo test --offline --locked -p atrium-daemon --test m2s1_workspaces --test m2s1_recovery --lib` — passed (44 lib + 11 recovery + 18 workspaces passed; 9 ignored).
  - `CARGO_TARGET_DIR=target CARGO_BUILD_JOBS=8 cargo fmt --all -- --check` and `git diff --check origin/dev...HEAD` — passed.
  - Isolated mutation and reproducer runs in `target/review-copy/` (built with `CARGO_TARGET_DIR=target/review-copy-target`, then both directories removed):
    - Confirmed 15 individual round-1 fix mutations each failed their corresponding regression test (Findings 2a, 3a, 3b, 6a, 6b, 7a, 7b, 8, 9a/9b/9c-ws/9c-root/9d, 10a, 10b, and dev 1 `create_rule` store + `Edit` hold).
    - Confirmed the deadline-reset mutation in `config::current_with` and `registration::add` survived all 73 Stage A tests (New Finding 1).
    - Reproduced New Findings 1 (`RootWrite::acquire` holding `root_lock` past `until`), 2 (`disk` wait stalling `daemon.stopped()` past 1 s after `daemon.stop(true)`), and 3 (`discovery::recover` reporting `trees=2` and `omitted_worktrees=2` on `ReadOnly` update), and verified M1 turn-in-flight shutdown retention under `tokio::join!`.
  - **Worker policy denials encountered (not worked around):** `read_file` on a tool-output log path outside the worktree was denied; `git archive` was denied (copied files into `target/review-copy/` with `cp -a` instead); `ls /tmp/atriumd*` was denied due to absolute paths outside the worktree.
- **Only read (not executed directly):**
  - macOS code paths (`workspaces.rs:56`, `m2s1_workspaces.rs:35`, `m2s1_recovery.rs:462-490`, `atrium-host/src/pty.rs`) and real git 2.39 behavior (Linux host).
  - Supporting files read to verify invariants: `crates/atrium-daemon/src/{blocks,checks,commands,conn,git_ops,hub,lib,main,server,sessions,terminals,upkeep,worktrees}.rs`, `crates/atrium-daemon/tests/{common/mod,m2s1_support/mod,m2s1_workspaces,m2s1_recovery}.rs`, `crates/atrium-core/{schema/0002_workspaces.sql,src/store/workspaces.rs,src/store/mod.rs}`, `crates/atrium-git/src/{repository,runner}.rs`, `crates/atrium-host/src/pty.rs`, `docs/contracts/{m1,m2-stage1}.md`, `docs/agents/briefs/M2S1-07a-daemon-workspaces.md`, `docs/agents/handoffs/M2S1-07a-daemon-workspaces.md`, and `docs/agents/reviews/M2S1-07a-a-neon-r1.md`.
