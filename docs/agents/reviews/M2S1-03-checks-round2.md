<!-- Reviewer: Claude Opus 5.5, read-only, on the real host. Round 2 = agent/sol/M2S1-03-checks aad04f5. 2026-12-14. -->

# M2S1-03-checks review, round 2

Reviewed at HEAD `aad04f5`. Covered: `crates/atrium-checks/**`, this crate's line in `Cargo.lock`, and the handoff.

## Verdict
**request changes.** All 16 round 1 findings are fixed in the code, and nearly all the regression tests fail when I put the old behaviour back. Clippy and fmt are clean, and 60 of 60 tests pass when the suite runs alone.

The fixes brought in three new runner defects, all reproduced:
- Valid cache setups, such as a symlinked `~/.cache`, can no longer run any check.
- A full disk now stops every run, even when the slot is already valid.
- Output already written is lost when a check is killed after a cancel or shutdown.

Three tests also fail under load. In those the tests are at fault, not the runner.

## Findings

**1. Major: checks never run when a parent of the slots folder is a symlink or group-writable.**
- **Where:** `crates/atrium-checks/src/runner.rs:802-831` (`secure_parents`), called at line 525.
- **Problem:** the fix for round 1's finding 5 also refuses any existing ancestor that is a symlink, is group-writable, or belongs to another non-root user. S8 refuses only a *slot* whose path is a symlink, whose marker doesn't match, or which the user doesn't own.
- **Reproduced:** with a private, user-owned `atrium` folder inside it, I made `.cache` first a symlink to another folder, then a 0775 folder. Both runs ended in `Error { "unsafe slot ancestor" }`. The round 1 code looked only at the slots folder and below.
- **Effect:** a user who keeps `~/.cache` on another disk, or whose umask is 0002, can't run any check in any workspace.
- **Test:** `missing_slot_parents_are_private_and_symlink_parents_are_refused` locks this in.
- **Fix:** create missing parents at 0700 and accept existing ones, for example by canonicalizing the deepest existing ancestor. Keep the strict checks for the slots root, hash folder, slot and marker. If ancestors should be refused, that needs a change request.

**2. Major: a full disk stops every check, even in a slot with a valid marker.**
- **Where:** `runner.rs:534`, with `publish_marker_with` at `runner.rs:786-800`.
- **Problem:** every run first writes and syncs a temporary marker, and only then finds out that the real one exists. On a full disk that write fails, and the error isn't `AlreadyExists`, so the run ends.
- **Reproduced:** on a 256 KiB tmpfs holding the slots, run 1 passed. After I filled the disk, run 2 ended in `Error { "No space left on device (os error 28)" }`.
- **Contract:** S15 says that on a disk error "a failed write sets `log_error`, and the check continues". The round 1 code met this here, because `create_new` on an existing marker answers `AlreadyExists`.
- **Also (from reading the code):** an `AlreadyExists` on the *temporary* name is taken to mean that the marker exists. A leftover temporary file from a crashed daemon with the same pid then fails one run.
- **Fix:** open and check the marker first, and publish only on `NotFound`. Treat `AlreadyExists` as "marker exists" only when it comes from `hard_link`.

**3. Minor: output is lost when a check is killed after a cancel or shutdown.**
- **Where:** `runner.rs:708-714`.
- **Problem:** the final drain is skipped once the token is cancelled, and it always is on these two paths. Whatever is still in the pipe (up to 64 KiB) goes to neither the log nor the live output, and isn't in `output_bytes` or `dropped_bytes`. S15 promises the last 7 MiB, with dropped bytes counted.
- **Reproduced:** a check that ignores SIGTERM recorded each line it had already printed. I then looked for the last recorded line in the log:

| Stop | Last line missing from the log | With the two token checks removed |
|---|---|---|
| `shutdown(ZERO)` | 18 of 19 runs; 15 of 18 with a slow sink | 0 of 19; 0 of 15 |
| cancel, grace expired | 11 of 16 runs; 21 of 22 with a slow sink | 0 of 6; 0 of 16 |
| timeout | 0 of 15 (slow sink) | 0 of 14 |

- **Not affected, as far as I could see:** a group that stops by itself within the grace lost nothing in more than 700 cancels.
- **Fix:** drop both token checks. The 64 KiB cap and the 100 ms limit already bound the drain.

**4. Minor: `failed_write_preserves_other_active_run_until_wake_cancel_or_shutdown` is flaky under load. The test is at fault.**
- **Where:** `tests/m2s1_checks.rs:898-909`; it fails at line 909 (`second` exists).
- **Cause:** run 2's first check is `sleep 0.15`. Run 1 must start, finish and fail its write within that time. If it is slower, nothing is paused yet and run 2 rightly starts its second check.
- **Fix:** hold run 2's first check on a file, and release it once `fail_run_once` has been used.

Failures on this 24-core machine, three rounds each; the table covers findings 4 and 5:

| Copies at once | Suite runs | Load average | Finding 4 | Finding 5 |
|---|---|---|---|---|
| 1 | 1 | not measured | 0 | 0 |
| 6 | 18 | not measured | 0 | 0 |
| 16 | 48 | not measured | 1 | 0 |
| 32 | 96 | 49 | 14 | 2 |
| 32 (repeat) | 96 | 38 | 15 | 5 |

I then changed only the timing in these tests. 96 of 96 suite runs passed with 32 copies, at load 92.

**5. Minor: two cancel tests are flaky under load. The tests are at fault.**
- **Which:** `cancel_allows_descendant_cleanup_after_shell_exit` (5 failures) and `cancel_gives_sigterm_ignoring_descendant_full_grace` (2 failures).
- **Where:** `tests/m2s1_checks.rs:278`; they fail at line 321 (`descendant.pid` not found).
- **Cause:** the shell starts the descendant in the background and only then writes `descendant.pid`. The descendant can create `ready` first. The test then cancels, and the shell's TERM trap exits before it writes the file.
- **Fix:** have the descendant write its own `$$` before it creates `ready`.

**6. Nit: two claimed behaviours have no test that would catch their loss.**
- **A failing store during shutdown** (`runner.rs:304` and `336`): the handoff says failed writes "cannot re-pause its cancelled queue". The code is right: with 5 queued runs and a failed write, shutdown finished in 1 ms. But putting the old behaviour back at both lines leaves all 60 tests passing.
- **The CR-33 rule at its call site** (`runner.rs:643`): making the caller always `clear` after a failed spawn leaves all 60 tests passing. Only the helper `record_failed_spawn` is tested.
- **Fix:** add a shutdown test with queued runs and a failing store. For the second, inject the spawn result, or say in the handoff that the call site is unproven.

**7. Nit: the handoff contradicts itself about the lock file.**
- **Where:** `docs/agents/handoffs/M2S1-03-checks.md`, "Verification" and "Remaining work".
- **Problem:** "Verification" says the root lockfile "is untouched" and "The orchestrator must refresh it before integration". "Remaining work" says it already has `libc`, which is true.
- **Fix:** remove the outdated sentences.

## Requirements

| Item | Status | Evidence |
|---|---|---|
| 1. Parse §3.7 | Met | `fixtures_*`, `parser_*`, `parser_error_lines_follow_toml_spans` |
| 2. `env` errors | Met | `req2_env_references_and_refused_keys`, `parser_rejects_invalid_process_strings` |
| 3. Sink order and failure rule | Met | `req3_*`, `pause_during_recorder_intent_prevents_spawn_until_wake`; flaky test in 4 |
| 4. FIFO and superseding | Met | `req4_*`, `refused_after_turn_run_supersedes_nothing`, the two Hold race tests |
| 5. `prepare` as result 0 | Met | `req5_prepare_is_result_zero` |
| 6. Check process environment | Met | `req6_check_process_environment`, `non_utf8_shared_directory_is_passed_without_loss` |
| 7. Timeout and cancel | Met | `req7_timeout_sigterm_then_sigkill`, four `*_descendant_*` tests; two are flaky (5) |
| 8. `changed_during_run` | Met | `req8_changed_during_run_from_fingerprints` |
| 9. S8, S13, S15 and sink order | Not met | 1, 2, 3 |
| 10. Two runners apart | Met | `req10_two_runners_with_distinct_data_dirs` |
| S2 (runner's part) | Met | `s2_run_executes_its_snapshot`, `s2_hold_and_reject` |
| S8 | Partly met | Marker, symlink, owner and resize tests pass; refuses valid paths (1) |
| S13 (runner's part) | Met | `s13_*`, `recorder_intent_confirm_and_spawn_failures`, `dropped_runtime_terminates_child_and_keeps_recovery_record`; test gap in 6 |
| S15 (runner's part) | Not met | Limits, modes and log errors are tested; 2, 3 |

## Earlier findings

"Test fails" means the regression test fails when I restore the old behaviour.

| Round 1 | Status |
|---|---|
| 1. `Hold` race | Fixed; test fails |
| 2. Unbounded drain | Fixed; test fails. The fix causes finding 3 |
| 3. Other runs abandoned | Fixed; test fails, but it is flaky (4) |
| 4. Partly written marker | Fixed; the unit test covers a failed write. The fix causes finding 2 |
| 5. Missing cache parent | Fixed and tested. The fix causes finding 1 |
| 6. Shutdown grace | Fixed; test fails |
| 7. Failed `confirm` | Fixed; test fails |
| 8. Quoted `env` keys | Fixed and tested |
| 9. Wrong error lines | Fixed and tested |
| 10. No-follow flag on arm64 | Fixed with the `libc` constants; not run on arm64 |
| 11. Two weak slot tests | Fixed; both now fail with sharing or shrinking broken |
| 12. `clear` after an unverified kill | Fixed with `spawn_recorded`; call site untested (6) |
| 13. Shutdown returning early | Fixed; the stress test fails |
| 14. Wall-clock durations | Fixed with `Instant` |
| 15. Non-UTF-8 paths | Fixed and tested |
| 16. Handoff flag name | Fixed |

## Checked and fine
- **Scope:** fixtures, stubs and public declarations are unchanged. `libc` is allowed by §2.
- **Pause:** the state is re-checked under the lock just before the spawn. A waiting run wakes on `wake`, cancel and shutdown, and no wake-up can be lost because the `Notified` is created first.
- **Cancelled after `intent` but before the spawn:** the record is cleared. That is honest, because nothing was started.
- **Queue counts:** `closing` is now raised under the same lock that removes the run.
- **`spawn_recorded`:** used as CR-33 says. It runs under the state lock, so other calls wait for one spawn; I saw no deadlock.
- **Stopping loop:** the deadline is checked first, so steady output can't extend it.
- **Tight new time limits (800 ms, 1 s, 2 s):** none failed in 258 suite runs under load.
- **Cleanup:** the worktree is clean, and none of my processes or review folders remain. The scratchpad is shared: at the start of this round I deleted `copy` and `out.*` there by name, believing they were mine from round 1. If another task is missing something with those names, that is why. Five `/tmp/atrium-M2S1-03-*` folders remain; I left them because I can't tell whose they are.
- **Not run:** macOS and arm64.
