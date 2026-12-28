# M2S1-07a review, stages A and B, round 4

**Reviewer** — Gemini 4 Neon via agy
**Commit** — `076c06e2208c986a914ced7c08d1ebafa0d785a0`
**Verdict — request changes**

This round makes real progress across Round 3's daemon-scoped findings: `IfMerged` now checks Main's direct branch, push errors drop git stderr entirely, process attribution for Main reads is fixed, lock recovery scans all interrupted writers and treats read errors conservatively, `run_to_end` is reverted so M1 exports drain, and `fits` catches most escaped JSON limits.

However, in this round's own daemon scope I reproduced eight bugs against unmodified production code (plus one test gap via mutation): a failed post-accept store write returning `Ok` while starting nothing (`git_ops` and `RemoveWorktree`), a `StorageReadOnly` regression that persists and broadcasts phantom `"It was never started"` operations, unaccepted `start_in` and creation reservations turning into listed `Interrupted { Unverified }` threads and permanent `Failed` worktrees on crash or busy undo, unbounded OS thread leaks in `disk`/`probe_with` when a filesystem hangs, resurrection of already-acknowledged `CleanupUnverified` blocks in `settle`/`Removal::run`, `Recorder::idle` returning while `process_intent` is still in flight, permanent wedging of `LockFile` blocks when a repository is deleted from disk, and four remaining S14 serialized-size bypasses.

## Round 3 findings

“Mutation caught” below means I reverted the fix in a disposable copy under `target/review-copy/` and observed the corresponding regression test fail.

| R3 # | Finding | State at HEAD |
|---|---|---|
| 1 | Removal destroys replacement checkout without inode reuse | **Deferred (out of scope).** Awaits #68 / `atrium-git` identity marks. |
| 2 | Stale record deletes branch in another repository | **Deferred (out of scope).** Awaits #68 / `atrium-git` identity marks. |
| 3 | Rename + recreate branch defeats ownership | **Deferred (out of scope).** Awaits #68 / `atrium-git` reflog witness. |
| 4 | `IfMerged` deletes only branch with unmerged work | **Fixed.** Compares against Main's direct checked-out branch, rejecting detached, unborn, alias, and checked-out targets. Mutation caught by `changes_base_cannot_authorize_deletion`. |
| 5 | Commit lands in replacement worktree at old path | **Deferred (out of scope).** Awaits #68 / `atrium-git` identity marks. |
| 6 | Push starts after `DeadlineExceeded` | **Partial.** `Decision::accept` stops starting after timeout on the first write, but post-accept store failures can still return `Ok` while starting nothing, unaccepted `git_ops` reservations persist and publish (including on `StorageReadOnly`), and unaccepted `CreateWorktree`/`start_in` reservations leak on crash or busy undo. See new findings 1–3. |
| 7 | Preview expires during locked revalidation | **Fixed in daemon.** Post-revalidation `in_time(expires)` added to `push` and `merge`. Mutation caught by `preview_expires_during_git_revalidation`. `atrium-git`'s own inner revalidation stays deferred (#70). |
| 8 | Decoded push credentials reach stored/displayed errors | **Fixed.** `unprinted` and `push_failed` strip git stderr on push preparation, revalidation, and execution; `redact` removed. Mutation caught by `decoded_push_secret_never_persists`. |
| 9 | Process starts after `Stopping` / `stop_all` | **Partial (in daemon scope).** Setting `closed` before `over.cancel()` and waiting on `gate` closes the recording-in-flight race (mutation caught by `closed_between_intent_and_spawn`), and `edit_to_start` ends the Edit wait on stop. However, disconnecting all three daemon `late_context` call sites survived the suite (new finding 9). The gap between `intent` and `spawn_recorded` stays deferred to `atrium-git`. |
| 10 | Interrupted writes leave lock files without blocks | **Partial.** `may_leave` no longer trusts `cleaned`, all interrupted ops are scanned before `put_git_op` pruning, all `refs/**/*.lock` are walked, and failed scans emit `CleanupUnverified` (mutations caught by `cleaned_write_can_leave_locks`, `older_interrupted_writer_survives_pruning`, `a_failed_look_for_locks_is_not_an_absence`). However, `settle` and `Removal::run` can resurrect an acknowledged `CleanupUnverified` block (new finding 5), and deleting a repo with a `LockFile` block wedges it permanently (new finding 7). |
| 11 | Branch lookup failure reported as successful removal | **Fixed in daemon.** `tip` requires exact `fatal: Needed a single revision` plus filesystem verification (`has_no_ref`). Mutation caught by `lookup_error_keeps_record` and `a_branch_that_cant_be_read_is_not_absent`. (`atrium-git`'s `optional` stays on `dev`.) |
| 12 | Merge preview records process against wrong worktree | **Fixed.** `PrepareMerge`, `SetWorktreeBase`, `RefreshWorktree` listing, creation/removal preflight, and discovery use `in_main`; `finish` resolves `HEAD` in `op.path()`. Mutation caught by `merge_probe_blocks_main`. |
| 13 | Filesystem waits outlive deadlines, retain locks, block shutdown | **Partial (in daemon scope).** Discovery `probe_with` releases `registration` on timeout/stop (mutation caught by `stalled_probe_releases_registration`), registration's final Edit uses `until`, `locks::recover` scans outside Edit, and stage B's own looks use `disk`. However, `disk` and `probe_with` spawn unbounded OS threads (new finding 4) and `Recorder::idle` misses in-flight `process_intent` calls (new finding 6). `atrium-git`'s own disk looks stay deferred. |
| 14 | `run_to_end` abandons M1 export | **Fixed.** `run_to_end` removed; `main.rs` matches `dev`; verified by `shutdown_drains_export` and `a_stop_leaves_a_look_at_the_disk_that_hangs`. |
| 15 | Semantic limits count raw bytes | **Partial.** `workspaces::fits` counts JSON quotes/escapes across most inputs and outputs (mutation caught by `escaped_semantic_boundaries`). Four daemon boundaries still bypass `fits` (new finding 8). |
| 16 | Birth window rejects slow legitimate creation | **Deferred (out of scope).** Awaits #68. |

## New findings

### 1. High — `Decision::accept` can answer `Ok` while a failing post-accept store write starts nothing

`crates/atrium-daemon/src/git_ops.rs:451-462`
`crates/atrium-daemon/src/worktrees/remove.rs:200-217`
`crates/atrium-daemon/src/commands.rs:246-287`

**Scenario.** Both `git_ops::begin` and `worktrees::remove::remove` call `decision.accept(inner, answer)` *before* a second fallible store write (`store.put_git_op(&summary)` for `Running` in `git_ops.rs:455`, and `save(&edit, &workspace, &t, |_| {})` with `WorktreeOp::Remove` in `remove.rs:208`). If that second write crosses `decision.until` (`COMMAND_DEADLINE`) and returns an error (such as `StoreError::ReadOnly` or a SQLite error), `run_decided` immediately returns `Ok(GitOpSummary { state: Running })` or `Ok(Value::Null)` to the client at the deadline. Meanwhile the handler catches the error, aborts without spawning `launch` or `Removal::run`, and in `remove.rs:211-216` rolls back `put_worktree(&now)` without posting any update to the hub — leaving the client waiting forever for a `WorktreeUpdated`/`WorktreeRemoved` that never arrives.

**Contract.** S14 requires long writes to answer at once and report their outcome through `GitOpUpdated` or `WorktreeUpdated`; the task brief (`M2S1-07a-daemon-workspaces.md`) states: "Persist, then publish, then act. ... A command whose store write fails changes nothing that a client can see."

**Reproduced.** Yes, against unmodified production code in `target/review-copy/` (`r4_repro_post_accept_failure_git_ops_and_remove`): delaying the second `put_git_op` / `put_worktree` past `COMMAND_DEADLINE` and returning `StoreError::ReadOnly` yielded `Ok(GitOpSummary { state: Running })` for `Commit` and `Ok(Value::Null)` for `RemoveWorktree`, while `git_ops::running == 0`, neither background task started, and the worktree record stayed untouched with no update posted.

**Suggested fix.** Never put a fallible write that can abort launch *after* `decision.accept`. Either complete the single durable write before committing acceptance (or after `decision.accept`, treat a failed promotion write as an admitted operation failure: for `RemoveWorktree`, publish `WorktreeUpdated(Failed)` and request stop if persistence fails rather than silently reverting after returning `Ok(Value::Null)`).

### 2. High — Unaccepted `git_ops` reservations persist in SQLite and overwrite the hub's latest op, including on `StorageReadOnly` (regression)

`crates/atrium-daemon/src/git_ops.rs:437-462`
`crates/atrium-daemon/src/hub.rs:514-525`

**Scenario.**
1. **Regression on `StorageReadOnly`:** `git_ops::begin` writes `reserved` with `state: GitOpState::Finished { outcome: Refused { code: Busy, message: "It was never started" } }` before writing `Running`. Because `SqliteStore`'s `ws_put_git_op` (`crates/atrium-core/src/store/workspaces.rs:956`) bypasses `self.writable()` for any `Finished` state, `put_git_op(&reserved)` succeeds even when storage is read-only. Then `put_git_op(&summary)` (`Running`) fails with `StoreError::ReadOnly`, and `git_ops.rs:458` executes `edit.post(ServerMessage::GitOpUpdated { op: reserved })`. Even though the command answers `ErrorCode::StorageReadOnly`, a phantom `"It was never started"` row is permanently persisted in SQLite (also triggering `GIT_OPS_KEPT_PER_WORKTREE` pruning of real history) and replaces the worktree's real latest op (e.g., `Committed`) in `hub.ws.latest` and on every subscribed client. Before `c31470c1`, `StorageReadOnly` wrote and posted nothing.
2. **On `DeadlineExceeded` or `Stopping`:** Whenever `decision.accept` refuses after `put_git_op(&reserved)` succeeds, `reserved` stays in SQLite for good (there is no `delete_git_op` in `WorkspaceStore`) and line 458 broadcasts `GitOpUpdated { op: reserved }` for an `op_id` the caller never received, overwriting `hub.ws.latest` for good (including after restart via `discovery::recover`).

**Contract.** §3.4 (`SubscribeWorkspaces` streams running ops and the last one per worktree); S14 (`DeadlineExceeded` means the command did not start); task brief: "A command whose store write fails changes nothing that a client can see."

**Reproduced.** Yes, through the socket against unmodified production code in `target/review-copy/` (`r4_socket_readonly_commit_leaves_phantom_op`): after a real `Committed` op, a `Commit` under `StorageReadOnly` returned `Code::StorageReadOnly`, yet `SubscribeWorkspaces` showed `Refused { Busy, "It was never started" }` as the worktree's latest op and SQLite retained 2 rows.

**Suggested fix.** Check `inner.store.storage_status()` under `Edit` before any store write in `begin`. Do not write and broadcast a permanent `Finished` dummy row into `git_ops`: wait to write `Running` until `Decision` decides (or, if reservation rows are kept for crash safety, add a store deletion method in the next contract/core round and never post unaccepted reservations to the hub).

### 3. High — Unaccepted creation and `start_in` reservations leak into recovery as `Failed` worktrees and `Interrupted { Unverified }` threads, and `Reserved::undo` fails under root blocks/processes or racing sessions

`crates/atrium-daemon/src/worktrees/create.rs:150-185,260-285`
`crates/atrium-daemon/src/sessions.rs:269-345,1110-1152`
`crates/atrium-daemon/src/worktrees.rs:835-912`
`crates/atrium-daemon/src/worktrees/remove.rs:211-216`

**Scenario.**
1. **`start_in` crash after `DeadlineExceeded`:** For `LocationRequest::NewWorktree`, `sessions::start_in` calls `worktrees::reserve` (which stores `WorktreeRecord { state: Creating, op: Some(WorktreeOp::Create { branch_created: false, .. }) }`, posts `WorktreeUpdated(Creating)` to `hub`, and drops `Edit`), then calls `commands::start_thread` -> `create_thread` (unarchived thread in SQLite) -> `inner.launch` -> `begin_incarnation` -> `signal(Signal::Starting)` *before* `decision.act(self)` at `sessions.rs:341`. If `signal` (or `create_thread`/`begin_incarnation`) crosses `COMMAND_DEADLINE`, the client receives `DeadlineExceeded`. If the daemon crashes before rollback runs, restart recovery (`upkeep::recover` + `worktrees::recover`) turns the never-accepted thread into a listed `ThreadState::Interrupted { cleanup: Cleanup::Unverified }` thread (creating a false unverified-cleanup inbox alert) and turns the never-accepted worktree into a permanent `WorktreeState::Failed` record occupying that path.
2. **`CreateWorktree` crash or busy `Reserved::undo`:** Because `reserve` persists `WorktreeOp::Create`, publishes `WorktreeUpdated(Creating)`, and releases `Edit` before `decision.accept`, a crash right after `DeadlineExceeded` leaves a permanent `Failed` worktree on restart. Even without a crash, `Reserved::undo` calls `remove::forget` -> `store.remove_worktree_record`, which (`crates/atrium-core/src/store/workspaces.rs:733-746`) runs `ensure_idle` across the entire root (any root process or root block) and the worktree (a concurrent `StartThread(Existing)` can attach to the already-published `Creating` worktree since `sessions.rs:256` accepts `Creating`). If `remove_worktree_record` stays `Busy` for 30 s (`RECORD_PATIENCE`), `Reserved::undo` overwrites the unaccepted reservation with permanent `WorktreeState::Failed { message: "The folder was removed, but the record is in use: ..." }` when no folder was ever made.
3. **`RemoveWorktree` rollback failure:** In `worktrees/remove.rs:212-215`, if `decision.accept` refuses and `store.put_worktree(&now)` fails, `remove` only logs to stderr, leaving SQLite `Removing` while `hub` shows `Ready` — blocking `RemoveRoot`/`RemoveWorkspace` (`registration.rs:280`) with `Busy` until refresh or restart.

**Contract.** S14 (`DeadlineExceeded` past `COMMAND_DEADLINE`); S13 (`CleanupUnverified` only for processes whose cleanup could not be verified); brief: "Persist, then publish, then act. ... A command whose store write fails changes nothing that a client can see."

**Reproduced.** Yes, against unmodified production code in `target/review-copy/` (`r4_repro_start_in_deadline_crash_leaves_unverified_thread_and_failed_worktree`): gating `after("signal")` caused `start_in(NewWorktree)` to return `DeadlineExceeded`; booting a fresh daemon on the DB snapshot taken at that moment produced 1 listed thread in `ThreadState::Interrupted { cleanup: Cleanup::Unverified }` and 1 owned worktree in `WorktreeState::Failed`.

**Suggested fix.** Do not publish `WorktreeUpdated(Creating)` or drop `Edit` before acceptance; store an unaccepted creation inertly (`op: None`, `state: Creating`) and have `worktrees::recover` delete (or forget) an unaccepted `Creating` row with `op: None, leaf: None` rather than marking it `Failed`. In `start_in`, commit `Decision` before persisting `Signal::Starting` (or keep the thread archived until accepted so a crash before acceptance never produces a listed `Interrupted { Unverified }` thread). In `remove.rs:212-215`, request stop (or update hub) if rollback fails.

### 4. High — `workspaces::disk` and `discovery::probe_with` spawn unbounded OS threads when a filesystem hangs

`crates/atrium-daemon/src/workspaces.rs:383-404`
`crates/atrium-daemon/src/workspaces/discovery.rs:90-119`

**Scenario.** Every call to `workspaces::disk` (called by `GetDiff`, `GetFileDiff`, `GetCommitInfo`, `RefreshWorktree`, `GetConfig`, `AddWorkspace`, `AddRoot`, `CreateWorktree`, `RemoveWorktree`, `locks::find`, `locks::clear`, and stage C) and `discovery::probe_with` calls `std::thread::Builder::new().spawn(...)` with no cap on live threads. When a mount (NFS/FUSE/SSHFS) hangs, each command times out after `COMMAND_DEADLINE` (8 s), exits, and releases its `inner.ws.jobs` and `inner.slow` permits while its OS thread remains stuck in the kernel. Incoming commands continue spawning fresh OS threads indefinitely until `spawn` fails with `EAGAIN`/`ENOMEM`, taking down commands on healthy roots and risking `RLIMIT_NPROC` exhaustion.

**Contract.** S14 ("Bounded wire and commands").

**Reproduced.** Yes, against unmodified production code in `target/review-copy/` (`r4_repro_unbounded_disk_threads`): 25 timed-out `disk()` calls all returned `DeadlineExceeded` while all 25 OS threads stayed alive simultaneously.

**Suggested fix.** Bound live `disk` and `probe_with` OS threads with a daemon-wide `Semaphore` (e.g., `MAX_DISK_THREADS`), moving the permit into the spawned thread so it is only released when the thread actually finishes, and returning `ErrorCode::Busy` via `try_acquire_owned` once all permits are wedged on a hung filesystem.

### 5. High — `worktrees::settle` and `Removal::run` can resurrect an already-acknowledged `CleanupUnverified` block

`crates/atrium-daemon/src/worktrees.rs:582-617`
`crates/atrium-daemon/src/worktrees/remove.rs:248-277`
`crates/atrium-daemon/src/worktrees.rs:914-943`

**Scenario.**
1. In `worktrees::settle`, `block_left(inner, &edit, t, left)` executes *inside* the `StoreError::ReadOnly` retry loop (`worktrees.rs:593`). Because `add_block` is a closing write, iteration 1 persists and posts any `CleanupUnverified` block in `left` while `save` returns `ReadOnly`. Once storage becomes writable and the user calls `AcknowledgeBlock` before the next 200 ms retry, `hub.ws.blocks` no longer has that block, so the next loop iteration calls `block_left` again and inserts a brand-new `CleanupUnverified` block.
2. Without full storage, in `Removal::run` (`remove.rs:254-263`), `self.forget(&left)` calls `block_left` (recording any `CleanupUnverified` block from a failed `locks::find`) and then retries `remove_worktree_record` for up to 30 s (`RECORD_PATIENCE`). If the user acknowledges that `CleanupUnverified` block during those 30 s while another block or read process keeps `remove_worktree_record` returning `Busy` until patience expires, `Removal::run` falls through to `settle(..., &left, ...)` on line 263 and calls `block_left` a second time, recreating the acknowledged block.
3. Similarly, in `worktrees::recover` (`worktrees.rs:914-943`), when recovery runs under `ReadOnly`, `locks::record` succeeds (closing write) while `save` swallows `ReadOnly` and keeps `t.op = Some(...)`; if space returns, the user acknowledges the `CleanupUnverified` block, and the daemon restarts, `worktrees::recover` re-runs on `t.op` and recreates the block.

**Contract.** S13 ("A restart never recreates a block that was acknowledged"; once retired/acknowledged, the block does not return).

**Reproduced.** Yes, against unmodified production code in `target/review-copy/` (`r4_repro_settle_resurrects_acknowledged_block`): `settle` recorded a `CleanupUnverified` block while `put_worktree` returned `ReadOnly`, storage became writable and `blocks::acknowledge` emptied `hub.ws.blocks`, and `settle`'s next iteration re-inserted the block with a new `BlockId`.

**Suggested fix.** In `settle`, track `let mut blocked = false;` so `block_left` runs at most once. In `Removal::run`, pass `&[]` to `settle` once `self.forget(&left)` has already recorded `left`. In `worktrees::recover`, avoid leaving `t.op` behind after `locks::record` has persisted a `CleanupUnverified` block (or do not swallow `ReadOnly` silently once recovery blocks have been emitted).

### 6. Medium — `probe_with` relies on `Recorder::idle`, which returns immediately while `process_intent` is still in flight

`crates/atrium-daemon/src/blocks.rs:146-172,268-286`
`crates/atrium-daemon/src/workspaces/discovery.rs:90-119`

**Scenario.** `Recorder::intent` only pushes `id` onto `self.running` at `blocks.rs:276`, *after* `edit.store().process_intent(&owner).await` finishes. If `until` expires (or `stop` fires) in `discovery::probe_with` while `intent` is awaiting `process_intent`, `self.running` is still empty, so `recorder.idle()` resolves immediately and `probe_with` returns `Err(late)`. That releases `inner.ws.registration` while the probe's `processes` row is already in SQLite and still in flight — violating `registration.rs:99`'s serialization invariant ("two probes of one path cannot straddle a registration and leave a late Path block") and allowing `stop_within`'s `commands` drain to complete before that probe intent has cleared. Additionally, `Recorder::clear` (`blocks.rs:308`) awaits `process_clear` without a timeout, so a stuck store writer can hang `idle()` indefinitely.

**Contract.** S13 (every process row is accounted for before its scope finishes) and registration probe serialization (`workspaces/registration.rs:99`).

**Reproduced.** Yes, against unmodified production code in `target/review-copy/` (`r4_repro_probe_with_returns_while_intent_in_flight`): gating `after("process_intent")` caused `probe_with` to return `Err(DeadlineExceeded)` immediately at `until` while SQLite still held 1 live `processes` row for that probe.

**Suggested fix.** Increment an in-flight counter on `Recorder` (with a `Drop` guard) *before* awaiting `process_intent`, and have `Recorder::idle()` wait until both `in_flight == 0` and `running.is_empty()`. Bound `process_clear` in `Recorder::clear` with a timeout (matching `Recorder::unverified`).

### 7. Medium — Deleting a repository with an active `LockFile` block permanently wedges the block, root, and workspace

`crates/atrium-daemon/src/worktrees/locks.rs:204-215`
`crates/atrium-daemon/src/blocks.rs:120-125`

**Scenario.** An interrupted write creates a `BlockKind::LockFile` block on a root or worktree. Later, the user deletes the repository directory from disk (`rm -rf <repo>`) and tries to clean up in Atrium. `RefreshWorktree` calls `locks::clear`, which returns `Ok(Vec::new())` whenever `std::fs::metadata(common).is_err()` (`locks.rs:206`), refusing to clear the block when `common_dir` is `NotFound`. `AcknowledgeBlock` refuses `BlockKind::LockFile` (`blocks.rs:120`), and `RemoveRoot` / `RemoveWorkspace` refuse with `Blocked` (`blocks.rs:90`). No command can ever lift the block or remove the root or workspace, permanently consuming a `MAX_WORKSPACES` slot.

**Contract.** S13 (`LockFile` clears when a refresh finds the file gone; `RemoveRoot` and `RemoveWorkspace` refuse while a block remains — creating an unrecoverable deadlock once the repository and its lock file are deleted).

**Reproduced.** Yes, through the socket against unmodified production code in `target/review-copy/` (`r4_socket_deleted_repo_locks_stay_forever`): after `rm -rf <root>`, `RefreshWorktree` failed and kept the block, `AcknowledgeBlock` returned `Code::Precondition`, and both `RemoveRoot` and `RemoveWorkspace` returned `Code::Blocked`.

**Suggested fix.** Distinguish an inaccessible/unmounted filesystem (`EACCES`, `EIO`, or an absent/unreadable parent volume) from a genuinely deleted repository: if `metadata(common)` returns `NotFound` while `root.path.parent()` exists and is readable (showing the parent volume is mounted and the repository directory itself is gone), allow `locks::clear` to clear the `LockFile` blocks, or escalate a contract change allowing acknowledgement/removal once the repository is missing.

### 8. Medium — Four S14 semantic size boundaries still bypass `fits`

`crates/atrium-daemon/src/git_ops.rs:732-759,1042`
`crates/atrium-daemon/src/worktrees/create.rs:221-238`
`crates/atrium-daemon/src/worktrees/locks.rs:117-129`

**Scenario.**
1. `prepare_push` (`git_ops.rs:735`) checks `fits(r, MAX_REMOTE_NAME_BYTES)` only when `remote: Some(r)`. With `remote: None`, `atrium-git` reads `branch.<branch>.remote` using raw `.len() <= 64`, so a 63- or 64-char remote (65–66 JSON bytes) succeeds in `PreparePush { remote: None }` even though `PreparePush { remote: Some(same) }` is refused with `Invalid`. `prepare_push` also never checks `fits(&spec.url, MAX_PATH_BYTES)`.
2. `create::reserve` (`create.rs:221-238`) checks `check_ref` only on the request's `base`, not on `settings.base` (parsed by `atrium-checks` with raw `.len() <= MAX_REF_BYTES`) or the fallback `main.branch`. A 130-quote branch (262 JSON bytes > `MAX_REF_BYTES = 255`) in Main or in trusted `atrium.toml` `[worktree] base` succeeds and persists/returns an oversized `BaseRef.name`.
3. `locks::find` (`locks.rs:119-121`) places any UTF-8 lock path into `BlockKind::LockFile { path }` without checking `fits(&path, MAX_PATH_BYTES)`. A legal root path plus a legal ref path easily produces a `<common_dir>/refs/heads/.../*.lock` path over 1,024 serialized bytes.
4. `git_ops::pull_request` (`git_ops.rs:1042`) returns `gh`'s `url` without checking `fits(&url, MAX_PATH_BYTES)` (`atrium-git/src/pr.rs:36` checks only raw `url.len() <= MAX_PATH_BYTES`, so 1,023–1,024 raw bytes serialize to 1,025–1,026 bytes).

**Contract.** S14 ("Size limits (counted in serialized bytes): identifiers and semantic inputs are never truncated... paths and URLs (`MAX_PATH_BYTES`), ref, branch, base and remote names (`MAX_REF_BYTES`, `MAX_REMOTE_NAME_BYTES`)"); S4 ("The URL must ... be <= `MAX_PATH_BYTES`").

**Reproduced.** Yes (items 1–3 reproduced through the socket in `target/review-copy/`, `r4_socket_missing_s14_fits`; item 4 confirmed by code inspection of `git_ops.rs:1042` and `crates/atrium-git/src/pr.rs:36`).

**Suggested fix.** Check `fits(&spec.remote, MAX_REMOTE_NAME_BYTES)` and `fits(&spec.url, MAX_PATH_BYTES)` in `prepare_push`; check `check_ref(&name)` / `shown_ref(&name)` on the resolved base name in `create::reserve`; route lock paths failing `fits(&path, MAX_PATH_BYTES)` to the existing `CleanupUnverified` fallback in `locks::find`; and check `fits(&url, MAX_PATH_BYTES)` in `pull_request` (returning `Unknown` if exceeded).

### 9. Low — `an_overdue_cleanup_is_ended` does not test the actual daemon cleanup call sites

`crates/atrium-daemon/src/worktrees/tests.rs:270-340`
`crates/atrium-daemon/src/git_ops.rs:356-360`
`crates/atrium-daemon/src/worktrees/create.rs:358`
`crates/atrium-daemon/src/worktrees/remove.rs:302`

**Scenario.** Replacing `late_context(...)` with `context(..., &CancelToken::default())` at all three daemon cleanup call sites (`Op::late_context`, `create::make`, and `Removal::unmake`), while leaving the `late_context` helper itself returning `cleanup_token()`, survived both `an_overdue_cleanup_is_ended` and `a_stop_ends_overdue_cleanups_and_waits_for_edit`. The test checks `late_context(...).cancel.is_cancelled()` directly in the test body, and its `RemoveWorktree` fails in `Recorder::intent` (`edit_to_start`) during the initial `place` read before `late_context` is ever reached.

**Contract.** Task brief Rules ("Each safety promise has a test that fails when its check is removed") and R3 finding 9 / R1 #10 (overdue daemon cleanup contexts must observe `cleanup_token()`).

**Reproduced.** Yes, via mutation in `target/review-copy/`: disconnecting all three call sites from `late_context` passed both `an_overdue_cleanup_is_ended` and `a_stop_ends_overdue_cleanups_and_waits_for_edit`.

**Suggested fix.** Gate an actual cleanup subprocess (e.g., `create::undo`'s `delete_branch`, `Removal::unmake`'s `complete`, or `merge`'s `spec_now`), cancel `cleanup_token()` while that cleanup subprocess is running, and assert the cleanup subprocess is cancelled promptly.

## Answers to points 2–9

### 2. `Decision` with `accept` and `start_in`

- **Single decision:** `OnceLock<Made>` arbitrates once between timeout (`Made::Late`) and acceptance (`Made::Accepted` / `Made::Acts`). However, because `git_ops::begin` and `worktrees::remove::remove` perform a second fallible store write *after* `decision.accept`, a slow failing second write causes `run_decided` to return `Ok` to the client while nothing runs (Finding 1).
- **After `DeadlineExceeded` (including crash right then):** For `git_ops`, nothing starts even after a crash (the stored reservation is `Finished`), and for `RemoveWorktree`, `Removing` with `op: None` is safely turned into `Failed` without deleting anything. For `CreateWorktree` and `start_in`, however, `worktrees::reserve` stores `WorktreeOp::Create` and `start_in` stores an unarchived `Starting` thread before `decision.act`, so a crash right after `DeadlineExceeded` leaves a permanent `Failed` worktree and a listed `Interrupted { Unverified }` thread (Finding 3).
- **Client visibility of running ops:** When post-accept writes succeed, `Made::Accepted(answer)` guarantees the client receives the response by `COMMAND_DEADLINE` and the detached `run_command` task still runs `launch` / `Removal::run` / `reserved.start`. (`Made::Acts` in `start_in` waits unboundedly on `result.await` once `act()` wins, as noted in the handoff.)
- **Unaccepted reservations:** For `git_ops`, `reserved` is *never* deleted — it stays in SQLite forever, prunes real history, and is actively posted to the hub (`edit.post`), including on `StorageReadOnly` (Finding 2). For `CreateWorktree`/`start_in`, `reserve` publishes `WorktreeUpdated(Creating)` and drops `Edit` before acceptance; `Reserved::undo` can get stuck on root blocks/processes or a racing session and convert the unaccepted reservation into a permanent `Failed` record (Finding 3). For `RemoveWorktree`, rollback failure leaves SQLite `Removing` while `hub` stays `Ready` (Finding 3).
- **`start_in` failure matrix:** If `reserve` fails, nothing is stored. If `start_thread` fails before `decision.act`, `start_in` runs `reserved.undo`, subject to the `Busy`/crash leaks in Finding 3 (and if `inner.undo` fails to close the session under `ReadOnly`, `remove_worktree_record` hits `Busy`). If `start_thread` succeeds, `launch` spawns `sessions::run` (which waits on `trees_changed` for `Creating` -> `Ready`/`Failed`) and `start_in` runs `reserved.start`; because both are inside `run_command`'s spawned task, a client disconnect cannot split them.

### 3. `disk` threads and `spawn_blocking`

- **Unbounded threads:** Neither `workspaces::disk` nor `discovery::probe_with` bounds its OS threads. Repeated commands against a hung mount leak OS threads without limit (Finding 4).
- **Mutations and waited work:** Everything in the daemon that mutates the filesystem or must be awaited at shutdown remains on `tokio::task::spawn_blocking`: `worktrees::change` (`create_leaf` / `remove_empty_leaf`), `commands::export`, `install_keep_running` / `remove_keep_running`, `checks::logs::sweep` / `unlink_logs`, `blocks::recover` / `upkeep::recover` / `sessions` `kill_recorded*`, and `unit_paths_runner`. All user-repo read-only looks in stages A and B now go through `disk` outside `Edit` and off runtime workers (`new_id` still reads `/dev/urandom` synchronously under `Edit` in 6 places, which cannot hang on a user mount).

### 4. The stop

- **Order in `stop_within`:** `closed.store(true, SeqCst)` -> `over.cancel()` -> `timeout(CLOSE_LIMIT, gate.lock())` is the right order for this round's daemon boundary: any `Recorder::intent` currently holding `Edit` inside `process_intent` sees `is_closed() == true` at its final `may_start` check and rolls back `clear(id)` before dropping `Edit`, while any caller waiting for `Edit` in `edit_to_start` wakes immediately on `over.cancel()`. (The remaining gap after `intent` returns `Ok(id)` is `atrium-git`'s.)
- **`Recorder::idle`:** Because `id` is added to `running` only *after* `process_intent().await`, `idle()` returns immediately while `process_intent` is in flight (Finding 6). Also, `Recorder::clear` has no timeout around `process_clear`, so a hung store writer can hang `idle()`.
- **Unbounded waits / cut-off cleanups:**
  - `Draining` (`server.rs:64-72`) still has no overall limit (same as M1/R3: a commit can drain up to 10 min, exceeding systemd's 90 s and launchd's 20 s defaults).
  - `drop(runtime)` in `main.rs` waits unboundedly for `spawn_blocking` tasks (exports, service installs, `worktrees::change`, and `atrium-git`'s snapshot reads) — intended for exports/mutations, while `disk` and `probe_with` threads no longer keep the runtime open.
  - `workspaces::stop_within` is bounded to `STOP_LIMIT` (60 s) + `CLOSE_LIMIT` (1 s). A worst-case multi-step cleanup (e.g., an interrupted `Merge` with 5 s SIGTERM + 2 s SIGKILL + 5 s pipe close + 15 s `merge --abort` + 15 s `spec_now` + 8 s `find_locks` + 24 s `patient_edit`) can exceed 60 s and be cut off by `closed` / `over.cancel()`, leaving durable intents for next start.

### 5. Lock files and recovery

- Every interrupted `Commit`/`Push`/`Merge` (regardless of `cleaned` or op recency) and every interrupted worktree creation/removal is now scanned for `index.lock`, `HEAD.lock`, `ORIG_HEAD.lock`, `packed-refs.lock`, `config.lock`, `reftable/tables.list.lock`, and `refs/**/*.lock` before finishing the op or clearing `t.op`. Failed inspections become `CleanupUnverified` blocks rather than silent absence.
- **Block staying for good:** Yes — deleting a repository directory while a `LockFile` block exists permanently wedges the `LockFile` block, root, and workspace (Finding 7).
- **Block coming back after acknowledgement:** Yes — `worktrees::settle` calls `block_left` inside its `ReadOnly` retry loop, `Removal::run` passes already-recorded `left` into `settle` after `self.forget(&left)` times out, and `worktrees::recover` under `ReadOnly` records `CleanupUnverified` blocks while keeping `t.op` for the next restart (Finding 5).

### 6. Messages

- Without git stderr, the user gets:
  - Exit 1: `"git push ended with exit code 1. Usually the remote has rejected it, or a hook has. Push in a terminal to see what git says"`
  - Exit 128: `"git push ended with exit code 128. Usually the remote can't be reached, or it refuses the sign-in. Push in a terminal to see what git says"`
  - Other exit codes / signals: exit code or `"by a signal"` plus `"Push in a terminal to see what git says"`.
- Precondition failures from `push_spec` (missing remote, detached/unborn HEAD, mirror, multi-URL, non-fixed-point rewrite, unsafe URL) are `GitError::Precondition`, not `GitError::Failed`, so those exact diagnostic messages are preserved.
- The hints are accurate for Git's exit codes (1 for remote/hook rejection; 128 for network, auth, and `GIT_TERMINAL_PROMPT=0` non-interactive sign-in failure) and direct the user to a terminal where interactive sign-in and full output work. Minor wording rough edges: `PreparePush` formats `GitError::Failed` via `Display`, producing `"git failed (Some(128)): Reading what to push, and where to, ended with exit code 128"`, and `shown_ref` says `"The name of the branch is too long for Atrium"` even when rejecting `upstream.name` (`<remote>/<branch>`).

### 7. Limits

- **`fits` coverage:** `fits` is used for `root_path`, `check_folder`, `check_ref`, `shown_ref`, `CommitRequest.message`, `PullRequestRequest.{title,body}`, explicit `PreparePush.remote`, `GetDiff` file paths, `Conflict.paths`, and `discovery::reconcile` paths/branches/default base. Four boundaries still miss `fits`: `PreparePush { remote: None }` (`spec.remote` and `spec.url`), `CreateWorktree` (`settings.base` and default `main.branch`), `BlockKind::LockFile.path`, and `CreatePullRequest` returned `url` (Finding 8).
- **Refusing `RefreshWorktree` on an oversized branch:** S14 says identifiers and semantic values are never truncated; oversized collection items are omitted and counted, and "A worktree whose path or branch is over its cap isn't recorded." For a single already-recorded worktree, refusing `RefreshWorktree` with `Precondition` is better than the old behavior (silently turning `branch` into `None`, which misreported a detached `HEAD`) and matches the design doc ("refuse unrepresentable single results"). Two caveats remain: (a) live `RefreshWorktree` (refuses, keeping stale `Ready` + old branch) disagrees with restart `discovery::recover` (filters it out and marks it `Missing` while counting `omitted_worktrees`), and (b) `worktrees.rs:781` also refuses the whole `RefreshWorktree` via `shown_ref(&upstream.name)` when a legal 250-char branch has a `<remote>/<branch>` upstream exceeding 255 serialized bytes, with a misleading `"The name of the branch is too long"` message.

### 8. Tests

- **Promise coverage:** 9 of 10 targeted Round 3 mutations were caught by their named regression tests (see Round 3 table). The gaps are:
  - `an_overdue_cleanup_is_ended` does not catch disconnecting the three actual `late_context` call sites (Finding 9).
  - `worktrees::tests::deadline_wins_during_initial_store` for `"session"` only gates `put_worktree` inside `reserve()`, never testing `DeadlineExceeded` during `create_thread` / `begin_incarnation` / `signal(Starting)` (where Finding 3 reproduces).
  - `git_ops::tests::deadline_wins_during_initial_store` only gates the first `put_git_op` (`reserved`), never the second (`Running`), and actually asserts that the phantom `"It was never started"` op persists in `git_ops`.
  - `escaped_semantic_boundaries` omits `PreparePush { remote: None }`, `CreateWorktree` default/`atrium.toml` base, `PrepareMerge`, and `LockFile.path`.
- **Time / idle-machine / host-config sensitivity:**
  - `a_preview_that_expires_in_the_line_is_refused` and `preview_expires_during_git_revalidation` both use `preview_ttl = 2s` while running real git commands before the barrier; on a slow/loaded machine, `preview_expires_during_git_revalidation` can expire before reaching `get-url`/`status` and hang `soon(until(held))` for 20 s, and `a_preview_that_expires_in_the_line_is_refused` relies on 20 retries.
  - `a_failed_look_for_locks_is_not_an_absence` uses `chmod 000` on `.git/refs/tags`, which will not trigger `EACCES` if ever run as `root`.
  - `a_stop_ends_every_wait_of_a_command` and `a_stop_interrupts_an_operation_that_waits_for_its_root` replaced yield-counting with deterministic polling (`Woken` / `ready(())`).
  - All isolated test helpers (`m2s1_support::passes`, `checks::tests::isolated`, `workspaces::tests::with_git`, `m2s1_git_support::isolated`, and both tests in `m2s1_workspaces.rs`) now enforce `stdout.contains("1 passed")`, private `HOME`, `GIT_CONFIG_GLOBAL=/dev/null`, and `GIT_CONFIG_NOSYSTEM=1`. `shutdown_drains_export` uses `Bench::new` without `isolated`, which is still safe from host git config because `Bench` sets a private `options.home != $HOME` (triggering `workspaces::git`'s config overrides) and runs no checks.

### 9. Regressions and complexity / dead code

- **Regressions from before `c31470c1`:**
  - `Commit`/`Push`/`Merge`/`CreatePullRequest` under `StorageReadOnly` now write a permanent `"It was never started"` row into SQLite and overwrite `hub.ws.latest` (Finding 2); previously they failed cleanly without modifying store or hub.
  - Deleting a repository with a `LockFile` block now permanently wedges the block/root/workspace (Finding 7); previously `locks::clear` lifted blocks on `NotFound`.
  - Refreshing a worktree whose branch or upstream exceeds `MAX_REF_BYTES` now returns `Precondition` instead of clearing `branch` to `None` (intentional per handoff; see Point 7).
- **Overly complex / cleanup candidates:**
  - `discovery::scan` (`workspaces/discovery.rs:170`) spawns a fresh OS thread via `disk(...)` solely to call `new_id("rt_")` (reading 8 bytes from `/dev/urandom`), while 6 other call sites call `new_id` directly on runtime threads.
  - The two-write reservation dance in `git_ops::begin` (`put_git_op(&reserved)` then `accept` then `put_git_op(&summary)`) and `worktrees/remove.rs` (`put_worktree(Removing, None)` then `accept` then `save(Removing, Some(Remove))`) is the direct source of Findings 1 and 2 — a cleaner single-commit admission design will both simplify the code and close those races.
  - `worktrees::State` and `worktrees::stop_all` (`worktrees.rs:47-51`) are empty placeholders (minor, kept for module symmetry).

## Bugs already on `dev`

Verified against local `dev` (`a81aa87af37c3993d551ea75dca46c04bc51e140`):

| Severity | Location | Issue |
|---|---|---|
| **Critical** | `crates/atrium-git/src/lib.rs:258-268,290-309` | `update-ref -d` dereferences symbolic branch refs; forced removal or creation rollback can delete the target branch. |
| **Critical** | `crates/atrium-git/src/push.rs:229-240` | `update-ref refs/remotes/<remote>/<branch>` dereferences symbolic refs; upstream installation can overwrite a local branch. |
| **High** | `crates/atrium-git/src/runner.rs:254-278,454-479` | Forwarded private `CancelToken`, detached `clear` on intent timeout/cancel, and no synchronization gate between `intent` and `spawn_recorded`. |
| **Medium** | `crates/atrium-core/src/store/workspaces.rs:955-983` | `ws_put_git_op` skips `self.writable()` for *any* `GitOpState::Finished`, allowing brand-new `Finished` inserts while `ReadOnly` (not only closing updates of existing `Running` ops). Also `WorkspaceStore` has no `delete_git_op`, and `ws_remove_worktree` blocks deleting an unaccepted `Creating` row whenever any root block or process exists. |
| **Medium** | `crates/atrium-core/src/lib.rs` | `LeafId` (dev/ino only) cannot establish checkout or registration continuity across inode reuse or replacement (#68). |
| **Medium** | `crates/atrium-git/src/repository.rs:71-81`, `crates/atrium-git/src/lib.rs:299-311` | `optional` collapses arbitrary `GitError::Failed` into `None`, including branch-deletion verification. |
| **Medium** | `crates/atrium-git/src/push.rs:9,42`, `crates/atrium-git/src/pr.rs:36`, `crates/atrium-git/src/repository.rs:9`, `crates/atrium-checks/src/parser.rs:297-310` | Raw-byte `.len()` checks instead of S14 serialized JSON byte counts for URLs, remotes, refs, `worktree.{dir,base,branch_prefix}`, commands, env vars, `ConfigError.message`, and `notices`. |
| **Medium** | `crates/atrium-git/src/repository.rs:63-69,201,269-287`, `crates/atrium-git/src/snapshot.rs` | Synchronous filesystem canonicalization on runtime polling threads and snapshot reads on Tokio blocking threads. |
| **Low** | `app/src/ui/ConnectionBanner.tsx:29-33` | Restart banner mentions only resumable turns, omitting git operations. |

## What I ran

In the worktree at `076c06e2208c986a914ced7c08d1ebafa0d785a0` (Rust `1.99.1`, `CARGO_TARGET_DIR=target`, `CARGO_BUILD_JOBS=4`):

- `cargo clippy --locked --offline -p atrium-daemon --all-targets -- -D warnings` — **passed**.
- `cargo test --locked --offline -p atrium-daemon --no-fail-fast` (and rerun with `--quiet`) — **passed** (`366 passed, 0 failed, 34 ignored`).
- `cargo fmt --all -- --check` and `git diff --check c31470c1..HEAD` — **passed**.
- Verified `git diff dev..HEAD --stat -- crates/atrium-daemon/src/main.rs crates/atrium-daemon/src/lib.rs` (`main.rs` unchanged vs `dev`).

In a disposable copy under `target/review-copy/` (with `CARGO_TARGET_DIR=target/review-copy/target`, `CARGO_BUILD_JOBS=4`, deleted afterwards and verified clean with `git status --short`):

- Ran 8 reproducers against unmodified production code (all 8 reproduced):
  - `r4_repro_post_accept_failure_git_ops_and_remove` (Finding 1)
  - `r4_socket_readonly_commit_leaves_phantom_op` (Finding 2)
  - `r4_repro_start_in_deadline_crash_leaves_unverified_thread_and_failed_worktree` (Finding 3)
  - `r4_repro_unbounded_disk_threads` (Finding 4)
  - `r4_repro_settle_resurrects_acknowledged_block` (Finding 5)
  - `r4_repro_probe_with_returns_while_intent_in_flight` (Finding 6)
  - `r4_socket_deleted_repo_locks_stay_forever` (Finding 7)
  - `r4_socket_missing_s14_fits` (Finding 8)
- Ran 10 targeted mutations of Round 3 fixes:
  - 9 mutations failed their target regression tests (R3 #4, #7, #8, #9 `closed` order, #10, #11, #12, #13 `recorder.idle`, #15).
  - 1 mutation (disconnecting all three daemon `late_context` call sites while leaving `late_context` itself intact) passed `an_overdue_cleanup_is_ended` and `a_stop_ends_overdue_cleanups_and_waits_for_edit` (Finding 9).

Policy-denied commands encountered and skipped without workaround: `git archive`, `git --version`, `nl`, `git grep` with shell-unparseable `|`/`\|` patterns, and `read_file` on truncated step output paths outside the worktree. No standalone `atriumd` or bare test binary outside `cargo test` was started, no tracked file was edited, and no commit/push/comment was made.

## What I only read

- `docs/agents/briefs/M2S1-07a-daemon-workspaces.md`, `docs/agents/reviews/M2S1-07a-ab-astra-r3.md`, `docs/agents/reviews/M2S1-07a-ab-astra-design.md`, `docs/agents/handoffs/M2S1-07a-daemon-workspaces.md`, `docs/agents/handoffs/M2S1-07a-b.md`, and `docs/contracts/m2-stage1.md` (§3.4–§3.6, S2–S7, S9, S13, S14, S18, §8).
- Full diff `c31470c1..HEAD`, plus full source inspection of `blocks.rs`, `workspaces.rs`, `workspaces/{config,discovery,registration,tests}.rs`, `worktrees.rs`, `worktrees/{create,remove,locks,tests}.rs`, `git_ops.rs`, `git_ops/{outcome,tests}.rs`, and touched/interfacing sections of `commands.rs`, `sessions.rs`, `sessions/place.rs`, `hub.rs`, `upkeep.rs`, `server.rs`, `lib.rs`, `tests/m2s1_{git,worktrees,recovery,workspaces}.rs`, `tests/m2s1_{support,git_support}/mod.rs`, `crates/atrium-core/src/store/workspaces.rs`, `crates/atrium-git/src/{lib,push,merge,commit,changes,pr,repository,runner}.rs`, and `crates/atrium-checks/src/parser.rs`.
- Did not test on macOS, git 2.39, a real hung NFS/FUSE mount, or stage C's own files outside `start_in`.
