# M2S1-07a review, stage C, round 2

- **Reviewer:** Gemini 4 Neon via agy
- **Commit:** `db0330d1` (`db0330d1fbeb807d0f696e2ed7c150bb5cd6734f`, merge of stages A+B rework `697f6b75` and stage C rework `ea88c197`; rework diff reviewed: `f336ab3c..ea88c197`)
- **Verdict:** **request changes**

---

## Round 1 findings status

Every round 1 fix was checked in the merged tree at `db0330d1` and mutation-tested by reverting the fix in a temporary copy under `target/review-copy/` (since deleted).

| R1 # | Summary | State | Verification & remaining gaps |
|---|---|---|---|
| 1 | Checks run in replaced worktree | **Partial** | Fixed for `enqueue`, `refusal`, and `last_look`; removing `registered.find()` in `refusal`/`last_look` fails `a_replaced_worktree_runs_no_check`. **Gap:** `Sink::fingerprint` discards the `Folder` returned by `registered.find()`, so a replaced `Main`/`Discovered` worktree still runs `git` fingerprinting (Finding 6). |
| 2 | Trust / setting change during first fingerprint | **Partial** | `updated` rechecks `refusal` under `Edit`; removing it fails `a_decision_during_the_first_fingerprint_counts`. **Gap:** `updated` returns `Ok(())` after refusing, so `Runner::execute` still runs the `after` fingerprint (git + clean filters) while holding the slot (Finding 3). |
| 3 | Turning `auto_checks` off left queued automatic runs | **Fixed** | `settings_changed` cancels queued `AfterTurn` runs under `Edit`; disabling it fails `turning_automatic_checks_off_cancels_the_ones_that_wait`. (If one is already in its first fingerprint, it hits Finding 3's extra `after` fingerprint.) |
| 4 | Starts after `DeadlineExceeded` | **Partial** | `Decision::act` + `run_decided` fixes `RunChecks`, `StartThread { Existing }`, and `ResumeThread`; bypassing `Decision::act` fails `a_run_that_was_stored_too_late_never_starts` and `a_session_that_was_stored_too_late_never_starts`. **Gap:** `StartThread { NewWorktree }` starts worktree creation before `Decision::act` (Finding 8). |
| 5 | Inbox kept a cleared `checks_failed` flag | **Fixed** | `settled` refreshes all `hub.members(&run.worktree_id)`; restricting it to currently hub-flagged threads fails `a_flag_that_was_cleared_before_it_was_shown_goes_again`. |
| 6 | Sibling `.git` file / folder swap during `place::resolve` | **Broken on merge** | Stage B added the `gitdir` backlink check into `worktrees::git_dir`, shadowing stage C's duplicate `owner()` check and breaking `sessions::place::tests::a_folder_that_another_one_replaces_is_no_place` at HEAD `db0330d1` (Finding 1). The post-discover `registered.find()? != before` check does fail line 209 when removed. |
| 7 | `ArchiveThread` racing `StartThread` / `ResumeThread` | **Partial (regressed S13)** | Removing the `hub.thread` / `*stop.borrow()` guards fails `an_archived_thread_gets_no_session` and `an_archived_home_thread_starts_no_agent`. **Regression:** `Launch::unlisted` broke `RemoveWorkspace`/`RemoveRoot`'s live-session check, allowing removal during a starting session and resurrecting an archived ghost thread (Finding 2). |
| 8 | Stalled `Recorder::confirm` hung check cancellation/stop | **Fixed** | `confirm` selects on `stop`, `cancel`, and `COMMAND_DEADLINE`; reverting to plain `confirmed.await` fails `a_check_the_store_doesnt_confirm_can_be_ended`. |
| 9 | Unsettled ends allowed new starts and unbounded queue | **Partial** | Removing `!book.ends.is_empty()` in `may_start` and `room` fails `ends_that_cant_be_stored_hold_every_start`. **Gap:** While `book.ends` is empty (healthy or slow store), `room` still lets `ListCheckRuns` exceed the S14 cap of 56 (Finding 7). |
| 10 | Symlinked log parent / hard-linked / non-private logs | **Fixed** | `checks/files.rs` + `open_log` walks open dir fds with `O_NOFOLLOW`, `private`, `0o600`, `nlink == 1`; removing `nlink`/mode checks fails `stored_output_is_the_checks_own_file_or_refused`. |
| 11 | `logs::output` gap between DB `Running` and live channel | **Fixed** | `output.follow` runs under `Edit` after store write and `output()` rechecks under `Edit`; removing the recheck fails `output_is_live_exactly_while_the_store_says_running`. (Note blocking `open_log` and `Edit` across up to 512 store awaits in Finding 4.) |
| 12 | Overlong inputs rejected with wrong code | **Fixed (test gap)** | Sizes checked first in `enqueue`; moving them after `!trusted` fails `what_is_too_long_is_invalid_first`. Note: moving them after `ready_tree` still passes that test because it only uses a valid ready worktree. |
| 13 | Tests depending on sleeps / incomplete crash waits / polling | **Fixed** | Verified by inspection: `ran` marker, `daemon_to_kill` `rows.iter().all(recorded)`, deterministic `Gates`, manual `poll_fn`. (Note `a_decision_during_the_first_fingerprint_counts` now has a race caused by Finding 3.) |
| 14 | S12 verdict watermark & recovery order not proved | **Fixed** | Swapping `sweep_logs` after `discovery::recover` fails `req6_recovery_order`; removing `seq > watermark` in `atrium-core` fails `s12_the_newest_verdict_counts_in_any_order`. |
| D1 | Replaced build slot between checks | **Partial** | Removing `slot::verify` in `last_look` fails `a_replaced_slot_runs_no_check`. **Gap:** `slot::verify` calls `slots.canonicalize()?` before `files::folder`, bypassing `O_NOFOLLOW` and `private` on `slots_root` itself (Finding 5). |
| D2 | `ResumeThread` past `COMMAND_DEADLINE` | **Fixed (workspace)** | Removing `run_decided` in `resume_thread` fails `a_resume_answers_by_its_deadline_and_starts_nothing_after_it`. (As noted in the handoff, removing `ended`'s timeout alone is not caught by the test; Home `ResumeThread` remains unbounded as on `dev`.) |
| D4 | Failed `StartThread` left visible `Starting` thread | **Partial** | Publishing workspace threads early fails `a_start_the_store_refuses_is_taken_back`. **Gaps:** Workspace `StartThread` splits `undo` into two calls, allowing `archive` to succeed while `close_incarnation` fails (triggering D3) and losing pending undos on clean stop (Finding 9); Home threads are still unfixed (listed under bugs already on `dev`). |

---

## New findings

### 1. [High] Merge broke `a_folder_that_another_one_replaces_is_no_place` and doubled the `gitdir` backlink check

- **Location:** `crates/atrium-daemon/src/sessions/place.rs:138-171`, `crates/atrium-daemon/src/sessions/place/tests.rs:192` (interacting with `crates/atrium-daemon/src/worktrees.rs:173-209`)
- **Failing scenario:** Run `cargo test -p atrium-daemon --lib --locked --offline` at HEAD `db0330d1`. Stage B's rework (`697f6b75`) added the `gitdir` backlink verification directly into `worktrees::git_dir`, which now rejects a sibling worktree's copied `.git` file first with `"The folder belongs to another repository or worktree now"`. `sessions/place.rs:138-139` replaces that error with `"the folder isn't a worktree of its repository any more"`, making `sessions/place.rs::owner` (lines 145-171) unreachable for sibling backlinks and failing `sessions::place::tests::a_folder_that_another_one_replaces_is_no_place` at line 192 (expected `.contains("another worktree")`).
- **Contract sentence broken:** Brief Done criterion ("all tests of `atrium-daemon` pass") and §8 M2S1-07a / S1 test gate.
- **Reproduced:** Yes, directly on HEAD `db0330d1` (`cargo test -p atrium-daemon --lib --locked --offline`: 86 passed, 1 failed).
- **Suggested fix:** Remove the duplicate `owner()` helper in `sessions/place.rs` (relying on `worktrees::git_dir`'s backlink check, keeping only the `WorktreeKind::Main` vs linked `worktrees/` prefix check) and propagate or map `worktrees::git_dir`'s error message consistently with the test.

### 2. [High] Hidden starting workspace thread (`Launch::unlisted`) races `RemoveWorkspace`/`RemoveRoot`, allowing removal during a live start and resurrecting an archived ghost thread

- **Location:** `crates/atrium-daemon/src/sessions.rs:285-367`, `crates/atrium-daemon/src/commands.rs:635-659` (interacting with `crates/atrium-daemon/src/workspaces/registration.rs:254-281`)
- **Failing scenario:**
  1. Client A calls `StartThread` in an existing worktree. `start_thread` inserts thread `T` in SQLite (`archived = 0`) without listing it in `hub.threads` (`Launch::unlisted = true`).
  2. `sessions::launch` acquires `Edit`, checks `self.usable(worktree_id)`, inserts `live` into `inner.sessions()`, and drops `Edit` before calling `store.begin_incarnation(T)`.
  3. Client B calls `RemoveWorkspace` (or `RemoveRoot`) before `begin_incarnation` runs. Under `Edit`, `registration::remove` collects only listed threads via `hub.members(t)` (missing unlisted `T`!), and SQLite's `ensure_idle` checks `sessions` rows (`ended_at_ms IS NULL`), which do not yet include `T`. `RemoveWorkspace` therefore succeeds, archives `T` in SQLite, and deletes the workspace and worktree.
  4. `launch` resumes: line 335 skips `self.hub().thread(thread).is_none()` because `launch.unlisted == true`; `begin_incarnation` (which does not check `archived = 0`) and `signal(Starting)` succeed; `decision.act` succeeds; line 364 calls `self.thread_added(summary)` — inserting the archived thread of a deleted workspace into `hub.threads` and `SubscribeInbox`. `place::resolve` then fails with `"the worktree is gone"`, leaving a permanent `Failed` ghost thread in `hub.threads` / `SubscribeInbox` / `ListInbox` while `ListThreads` hides it (`archived = 1`).
- **Contract sentence broken:** `docs/contracts/m2-stage1.md` S13 ("`RemoveRoot` and `RemoveWorkspace` refuse (`Busy`/`Blocked`) while any live session, terminal, check run, git operation, worktree operation, or unresolved block belongs to the root or workspace") and brief ("Persist, then publish, then act").
- **Reproduced:** Yes, in `target/review-copy/` by gating `before("begin_incarnation")`, calling `RemoveWorkspace` (returned `Ok(())`), then releasing `begin_incarnation`: `StartThread` returned `Ok`, `hub.thread(&id)` became `Some(Failed)`, while `list_threads` returned empty.
- **Suggested fix:** Check `inner.sessions().keys()` in `registration::remove` the same way `worktrees/remove.rs:59-75` does (falling back to `store.thread(&t)` for unlisted/archived threads), AND/OR keep `Edit` or re-verify workspace/worktree existence (and `archived == 0`) inside `launch` before `decision.act` / `thread_added` (e.g., hold `Edit` or do `begin_incarnation` before dropping `Edit` and/or check `hub.ws.trees.contains_key(worktree_id)` under `Edit` before `thread_added`).

### 3. [High] Queued run refused at `updated` still runs a closing `after` fingerprint, executing git clean filters after `Finished`, holding the slot, and racing `a_decision_during_the_first_fingerprint_counts`

- **Location:** `crates/atrium-daemon/src/checks/sink.rs:155-180,240-260`, `crates/atrium-daemon/tests/m2s1_checks.rs:885-907` (interacting with `crates/atrium-checks/src/runner.rs:447-501`)
- **Failing scenario:**
  1. A queued run enters its `before` fingerprint (`Runner::execute`), then `atrium.toml` is re-trusted (or `auto_checks` is turned off, or the run is cancelled, or the daemon begins draining).
  2. `Runner::execute` calls `sink.updated(&row)` with `CheckRunState::Running { position: 0 }`.
  3. `checks/sink.rs:155-179` refuses the run, stores `Finished`, removes it from `book.open`, calls `runner.cancel(&id)`, posts `CheckRunUpdated { Finished }` (comment: `// Nothing it does from here on is stored, or starts`), and returns **`Ok(())`**.
  4. Because `persist(&row)` returned `true`, `Runner::execute` breaks out of the check loop via `token.is_cancelled()` and **still calls `self.sink.fingerprint(...)`** (lines 497-501) while still holding the workspace build slot (`s.active`). `Sink::fingerprint` does not check `book.open` and runs `git` (executing repository clean filters for up to `FINGERPRINT_DEADLINE` = 60 s and inserting a `ProcessOwner::Git` row that blocks `RemoveWorkspace`/`RemoveWorktree` after the run was already reported `Finished`).
  5. In `a_decision_during_the_first_fingerprint_counts` (`m2s1_checks.rs:894-907`), the test waits for `p.finished(&run)` and immediately removes `go` and `filtering`, racing against Run 1's bogus `after` fingerprint: if the remove wins, Run 1's `after` fingerprint recreates `filtering` and blocks on `go`, causing `wait("the second fingerprint", || filtering.exists())` to return immediately while Run 2 is still waiting in the queue for Run 1's slot.
- **Contract sentence broken:** `docs/contracts/m2-stage1.md` S2 ("a re-trusted file rejects the queued run"; "With `auto_checks` off, a `turn` setting behaves as manual"), S9 (no unexpected git content/filter execution after opt-out/rejection), and S13 (a finished run must not still own a git process blocking removal).
- **Reproduced:** Yes, in `target/review-copy/` with a clean filter that appends to `$HOME/calls`: after `p.trust(...)` during the first fingerprint and `p.finished(&run)` returning `Error("configuration changed")`, the clean filter ran a second time.
- **Suggested fix:** In `atrium-daemon`, guard `Sink::fingerprint` against running when the worktree has no active/starting uncancelled run in `book.open` (and track/skip the refused run's closing fingerprint); and file/land the 2-line fix in `crates/atrium-checks/src/runner.rs:497` to skip the `after` fingerprint whenever zero checks ran (or pass `run_id` into `RunSink::fingerprint` / let `updated` signal refusal without pausing the runner).

### 4. [High] Stage C performs synchronous blocking disk I/O on Tokio runtime worker threads, including while holding `Edit`

- **Location:** `crates/atrium-daemon/src/checks.rs:254`, `crates/atrium-daemon/src/checks/sink.rs:73,248,365,369`, `crates/atrium-daemon/src/sessions/place.rs:194,217`, `crates/atrium-daemon/src/checks/logs.rs:184-189,203`
- **Failing scenario:**
  1. `checks::enqueue` (`checks.rs:254`) and `sink::refusal` (`checks/sink.rs:73`, called from `may_start` and `updated`) call `Registered::find()` directly on a Tokio worker thread **while holding the global `Edit` mutex**. `Registered::find()` performs synchronous `symlink_metadata`, `canonicalize`, and `.git`/`commondir`/`gitdir` file opens and reads.
  2. `Sink::fingerprint` (`sink.rs:248`), `Recorder::last_look` (`sink.rs:365,369`, calling `Registered::find()` and `slot::verify()`), `place::resolve` (`place.rs:194,217`), and `logs::output` (`logs.rs:203`, calling `open_log`) also perform synchronous filesystem I/O directly on Tokio runtime worker threads.
  3. On a hanging NFS/FUSE/stale mount or slow cache filesystem, a single `Registered::find()` under `Edit` blocks all workspace commands, process intents, and `workspaces::stop_all`'s final `close` (waiting on `Edit`), and enough concurrent calls starve all Tokio worker threads.
  4. Additionally, `checks/logs.rs:184-189` holds `Edit` (acquired with `edit`, not `edit_until`) while awaiting `result()`, which loops over every worktree in the daemon (up to `MAX_WORKTREES_TOTAL` = 512 sequential SQLite reads) under `Edit`.
- **Contract sentence broken:** `docs/contracts/m2-stage1.md` S14 ("Every command answers within `COMMAND_DEADLINE`") and the daemon's lock discipline in `docs/agents/handoffs/M2S1-07a-daemon-workspaces.md` ("Never wait for a root, git, the disk or a recorder while holding Edit"; "The disk: `disk(stop, until, work)`, off the runtime's threads").
- **Reproduced:** Yes, in `target/review-copy/` by checking `tokio::task::try_id().is_some()` inside `Registered::find`, `slot::verify`, and `open_log`: a single check run + `logs::output` executed `Registered::find` 6 times, `slot::verify` 1 time, and `open_log` 1 time directly on Tokio runtime worker threads.
- **Suggested fix:** Move `Registered::find`, `slot::verify`, and `open_log` off runtime threads via `workspaces::disk` / `spawn_blocking` and outside `Edit` (for `enqueue` and `refusal`, run `find` before taking `Edit` or bound it via `disk`, accepting that the final on-disk check before spawn is `last_look` off-runtime); in `checks/logs.rs:output`, take `Edit` only around checking `live()` and querying the single worktree (or pass `worktree_id` / cache `run_id -> worktree_id` in `State`) using `edit_until`.

### 5. [High] `checks/slot.rs` canonicalizes `slots_root` before `files::folder`, defeating `O_NOFOLLOW` and `private` on `slots_root`

- **Location:** `crates/atrium-daemon/src/checks/slot.rs:19-22`
- **Failing scenario:**
  1. Check 0 of a 2-check run starts with build slot `<slots_root>/<hash>/0` (`slots_root` is `<cache>/atrium`).
  2. Before check 1 starts, `<slots_root>` itself is moved aside and replaced with a symlink to a foreign (even `0o777` world-writable) directory containing `<hash>/0/.atrium-slot` copied from the real slot.
  3. `slot::verify` executes `files::folder(&slots.canonicalize()?)?`. Because `slots.canonicalize()?` resolves the symlink on `slots_root` before calling `files::folder`, `O_NOFOLLOW` never sees the symlink, and `files::private` is never called on the resolved `slots_root`.
  4. `slot::verify` returns `Ok(())`, and check 1 runs with `$ATRIUM_SHARED_DIR` pointing through the symlink into the foreign directory.
- **Contract sentence broken:** `docs/contracts/m2-stage1.md` S8 ("a slot whose marker doesn't match, or whose path is a symlink or isn't owned by the user, is refused").
- **Reproduced:** Yes, in `target/review-copy/` (`repro_f5_symlinked_slots_root_passes_slot_verify`): replacing `<cache>/atrium` with a symlink to a `0o777` foreign directory containing `<hash>/0/.atrium-slot` passed `slot::verify`, check 1 passed, and `foreign_slot/ran` was created.
- **Suggested fix:** Do not call `slots.canonicalize()` in `slot::verify`. Walk or open `slots` without following a symlink at `slots` itself (`files::folder(slots)?` — since `State::new` already canonicalized the parent cache directory with `crate::resolved(&cache).join("atrium")`) and call `files::private(&root)?` on it (or walk from `/` with `O_NOFOLLOW` on `slots` and every component below the resolved cache parent).

### 6. [Medium] `Sink::fingerprint` discards `Registered::find()`'s `Folder` identity, allowing git fingerprinting in a replaced `Main` or `Discovered` worktree

- **Location:** `crates/atrium-daemon/src/checks/sink.rs:246-249`
- **Failing scenario:**
  1. A check run starts in a `Main` or `Discovered` worktree (`record.leaf == None`), recording its original `(dev, ino)` in `open.folder`.
  2. While check 0 runs, the worktree directory is renamed aside and replaced by a brand-new directory (different inode) at the same path containing `.git` and attacker-controlled files (e.g., modified tracked files triggering a clean filter).
  3. Check 0 finishes, and `Runner::execute` calls `Sink::fingerprint`. Line 248 calls `registered.find()?` and discards the returned `Folder` without comparing it to `open.folder`. Because `leaf == None`, `registered.find()` succeeds on the new directory, and `git_read.tree_fingerprint` runs git (including clean filters) inside the replaced directory.
- **Contract sentence broken:** `docs/contracts/m2-stage1.md` S9 / §3.5 and round 1 Finding 1 (a run must execute only against the worktree folder identity it was accepted for).
- **Reproduced:** Yes, in `target/review-copy/` (`repro_f6_fingerprint_runs_in_replaced_main_worktree`): replacing the `Main` worktree directory with a new inode containing `.git` and a marker file during check 0 caused the closing `after` fingerprint to execute git's clean filter inside the replaced directory.
- **Suggested fix:** Compare `registered.find()?` against the active open run's `folder` in `book.open` (rejecting the fingerprint if no matching open run for `worktree` has `open.folder == found`).

### 7. [Medium] `checks::room` excludes all queued `AfterTurn` runs while `book.ends` is empty and inserts before supersession finishes, allowing `ListCheckRuns` to exceed the S14 cap of 56

- **Location:** `crates/atrium-daemon/src/checks.rs:290-330,344-359`
- **Failing scenario:**
  1. A worktree is at the S14 cap: 20 finished runs + 4 running runs + 31 manual queued runs + 1 `AfterTurn` queued run (`A1`) = 56 runs.
  2. A new `AfterTurn` run (`A2`) arrives. `room()` sees `book.ends.is_empty() == true`, excludes `A1`, admits `A2`, inserts `A2` into SQLite (now 57 rows), and calls `runner.enqueue(A2)` — which spawns an asynchronous task to finish `A1` as `Superseded` after `A2` releases `Edit`.
  3. Any `ListCheckRuns` call before `A1`'s `finish_run` completes returns **57 runs** (> 56, even on a completely healthy store).
  4. Worse, if additional `AfterTurn` enqueues (`A3`, `A4`, …) line up on `Edit` ahead of `A1`'s spawned `updated(Superseded)` task (Tokio's `Mutex` is FIFO), `book.ends` is still empty and `room()` excludes **every** queued `AfterTurn` run on that worktree (not at most one), admitting all of them before any superseded run is finished and pushing `ListCheckRuns` to `56 + k`.
- **Contract sentence broken:** `docs/contracts/m2-stage1.md` §3.4 (`ListCheckRuns`) and §5 / S14 ("`CheckRunList`: active plus kept = at most `CHECK_RUNS_KEPT_PER_WORKTREE + MAX_QUEUED_RUNS_PER_WORKSPACE + MAX_RUNNER_SLOTS`", i.e. 56).
- **Reproduced:** Yes, in `target/review-copy/` (`repro_f7_room_exceeds_s14_cap_of_56`): a single supersede produced 57 runs in `ListCheckRuns`, and concurrent supersedes pushed it further over 56.
- **Suggested fix:** Either finish the superseded queued `AfterTurn` run(s) synchronously under the same `Edit` before inserting the replacement (or let `room` exclude at most 1 queued `AfterTurn` run AND only when none is already awaiting supersession, while bounding `ListCheckRuns` or preventing new `AfterTurn` insertions until the superseded run's end is stored).

### 8. [Medium] `StartThread { location: NewWorktree }` can return `DeadlineExceeded` after already starting worktree creation

- **Location:** `crates/atrium-daemon/src/sessions.rs:1106-1137`
- **Failing scenario:**
  1. A client calls `StartThread { location: LocationRequest::NewWorktree { ... } }`.
  2. `sessions::start_in` calls `worktrees::create_for_session(..., decision.until).await?`, which persists `WorktreeState::Creating` in SQLite, posts `WorktreeUpdated`, and spawns the background task that creates the git branch and worktree on disk.
  3. Before `launch` reaches `decision.act()`, `create_thread`, `self.ws.edit()`, `begin_incarnation`, or `signal` crosses `decision.until`.
  4. `run_decided` sees `acts` unset, sets `acts = false`, and returns `Err(ErrorCode::DeadlineExceeded)` to the client — while the newly created branch and worktree continue to `WorktreeState::Ready` on disk with no thread.
- **Contract sentence broken:** `docs/contracts/m2-stage1.md` S14 ("Every command answers within `COMMAND_DEADLINE` … Past it, they are cancelled and the answer is `DeadlineExceeded`") and stage C's own decision in `docs/agents/handoffs/M2S1-07a-c.md` ("`DeadlineExceeded` always means that nothing was started and nothing will be").
- **Reproduced:** Yes, in `target/review-copy/` (`repro_f8_new_worktree_deadline_exceeded_still_creates_worktree`): gating `before("create_thread")` caused `start_in` to return `DeadlineExceeded` while the new worktree (`atrium/repro-wt`) completed to `WorktreeState::Ready`.
- **Suggested fix:** Decide `decision.act` inside `create_for_session` right before persisting `WorktreeState::Creating` and spawning the worktree creation task (or roll back/cancel worktree creation if the thread does not start before `act`), and keep `start_thread` completing once `act` has committed so the client gets the thread (or an honest error) rather than `DeadlineExceeded` alongside an already-started worktree.

### 9. [Medium] Workspace `StartThread` splits `undo` into two independent calls, allowing `archive` to succeed while `close_incarnation` fails (triggering D3) and dropping pending undos on clean stop

- **Location:** `crates/atrium-daemon/src/sessions.rs:348-358,384-441`, `crates/atrium-daemon/src/commands.rs:647-659`
- **Failing scenario:**
  1. In workspace `StartThread`, `launch` succeeds on `begin_incarnation` (opening a `sessions` row with `ended_at_ms IS NULL`), then `signal(Starting)` fails (or `decision.act` returns `DeadlineExceeded`).
  2. `launch` calls `self.undo(thread, Some(incarnation), false).await`. `close_incarnation` (`store.append`) fails (e.g., transient I/O error or storage full), so `undo` spawns a background retry task for closing the incarnation and returns.
  3. `commands::start_thread` catches `Err` from `launch` and immediately calls a **second** `inner.undo(&thread, None, true).await`, which calls `store.archive(&thread)`. That write succeeds, archiving the thread while its incarnation is still open with zero events — the exact D3 state where `RemoveWorkspace` is refused with `Busy` and the user cannot see the thread to intervene.
  4. Furthermore, if the daemon receives a clean stop (`Phase::Stopping`) while an `undo` retry task is waiting on a full disk, the retry task exits (`sessions.rs:399`) without persisting anything; on the next start, the unstarted workspace thread reappears in `ListThreads` and `SubscribeInbox` (and if its incarnation was never closed, keeps blocking removal).
- **Contract sentence broken:** `docs/contracts/m2-stage1.md` S13 (workspace removal must not be permanently blocked by a failed start) and round 1 D4 ("what it stored before goes as soon as the store lets it").
- **Reproduced:** Yes, in `target/review-copy/` (`repro_f9b_workspace_split_undo_triggers_d3`): failing `signal` and `append` during `bench.start(&linked)` caused `archive` to succeed (`store.threads()` empty) while `RemoveWorkspace` failed with `ErrorCode::Busy`.
- **Suggested fix:** Do both `close_incarnation` and `archive` in a **single** `undo(thread, Some(incarnation), launch.unlisted)` call inside `launch` (never calling `archive` until `close_incarnation` succeeds), and only have `start_thread` call `undo(thread, None, true)` when `launch` failed before `begin_incarnation` (or pass `unlisted` cleanup ownership entirely to `launch`).

### 10. [Low] `follow` sleeps up to 1 s without selecting on check completion or daemon stop, and runs `supervise::identify` on Tokio runtime threads

- **Location:** `crates/atrium-daemon/src/checks/sink.rs:297-318`
- **Failing scenario:** A check runs for >1 s, so `follow`'s backoff reaches `Duration::from_secs(1)`. When the check finishes (`clear`/`unverified`) or the daemon stops (`state.stop.cancel()`), `follow` stays asleep in `tokio::time::sleep(pause)` for up to 1 s without selecting on check end or `state.stop`. While running, it also calls synchronous `supervise::identify` (`/proc` or `proc_pidinfo`/`proc_pidpath`) directly on a Tokio worker thread. If it wakes right as `Daemon::stopped()` checks `Arc::strong_count` and upgrades `Weak<Inner>` to await `process_confirm`, it transiently retains `Arc<Inner>` after `stop_all`.
- **Contract sentence broken:** Brief / §5 shutdown cleanliness (background work should end promptly with its check and with daemon stop).
- **Reproduced:** Not via test; verified by code inspection.
- **Suggested fix:** Select `tokio::time::sleep(pause)` against both the run's/row's cancellation (or a per-row `Notify`/`CancelToken` fired in `clear`/`unverified`) and `state.stop.cancelled()`, and run `supervise::identify` in `spawn_blocking` (or keep it bounded and short-lived).

### 11. [Low] Workspace `ResumeThread` is missing from `is_slow`, stalling its connection's reader for up to `COMMAND_DEADLINE`

- **Location:** `crates/atrium-daemon/src/commands.rs:58-87,692-700`, `crates/atrium-daemon/src/server.rs:342-371`
- **Failing scenario:** A client sends `ResumeThread` for a workspace thread whose previous incarnation is taking several seconds to end (or while `Edit` is contended). Because `ResumeThread` is not matched in `commands::is_slow`, `server.rs:364` awaits it directly in the connection reader task instead of spawning it on a slow slot. Every subsequent command on that connection (such as `CancelCheckRun`, `SetFocus`, or `ShutdownDaemon`) is blocked for up to `COMMAND_DEADLINE` (8 s), and client disconnect is not noticed until `run_decided` finishes. (Note: the stage C handoff mentions this under "Known limits", but `commands.rs` `is_slow` is an owned path of M2S1-07a and `StartThread` outside Home is already in `is_slow`.)
- **Contract sentence broken:** Brief owned-paths requirement ("`commands.rs`: only this task's arms, and `is_slow` for this task's commands") and M1 connection responsiveness.
- **Reproduced:** Not via test; verified by code inspection of `commands.rs:58-87` and `server.rs:342-371`.
- **Suggested fix:** Include `DaemonCommand::ResumeThread { .. }` in `commands::is_slow` (or gate it on non-Home threads if Home must stay inline, though `is_slow` only inspects the command enum so matching `ResumeThread` directly is simplest and safe).

---

## Answers to review points 2 to 7

### 2. New pieces
- **`Decision` and `run_decided` (`commands.rs:212-260`):** The `OnceLock<bool>` handshake is sound in isolation: either `act()` wins (`true`) and `run_decided` awaits `result` so nothing committed is lost to a late `DeadlineExceeded`, or `run_decided`'s timeout wins (`false`) and `act()` returns `DeadlineExceeded` so nothing starts afterward. Two caveats: (a) for `StartThread { NewWorktree }`, `create_for_session` starts irreversible work *before* `act()` (Finding 8); (b) after `act()` succeeds on `ResumeThread`, `launch` awaits `self.refresh_thread(thread).await` (a store read), which is unbounded if the store stalls after `act()` (safe for correctness since the session already committed, just delays the response).
- **Taking back what was stored (`checks.rs:335-343` `abandon`; `sessions.rs:384-441` `undo`):** `abandon` for checks is sound—it stores `Interrupted` under the same `Edit` and falls back to `unsettled` (`book.ends`) on store error, keeping the slot/queue accounted for. `undo` for sessions has Finding 9 (split into two calls allowing archive-before-close -> D3, and losing pending retries on a clean stop).
- **Hidden workspace thread (`Launch::unlisted`):**
  - *List / SubscribeInbox / two clients:* `ListThreads` filters non-Home threads through `hub.thread(&id).is_some()`, `SubscribeInbox` reads `hub.threads` (and its `refresh_thread` ignores unlisted threads because `hub.thread_changed` returns `None` if absent), and client 2 cannot discover the random `thread_id` while unlisted. (If client 2 somehow guessed the `thread_id`, `GetThread` and `Subscribe` read SQLite directly without checking `hub.threads`, which is harmless in practice due to unguessable IDs.)
  - *Archive / Resume:* Both call `inner.listed(thread)?`, so neither can touch an unlisted thread.
  - *RemoveWorkspace / RemoveRoot:* **Broken** — `registration::remove` only checks `hub.members`, missing unlisted threads in `inner.sessions()` (Finding 2).
  - *Restart:* After a crash or clean stop while `undo` is retrying, the unarchived row in SQLite reappears on restart (handoff "For the orchestrator to file" #3, also Finding 9).
- **`follow` (`checks/sink.rs:297-318`):** Cannot make a row name another process via `ProcessId` reuse (`processes.process_id` is `INTEGER PRIMARY KEY AUTOINCREMENT` in `0002_workspaces.sql:121`, and `UPDATE processes ... WHERE process_id = ?1` is a no-op once `clear` deletes the row). Cannot match a reused PID after exit/reap unless the OS reuses the exact same `(pid, pgid, start_time)` — practically impossible on macOS (`us` resolution) and unreachable within 10 ms jiffy resolution on Linux while `rows` still contains `id`. It **can** outlive the check and daemon stop by up to 1 s and runs `supervise::identify` on runtime threads (Finding 10).
- **`last_look` (`checks/sink.rs:348-373`):** Checks `book.open` (marking `open.cut = true` if cancelled), `registered.find()? == folder`, and `slot::verify`. Gaps: runs blocking disk I/O on runtime threads (Finding 4), `slot::verify` canonicalizes `slots_root` (Finding 5), and it does not check `state.stop.is_cancelled()` (caught later in `confirm` or `blocks.intent`).
- **`checks/files.rs`:** Clean fd-relative traversal using `O_RDONLY | O_DIRECTORY | O_NOFOLLOW | O_CLOEXEC` for folders and `O_RDONLY | O_NOFOLLOW | O_NONBLOCK | O_NOCTTY | O_CLOEXEC` + `fstat` (`is_file`, `mine`) for files; `remove` unlinks symlinks without following them and handles both `EISDIR` (Linux) and `EPERM` (macOS). Solid. Note `names()` uses `Dir::read_from(folder)` on an open fd; since `remove` only calls it once per freshly opened directory fd, offset-0 assumption holds.

### 3. M1 (Home threads)
- Apart from the one intentional change the handoff names — `*stop.borrow()` in `sessions.rs:896` preventing an archived Home thread from spawning its agent after `ArchiveThread` — Home threads follow the exact `dev` code paths: `commands.rs:265-272` (`StartThread`), `commands.rs:635-659` (`start_thread` with `unlisted: false`, `decision: None`), `commands.rs:693` (`resume_thread` without `run_decided`), `sessions.rs:292` (no `Edit` lock in `launch`), `sessions.rs:879` (`Place::home` without `place::resolve`), and `checks.rs:795` (`should_notify` returns `false` for `Location::Home`).
- **`ListThreads` (`commands.rs:664-671`):** Retains every thread where `thread.location == Location::Home || hub.thread(&thread.thread_id).is_some()`. For Home threads this is identical to `store.threads()` on `dev`.
- Note: Home threads still inherit `dev`'s D4 bug (publishing before `launch` without retryable undo; listed separately below).

### 4. S12 and S13 as a whole
- **S12 (verdicts, inbox, notifications):** The store-level watermark (`verdict_seq`), `is_latest_completed_turn`, pruning-clears-flags, and `settled` refreshing all worktree members work cleanly together; `hub.rs:226-247` routes `NotifyReason::ChecksFailed` through `checks::should_notify` under the hub lock (pure check, no I/O) and shares the 30 s per-thread cooldown. One gap: `settled` refreshes threads sequentially outside `Edit`, which is fine because `refresh_thread` serializes on `inner.refresh`, and every finished run refreshes all members.
- **S13 (blocks, crash recovery, removal):** Blocks are checked in `may_start` and again in `blocks::Recorder::intent` before every process; `Recorder::confirm` no longer hangs on a stalled store; `honest` ensures stops yield `Interrupted` rather than `Cancelled` or `Error`, and every run transitions to `Finished` once (SQLite `ws_finish_run` makes the first finish win, and `unsettled`/`settle` retries failed end writes while blocking new starts). The remaining S13 holes are Finding 2 (hidden starting thread bypassed by `RemoveWorkspace`/`RemoveRoot`), Finding 3 (refused queued run still spawning a `git` fingerprint process after `Finished`), Finding 5 (symlinked `slots_root`), Finding 6 (replaced `Main`/`Discovered` worktree during fingerprint), and Finding 9 (split `undo` triggering D3).

### 5. Locks and waits
- **Lock order & deadlocks:** No lock-order inversion found. `book` and `hub` locks are never held together or across awaits; `rows` mutex is never held across awaits; `Edit` is taken before `hub` (briefly) and never held while waiting on a root lock. `Runner::enqueue` is synchronous under `Edit` (only locks the runner's internal mutex, which `Runner` holds briefly around state updates and `spawn_recorded`, already noted as an accepted decision/known limit).
- **Awaits under locks / unbounded waits:**
  - `checks/logs.rs:184-189` holds `Edit` (acquired with `edit`, not `edit_until`) across `result()`, which awaits up to 512 sequential `store.runs(&tree)` calls (Finding 4).
  - Already known and being done (not re-filed): `create_rule`, `sessions::launch`, and `checks/sink::may_start` still use `edit` instead of `edit_until`.
  - `commands.rs:692` (`ResumeThread` on workspace threads) is missing from `is_slow`, blocking the connection reader for up to 8 s (Finding 11).
  - `sessions.rs:365` awaits `refresh_thread` after `Decision::act` (unbounded if SQLite hangs, though after commit).
- **Blocking disk I/O on runtime threads:** Widespread across stage C (`Registered::find` under `Edit` and in `fingerprint`/`last_look`/`place::resolve`, `slot::verify`, `open_log`, `supervise::identify` in `follow`) — Findings 4 and 10.
- **Work outliving stop:** `follow` sleeps up to 1 s without selecting on `state.stop` (Finding 10); `unlink_logs` spawns blocking unlinks that can outlive stop (documented and safe because `sweep_logs` cleans up on restart); `undo` exits cleanly on `Phase::Stopping` (but loses pending undos, Finding 9).

### 6. Tests
- **Broken test on HEAD:** `sessions::place::tests::a_folder_that_another_one_replaces_is_no_place` fails at `db0330d1` (Finding 1).
- **Promise coverage & mutation gaps:**
  - Mutation testing confirmed 16 of 17 round 1 fixes (counting D1/D2/D4) fail their tests when reverted.
  - `what_is_too_long_is_invalid_first` (`m2s1_checks.rs:944`) only tests a valid ready worktree, so moving the size checks after `ready_tree` still passes; it also doesn't test `checks: Some(vec![])` or `checks.len() > MAX_CHECKS_PER_ROOT`.
  - `a_decision_during_the_first_fingerprint_counts` (`m2s1_checks.rs:855`) has a live race with Run 1's bogus `after` fingerprint (Finding 3).
  - `ended`'s timeout in `sessions.rs:850` is not proved by `a_resume_answers_by_its_deadline_and_starts_nothing_after_it` (accurately noted in the handoff).
- **Time, idle machine, home/git config:**
  - All check-running tests use `isolated(...)` with `env_clear()`, temporary `HOME` under `/tmp`, `GIT_CONFIG_GLOBAL=/dev/null`, and `GIT_CONFIG_NOSYSTEM=1`.
  - `sessions/tests.rs` and `sessions/place/tests.rs` call `Bench::new` without `isolated(...)` (contrary to `Bench`'s doc comment "Only for an isolated test"), though none of them run shell checks and `atrium-git` isolates git's own environment.
  - `sessions/tests.rs:105` asserts `asked.elapsed() < COMMAND_DEADLINE + SOON / 4` (13 s for an 8 s deadline) — 5 s slack is reasonable, though tight under extreme host stall. No fixed-sleep synchronization races remain except the `after`-fingerprint race in `m2s1_checks.rs:894-907` (Finding 3).
- **`s13_killed_during_a_check` on macOS:**
  - `s13_killed_during_a_check` itself **does hold on macOS**: `/bin/sh` execs `/bin/bash` preserving `(pid, pgid, p_start)` while `proc_pidpath` updates to `/bin/bash`; `follow` updates the SQLite row; `daemon_to_kill` waits until `rows.iter().all(recorded)`; `/bin/sleep 0.02` works on BSD/macOS; `tempdir_in("/tmp")` satisfies `home.starts_with("/tmp")`; `kill_recorded` kills the orphaned process group and drains it cleanly.
  - **Caveat:** `s13_killed_during_a_check` explicitly waits for `follow` to converge before `SIGKILL`, so it does not cover crashes in the pre-`follow` window.
  - **Blocking macOS failure in stage C's un-ignored test:** `s13_killed_during_check_commit_and_terminal` (`m2s1_recovery.rs:303`, un-ignored by stage C) runs `killed_during_a_commit` through the same `daemon_to_kill` loop (`rows.iter().all(recorded)`) on `git`, which has **no `follow`**. On macOS, `/usr/bin/git` is Apple's `xcrun` shim that `exec`s `/Library/Developer/CommandLineTools/usr/bin/git` (or Xcode's `git`), so whenever `identify_spawned` captures `/usr/bin/git` before `exec`, `rows.iter().all(recorded)` stays false until timeout (and in production `kill_recorded` returns `Unverified`).

### 7. Merge integrity, handoffs, and "For the orchestrator to file"
- **Merge integrity (`db0330d1`):** Merge doubled the `gitdir` backlink check across `worktrees::git_dir` (stage B) and `sessions/place.rs::owner` (stage C) and broke `a_folder_that_another_one_replaces_is_no_place` (Finding 1). No other lost or doubled changes were found in `commands.rs`, `hub.rs`, `checks*`, or `sessions*`.
- **Handoff accuracy:**
  - `docs/agents/handoffs/M2S1-07a-daemon-workspaces.md` is stale relative to `db0330d1`: it still states `M2S1-07a-c.md` was "written before the merge", "C has none yet" for reviews, lists `start_thread_in_new_worktree`, `draining_lets_a_run_start_its_next_check`, `req6_recovery_order`, and `s13_killed_during_check_commit_and_terminal` under "Still to run" as ignored, and reports pre-merge counts (`319 passed, 38 ignored`).
  - `docs/agents/handoffs/M2S1-07a-c.md` has pre-merge counts (`307 passed`, `73` unit tests; HEAD has 87 unit tests with 1 failure, 375 tests total with 34 ignored), overstates "`DeadlineExceeded` always means that nothing was started and nothing will be" (false for `NewWorktree`, Finding 8), and understates the `room` cap overflow under "Known limits" as "one run over its cap" only when the store starts refusing ends (false — happens on a healthy store and can grow past +1, Finding 7).
- **Assessment of "For the orchestrator to file" in `M2S1-07a-c.md`:**
  - **Item #1 (`atrium-host`, `supervise.rs:477` — `exec` / macOS `/usr/bin/git` shim):** **Must be solved (or mitigated for `git`) before this task can merge if macOS CI runs the suite**, because stage C un-ignored `s13_killed_during_check_commit_and_terminal` which will fail on macOS when `/usr/bin/git` execs the real git binary (see point 6).
  - **Item #2 (`atrium-checks`, `runner.rs`):** Accurately described; additionally, `runner.rs:497` runs the closing `after` fingerprint even when cancelled before check 0 runs (contributes to Finding 3).
  - **Item #3 (`upkeep.rs`):** Misfiled/incomplete — `upkeep.rs` is in `atrium-daemon` (not another crate, though outside M2S1-07a's brief owned paths), and the description ("After a crash between storing a workspace thread and starting it") omits that a **clean daemon stop** while `undo` is waiting on a full disk produces the exact same unstarted thread on restart (Finding 9).
  - **Item #4 (`atrium-git` temp files after SIGKILL):** Accurately described; does not block merging M2S1-07a.

---

## What I ran and what I only read

### Commands run (worktree at `db0330d1`, `CARGO_TARGET_DIR=target`, `CARGO_BUILD_JOBS=4`)
- `cargo clippy -p atrium-daemon --locked --offline --all-targets -- -D warnings` — **passed** (0 warnings).
- `cargo test -p atrium-daemon --locked --offline --no-fail-fast` — **failed** on `--lib` (86 passed, 1 failed: `sessions::place::tests::a_folder_that_another_one_replaces_is_no_place` at `crates/atrium-daemon/src/sessions/place/tests.rs:192`); all integration test binaries passed (34 ignored across `m2s1_adversarial`, `m2s1_streams`, `m2s1_terminals`).
- In a temporary copy under `target/review-copy/` (built with `CARGO_TARGET_DIR=target/review-copy/target`, deleted afterwards, worktree verified clean with `git status --short`):
  - Reproduced Findings 2, 3, 4, 5, 6, 7, 8, and 9 (plus Home-thread D4 below) via targeted unit and integration tests.
  - Mutation-tested round 1 findings 1–12, 14, D1, D2, and D4 against their corresponding unit/integration tests.
- Worker policy denials encountered (not worked around): `git archive`, `du`, `cd`, and `grep` with `\|` pipes were denied by the pre-tool hook; plain `cp`, `cargo --manifest-path`, and simple `grep` were used instead.

### Only read (not executed)
- macOS behavior (`atrium-host/src/supervise.rs` `platform_identify`, `proc_pidpath`, `/bin/sh` and `/usr/bin/git` shims) — Linux host only.
- git 2.39 behavior — host has git 2.56.1.
- Finding 10 (`follow` outliving check/stop) and Finding 11 (`ResumeThread` missing from `is_slow`) — verified by code inspection.

---

## Bugs already on `dev`

1. **D4 for Home threads (`crates/atrium-daemon/src/commands.rs:635-659`):** `start_thread` publishes a Home thread (`thread_added`) before `launch`, and on `launch` failure only attempts a single best-effort `store.archive(&thread)`. If `begin_incarnation` and `archive` fail (e.g., storage read-only / I/O error), a visible `Starting` Home thread with incarnation 0 remains in `hub.threads` and `ListThreads` permanently. (Reproduced in `target/review-copy/`.)
2. **D2 for Home threads (`crates/atrium-daemon/src/commands.rs:692-695`, `crates/atrium-daemon/src/sessions.rs:849-856`):** Home `ResumeThread` waits without a deadline (`decision: None`) for a previous ending session and is not in `is_slow`.
3. **D3 (`crates/atrium-daemon/src/upkeep.rs`, `crates/atrium-core/src/store/writer.rs`):** An archived thread with an open zero-event incarnation row blocks workspace removal (untouched per round 1 instructions; stage C's split `undo` in Finding 9 creates a new path into it).
4. **`atrium-checks/src/runner.rs` (handoff item #2 + closing fingerprint):** Besides the three issues already listed in the handoff, `Runner::execute` (`crates/atrium-checks/src/runner.rs:497`) runs the closing `after` fingerprint even when the run was cancelled before any check executed.

