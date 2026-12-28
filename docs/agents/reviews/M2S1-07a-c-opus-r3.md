# M2S1-07a review, stage C, round 3

- **Reviewer:** Claude Opus 5.5 (GPT-6.3 Astra wrote the round)
- **Commit:** `a18ad719`; the round itself is `8f090ab5`
- **Verdict:** **request changes** (1 High, 2 Medium, 3 Low)

All eleven findings of round 2 are fixed where they were reported. Findings 1, 2, 3 and 4 below are new effects of those fixes.

## Round 2's findings

"Mutant" means that I took the fix out in a copy and saw the named test fail.

| # | State | Evidence |
|---|---|---|
| 1 | Fixed | The duplicate backlink check is gone, and the placement test passes. |
| 2 | Fixed | Mutants: without the live-session look in `remove`, and without `usable` in `reserve`, `removal_and_a_hidden_start_exclude_each_other` fails. |
| 3 | Fixed for a refused or cancelled run | Mutant: without the task id, `a_fingerprint_belongs_to_one_run_even_in_the_same_worktree` fails. A superseded run still has the problem: finding 5. |
| 4 | Fixed | Read: the folder, slot and log looks go through `disk`; `logs::output` drops `Edit` before its second lookup, and both lookups have a deadline. |
| 5 | Fixed, with a new side effect | Mutant: without `private(&root)`, `a_linked_or_writable_slots_root_stops_the_next_check` fails. Side effect: finding 4. |
| 6 | Fixed | Mutant: without the folder comparison, two tests fail. |
| 7 | Fixed | Mutant: without `room`, `a_pending_supersession_does_not_buy_an_extra_place` and `ends_that_cant_be_stored_hold_every_start` fail. |
| 8 | Fixed by stages A and B | `start_in` starts the reserved worktree only after the session was accepted. Only read. |
| 9 | Fixed for a start; a resume has a new gap | Mutant: without closing the incarnation, three tests fail. Gap: finding 3. Restart cleanup: findings 1 and 6. |
| 10 | Fixed | Mutant: without the row's exit, `following_a_process_ends_with_its_row_or_the_daemon` fails. |
| 11 | Fixed, with a new side effect | Mutant: back in the reader, two tests fail. Side effect: finding 2. |

## New findings

### 1. [High] A start that wasn't taken back keeps the whole daemon from starting while the disk is full

- **Where:** `crates/atrium-daemon/src/sessions.rs:1103-1110` (`recover_starts`), called with `?` from `crates/atrium-daemon/src/checks.rs:669`. `archive` is refused while the store is read-only (`crates/atrium-core/src/store/writer.rs:682`).
- **Scenario:**
  1. The disk falls below the free-space limit between `create_thread` and `begin_incarnation` of a workspace thread.
  2. The start fails with `StorageReadOnly`. Its rollback needs `archive`, which is refused for the same reason, so the row with the empty title stays.
  3. The daemon is restarted while the disk is still full. `recover_starts` gets `ReadOnly`, and `Daemon::start` returns an error. Every further start fails the same way until the user frees space.

  Home threads, the history and the "storage full" item are unreachable too. The full disk is itself what causes the failed rollback, so the two come together.
- **Breaks:** `docs/contracts/m1.md` §7: "Cleanup still works while read-only […] It recovers by itself when space returns", and the inbox shows a "storage full" item.
- **Reproduced:** yes, with the store's own free-space probe. Without a pending start the daemon starts on the full disk (discovery is skipped with a message). With one: `store: storage is full (0 bytes free)`. With `recover_starts` taken out it starts.
- **Fix:** don't fail the start on `ReadOnly`. Leave the row, keep pending starts out of `hub.load` (see finding 6), and archive them once the store can be written. Other store errors can still fail the start. Add this restart as a test. Stages A and B are being changed to rely on `recover_starts`, so they need this too.

### 2. [Medium] A Home resume can start an agent after the daemon has stopped its sessions

- **Where:** `crates/atrium-daemon/src/commands.rs:730-738` (the detached task), `crates/atrium-daemon/src/sessions.rs:336-397` (`reserve` looks at the phase only for workspace threads), `crates/atrium-daemon/src/lib.rs:1298-1302`.
- **Scenario:**
  1. A Home thread's session is ending. The user resumes the thread, and the resume waits for that end.
  2. The daemon is told to stop (`SIGINT`, `ShutdownDaemon`). The connection goes, but the resume is now a task of its own that nothing waits for.
  3. The old session ends. `sessions::stop_all` finds no session and returns. The resume wakes, reserves the thread, opens an incarnation and starts the agent. Nobody tells that agent to stop, and its incarnation isn't closed.

  It also happens when the store is slow in `resume_id`. `can_start_turns` was asked before both waits and isn't asked again.
- **Breaks:** the promise of `Daemon::served` ("its connections are closed and its sessions ended"), and the brief's rule that M1 stays as it is for Home. When the resume ran in the reader, the stop cut it off after 2 s, or `stop_all` still saw its session.
- **Reproduced:** yes. The first scenario, with no gate in the store, gave an agent after the stop in 8 of 8 runs. A second test held `resume_id`. With the resume back in the reader, both tests pass.
- **Fix:** ask for `Phase::Running` in `reserve` for every location, under the `sessions` lock and right before the insert. The phase is set before `stop_all` looks, so either the resume sees the stop or `stop_all` sees the session. `a_home_resume_survives_a_disconnect_during_launch` covers only the disconnect; add the stop.

### 3. [Medium] A second resume can leave an open incarnation that blocks the removal of its workspace for ever

- **Where:** `crates/atrium-daemon/src/sessions.rs:438-462` (`try_undo`), `crates/atrium-daemon/src/commands.rs:753` and `795-806` (`resume`).
- **Scenario:**
  1. Resuming a workspace thread opens incarnation 2, and then fails (`signal` fails, or the deadline comes). The store also refuses the closing events, so the rollback is to be tried again in 2 s.
  2. The store works again, and the user resumes before that retry. `resume` closes the incarnation that the hub shows, which is still 1. Then it opens 3.
  3. The retry for 2 gets `StaleIncarnation`, which counts as done. The row of incarnation 2 never gets an end.

  From then on `RemoveWorkspace` answers `Busy` ("an agent session is live") with nothing live. A restart doesn't help, because recovery closes only the current incarnation.
- **Breaks:** S13: "Finished history never refuses."
- **Reproduced:** yes, also after a restart. **This round introduced it:** the round removed the `refresh_thread` after a rollback. With that call back, the hub shows 2, the second resume closes it, and the removal succeeds.
- **Not issue #66:** that one is about an archived thread. This thread is listed and works.
- **Fix:** in `resume`, take the incarnation to close from the store, not from the hub's copy. Putting the refresh back also works, but it depends on one more store call that can fail.

### 4. [Low] No check runs if a folder above the cache can be entered but not listed

- **Where:** `crates/atrium-daemon/src/checks/slot.rs:22-25`, with `folder_in` in `crates/atrium-daemon/src/checks/files.rs`.
- **Scenario:** `/home` has mode 0711, as on some shared machines, and the repository is on another disk (`/srv/code`). `verify` now opens every folder from `/` for reading, which needs read permission on each. Every run ends with `the build slot can't be used: Permission denied`, although the runner has just made that slot.
- **Breaks:** S8, which refuses a slot for its marker, a link or its owner, not for the mode of a folder far above it.
- **Reproduced:** yes, with a cache folder of mode 0311. With the lookup of before this round, the check passes.
- **Fix:** open the folders above the slots root only to walk through them (`O_PATH` on Linux, `O_SEARCH` on macOS). Or resolve the parent, as the runner does, and open the slots root itself without following a link.

### 5. [Low] A superseded run still takes its closing fingerprint

- **Where:** `crates/atrium-daemon/src/checks/sink.rs:305-307`. `open.cancelled` doesn't cover supersession, which only the runner knows.
- **Scenario:** an automatic run is taking its first fingerprint when a newer turn's run supersedes it. The daemon stores and shows it as `Running`. The runner then skips its checks, and git and the repository's clean filters read the whole tree once more. This can hold the slot for up to 60 s while the newer run waits. It is round 2's finding 3, for the one kind of ended run that the fix left out.
- **Breaks:** no contract sentence directly. The handoff says that a run that no longer counts gives no fingerprint.
- **Reproduced:** yes: two fingerprints for a superseded run whose only check is `Skipped`.
- **Fix:** when an automatic run is accepted, mark the older automatic runs of that worktree that are still `Queued` in the book, and let `fingerprint` refuse those. If you leave it to issue #69 instead, say so in the handoff.

### 6. [Low] No test proves the cleanup of pending starts after a restart

- **Where:** `crates/atrium-daemon/src/sessions/tests.rs:229-268`.
- **Scenario:** with the archiving in `recover_starts` taken out, `a_restart_finishes_taking_back_a_failed_start` and all other session tests still pass. `ListThreads` hides such a thread anyway, and M1's recovery has already closed its incarnation. But the hub then loads the thread, so `SubscribeInbox` would show it with an empty title. The handoff says that this mutant was seen to fail.
- **Breaks:** the brief: "Each safety promise has a test that fails when its check is removed."
- **Reproduced:** yes. The mutant survives, and the hub does list the thread.
- **Fix:** after the restart, also assert that `SubscribeInbox` has no thread.

## Points 2 to 7

**2. Starts and removals.**
- A start and a removal exclude each other in both orders. The order of archive and launch is sound too.
- The empty title holds as the sign: `title_from` never gives an empty one, a rename refuses one, no event changes the title, and older rows of worktree threads don't exist. A failed write of the title counts as a refused start.
- After a refusal the reserved worktree is taken back. If the daemon dies between the title and the worktree's start, the thread is listed as interrupted and the worktree ends `Failed`.
- What is left behind: findings 1, 2 and 3.

**3. Checks.**
- The task id is sound. The runner asks `may_start` and takes both fingerprints in one task, and a run that was held gets a new id at its next start.
- The limit of 56 holds in every order I could think of. A new automatic run is now refused when 32 runs wait, even if it would replace one of them. Its turn then gets no run, which is only logged. The contract doesn't rule this out.
- I found no verdict that is shown and isn't true.

**4. Waits.** Nothing unbounded is left under `Edit` or the hub. After `act`, the title's write can still delay an answer, as the handoff says.

**5. Home threads.**
- The stop is different: finding 2.
- The order on one connection is different too. A `Shutdown` sent right after a `ResumeThread`, without waiting, used to stop the new session. Now it gets `NotRunning` and the session goes on (reproduced). No contract sentence promises an order, and the app waits for the resume's answer, so this isn't a finding. The handoff should name it.

**6. Tests.** Apart from finding 6, the tests I checked prove what they are named after. The session and check tests of the library passed in six copies at once. None uses this machine's home or git configuration.

**7. Simpler.** With the store's incarnation in `resume` and one phase check in `reserve`, findings 2 and 3 need no new state. I saw no code that is no longer needed.

## What I ran

In the worktree, with Rust 1.99.1, `--locked --offline`:
- `cargo clippy -p atrium-daemon --all-targets -- -D warnings`: passed.
- `cargo test -p atrium-daemon --no-fail-fast`: **377 passed, 0 failed, 34 ignored**. The ignored ones are the stubs for streams, terminals and the adversarial suite.

In a copy under `target/review-copy/`, since deleted:
- Reproducers for all six findings, each of 1 to 4 also with the old behaviour as a control.
- 12 mutants of this round's fixes. 11 made a test fail; the other one is finding 6.

Only read: macOS, git 2.39, round 2's findings 1, 4 and 8, and the interplay with `worktrees::reserve`.

## Outside this stage

- **Stage A:** `crates/atrium-daemon/src/workspaces/config.rs:49-57` opens every folder above a main checkout for reading as well. With a folder above it that can't be listed, `RunChecks` itself was refused. It is the same cause as finding 4, and worth one shared fix.
- **Already on `dev`:** a Home resume that fails after `begin_incarnation` leaves that incarnation open. Nothing closes it before the next resume or start. Only read.
