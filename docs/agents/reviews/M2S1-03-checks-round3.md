<!-- Reviewer: Claude Opus 5.5, read-only, on the real host. Round 3 = agent/sol/M2S1-03-checks 22954a1. 2026-12-14. -->

# M2S1-03-checks review, round 3

Reviewed at HEAD `22954a1`. Covered: `crates/atrium-checks/**` and the handoff.

## Verdict
**request changes**, for one Minor finding in a test. I found no defect in the runner.

All 7 round 2 findings are fixed, and my probes no longer reproduce any of them. The suite passes 66 of 66 tests with 0 ignored, clippy and fmt are clean, and nothing failed under load. However, this round's removal of sleeps disarmed the test for the round 1 `Hold` race. With that Major defect put back, all 66 tests pass.

## Findings

**1. Minor: the `Hold` race test no longer catches the race it was written for.**
- **Where:** `crates/atrium-checks/src/runner.rs:1412`, test `hold_rechecks_cancel_shutdown_and_supersede_under_state_lock`, at lines 1453-1454.
- **Problem:** this round removed the 25 ms sleep between the barrier and `cancel()`. The barrier shows only that `may_start` is about to return. The test now cancels at once, usually before `execute` has looked at the token, so the old defect takes its harmless path. The comment "Hold has returned, but execute cannot reacquire state" is no longer guaranteed.
- **Reproduced:** I put the round 1 defect back: the token is checked before the lock and not again under it. That defect lost cancels and could hang `shutdown` forever.

| With the round 1 defect put back | Tests that failed |
|---|---|
| Full suite | none, 5 runs out of 5 |
| This unit test alone | 1 run of 20 |
| This unit test, with the 25 ms sleep back | 20 runs of 20 |
| `hold_cancel_shutdown_supersede_and_wake_stress` alone | 0 runs of 5 |

- **Handoff:** it says the test "retains its state-lock/barrier ordering without a sleep", and lists the Hold tests as proof. The ordering that mattered is gone.
- **Fix:** restore the sleep. It can't make correct code fail, because the main thread holds the state lock throughout. For a version without a sleep, add a test-only hook in `execute` just before it takes the lock on the Hold path, and cancel only once that hook is reached. Then correct the handoff.

## Requirements

| Item | Status | Evidence |
|---|---|---|
| 1. Parse §3.7 | Met | `fixtures_*`, `parser_*` |
| 2. `env` errors | Met | `req2_env_references_and_refused_keys`, `parser_rejects_invalid_process_strings` |
| 3. Sink order and failure rule | Met | `req3_*`, `failed_write_preserves_other_active_run_until_wake_cancel_or_shutdown`, `shutdown_failed_store_does_not_repause_queued_runs` |
| 4. FIFO and superseding | Met | `req4_*`, `refused_after_turn_run_supersedes_nothing`; the Hold race is right in the code but unproven (1) |
| 5. `prepare` as result 0 | Met | `req5_prepare_is_result_zero` |
| 6. Check process environment | Met | `req6_check_process_environment`, `inherited_environment_is_filtered_in_an_isolated_process` |
| 7. Timeout and cancel | Met | `req7_timeout_sigterm_then_sigkill`, four `*_descendant_*` tests |
| 8. `changed_during_run` | Met | `req8_changed_during_run_from_fingerprints` |
| 9. S8, S13, S15 and sink order | Met | The rows below |
| 10. Two runners apart | Met | `req10_two_runners_with_distinct_data_dirs` |
| S2 (runner's part) | Met | `s2_run_executes_its_snapshot`, `s2_hold_and_reject` |
| S8 | Met | `s8_*`, `missing_slot_parents_are_private_and_existing_parents_are_accepted`, the marker unit tests |
| S13 (runner's part) | Met | `s13_*`, `failed_spawn_call_site_preserves_unverified_record`, `dropped_runtime_terminates_child_and_keeps_recovery_record` |
| S15 (runner's part) | Met | `s15_*`, `cancelled_final_drain_keeps_buffered_bytes_and_counts`, `detached_continuous_output_has_bounded_final_drain` |

## Earlier findings

"Test fails" means the regression test fails when I restore the old behaviour.

| Round 2 | Status |
|---|---|
| 1. Parents of the slots folder refused | Fixed. A symlinked and a 0775 cache now pass; test fails |
| 2. Full disk stops a valid slot | Fixed. Confirmed on a full tmpfs; test fails |
| 3. Output lost after cancel or shutdown | Fixed; test fails |
| 4. Flaky two-slot test | Fixed; no failure under load |
| 5. Flaky cancel tests | Fixed; no failure under load |
| 6. Two untested behaviours | Fixed; both new tests fail |
| 7. Handoff lock file text | Fixed |

The 16 round 1 findings are still fixed in the code. This round I put back the old behaviour for seven of them (1, 2, 6, 7, 11's shrinking half, 12 and 13). The tests caught all except finding 1.

## Checked and fine
- **`ensure_marker`'s loop:** it repeats only when the marker is absent and publishing succeeded, or another marker was published first. Any other error ends it. On a full disk a new slot is refused, and works once space is freed. A temporary name collision moves on to the next name.
- **`secure_parents`:** these probes behaved as expected:
  - Accepted: a path containing `..`, and several missing levels.
  - Refused: a dangling cache symlink, a symlinked slots root, and a 0775 slots root.
- **Last output line:** none was missing in 93 stopped runs across `shutdown(ZERO)`, cancel and timeout, with fast and slow sinks.
- **The drain is still bounded:** I ran four detached writers in 12 combinations of writer, sink speed and kind of stop.
  - It never passed 65,536 bytes after cleanup.
  - Cancel and shutdown finished within 60 ms.
  - Timeouts ended within 56 ms of their limit.
- **Spawn hook:** it exists only under `#[cfg(test)]`. Production still calls `spawn_recorded` directly, under the state lock.
- **Load:** the integration and unit binaries each passed every run:

| Load | Runs per binary | Load average | Failures |
|---|---|---|---|
| 32 copies, 4 rounds | 128 | 60 to 83 | 0 |
| 32 copies plus 72 busy loops, 3 rounds | 96 | 29 to 72 | 0 |

- **Other tests that lost a sleep:** ignoring slot decreases, scheduling while paused, and spawning while paused are all still caught.
- **Scope:** only this crate and its handoff changed for this task. Declarations, fixtures and the lock file are untouched.
- **Not run:** macOS and arm64.
- **Cleanup:** my scratch folder and processes are gone and the worktree is clean. The build cache at `/home/rodrigo/.t-review-checks-target` is still there.
