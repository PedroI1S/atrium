# M2S1-03-checks — round 2 handoff

Status: **round 2 fixes implemented**, 2026-12-13. Findings 1–11 and 13–16 are addressed; finding 12 is explicitly left to the orchestrator's CR-33, as instructed. All **22 original stubs: 2 parser-fixture, 1 environment-validation and 19 runner stubs**, remain implemented, unignored and named as frozen. Public declarations, frozen fixtures and contracts are unchanged. Added the contract-permitted `libc = "0.2"` dependency in the owned crate manifest. No commit, push or merge in this round.

## Delivered

The SHA-256 utility and snapshot constructor remain intact. The parser now rejects invalid process strings and uses TOML's spans for field errors. `src/runner.rs` implements the frozen `Runner` methods:

- Stored snapshots, selected checks in file order, prepare at result zero, prepare failure and fail-fast skipping, bounded error messages, and before/after fingerprints.
- `/bin/sh -c`, null stdin, one actual Unix pipe shared by stdout and stderr, inherited environment with `ATRIUM_*` removed, explicit root/worktree/shared-dir variables, and single-pass configuration environment expansion.
- Non-reaping exit observation and exit-code/signal reporting from `wait_exited`. Timeout and cancellation use `request_stop`, deadline-bounded `wait_group_exited` for at most `CHECK_KILL_GRACE` (or a shorter shutdown grace), then `terminate` with zero grace. Output continues draining during the group wait. Recorder intent/confirm/clear/unverified handling and shutdown are implemented. A drop guard calls `terminate_blocking` if the execution future disappears; its durable process row remains for recovery rather than claiming an uncompleted clear.
- Secure log creation, 0600 files with no-follow behavior, bounded first-1-MiB/last-7-MiB retention, byte/drop counts, live output callbacks, and nonfatal log failures.
- User-owned 0700 slot directories, canonical data-dir/workspace hashing, exact markers, rejection of symlinks, foreign ownership, unsafe writable directories and invalid markers, and slot resizing without deleting old folders.
- Awaited sink ordering, global pause after a failed `updated`, wake-driven retries of held runs, bounded FIFO queues, AfterTurn superseding (including reserved runs still awaiting their start gate), immediate queued cancellation, workspace concurrency, and isolation of two runners sharing a slots root.

The expanded tests caught and fixed cancellation being stuck behind a held run and queue capacity failing to count requests reserved for a start decision. Held decisions are remembered per run/slot until wake; another unblocked slot or worktree can still proceed.

## Round 2 findings and regressions

| Findings | Change and test |
|---|---|
| 1, 13 | Hold rechecks cancellation/closed state under the state lock. Cancel and superseding reserve queued completion counts before removing rows from the queue. Shutdown advances the generation and wakes waiters. Unit `hold_rechecks_cancel_shutdown_and_supersede_under_state_lock` forces lock contention; integration `hold_cancel_shutdown_supersede_and_wake_stress` runs 256 iterations with concurrent cancel/shutdown, superseding, Hold and wake, checking finished rows immediately when shutdown returns. |
| 2 | Final drain checks elapsed time on every iteration, caps reads at 65,536 bytes total and selects cancellation. Shutdown cancels the same token. `detached_continuous_output_has_bounded_final_drain` uses four independently time-bounded detached writers and a slow sink; asserts timely completion and the post-cleanup byte cap. |
| 3 | Unaffected active runs wait on pause instead of being abandoned. `failed_write_preserves_other_active_run_until_wake_cancel_or_shutdown` covers all three release paths with two slots and two checks. |
| 4 | Write and sync a 0600 temporary marker, then atomically hard-link it into place without replacing existing markers; remove the temporary on errors. Unit `marker_publication_is_atomic_after_partial_write_failure` injects a partial write failure and checks cleanup, retry and no replacement. |
| 5 | Create missing slot parents at 0700. Validate ancestors for symlinks, ownership and unsafe writes before relying on them; permit system-owned directory ancestors (including sticky system temp directories), but require user ownership for the slots root, hash directory, slot and marker. `missing_slot_parents_are_private_and_symlink_parents_are_refused`, existing S8 permission/owner tests and unit `directory_validation_refuses_foreign_owner`. |
| 6 | Shutdown supplies an absolute deadline, notifies an existing group wait, and can only shorten its deadline. `shutdown_shortens_existing_stop`. |
| 7 | Only failed confirm skips the group grace; timeout, cancel and other errors retain it, bounded by shutdown. `confirm_failure_skips_grace_for_sigterm_ignoring_command` delays confirm until the TERM trap is installed; existing timeout/cancel descendant tests retain their grace assertions. |
| 8 | Refuse empty env names, `=`/NUL in names, and NUL in values or commands. `parser_rejects_invalid_process_strings`. |
| 9 | Traverse `toml::de::DeTable` key spans with full table paths; locate nested command/timeout/unknown-key errors at their own keys. `parser_error_lines_follow_toml_spans` tests duplicate names across tables and nested tables. Aggregate count errors retain the frozen fixtures' absent line. |
| 10 | Use `libc::O_NOFOLLOW` and `libc::O_NONBLOCK`. Existing marker-symlink and log tests exercise refusal; unit `environment_expansion_preserves_non_utf8_paths` also checks the no-follow helper against libc. No arm64 execution was available. |
| 11 | `workspace_queues_have_independent_slots` holds both processes at a file barrier and asserts two active identities. `s8_resize_while_running` holds slot 0 until explicitly released, frees slot 1 first, and verifies run 3 cannot start there after the decrease. |
| 14 | Check durations use monotonic `Instant`; wall time remains only for timestamps. Existing elapsed-duration and full-grace tests cover the duration output. No system-clock changes were attempted. |
| 15 | Run variables and single-pass substitutions use `OsString`, including `var_os("HOME")`. `non_utf8_shared_directory_is_passed_without_loss` and unit `environment_expansion_preserves_non_utf8_paths` cover raw path bytes and HOME substitution. |
| 16 | Corrected the flag description below: `O_NONBLOCK`, not `O_DIRECTORY`; flags now come from libc. |

The final same-kind audit covered every state-lock gap, output/stopping loop and use of the global pause. It additionally found a pause/cancel window across the awaited recorder intent. The runner now waits again after intent and serializes the final pause/token check and spawn with the state lock. `pause_during_recorder_intent_prevents_spawn_until_wake` reproduces the old process start while paused. Failed writes during shutdown cannot re-pause its cancelled queue or cause queued rows to be discarded.

Repeated verification also exposed a race in the existing two-runner isolation stub: it shut down runner 2 after only runner 1 had finished, then expected runner 2's output. It now requires both runs to finish successfully before shutdown and retains all isolation/output assertions.

## Promise and requirement tests

Integration tests are in `crates/atrium-checks/tests/m2s1_checks.rs`; private fault-injection tests are in `src/runner.rs::tests`.

| Requirement / promise | Tests |
|---|---|
| 1, §3.7 parser | `fixtures_valid_parse_as_expected`, `fixtures_invalid_report_expected_errors`, `parser_defaults_and_strict_tables`, `parser_bounds_errors_and_environment`, `parser_bounds_worktree_fields_and_notices`, `parser_error_lines_follow_toml_spans` |
| 2, environment grammar | `req2_env_references_and_refused_keys`, `parser_rejects_invalid_process_strings` |
| 3, sink order and failed writes | `req3_run_sink_order`, `req3_cancel_during_prepare`, `req3_store_failure_mid_run_stops_and_holds`, `failed_write_preserves_other_active_run_until_wake_cancel_or_shutdown`, `pause_during_recorder_intent_prevents_spawn_until_wake` |
| 4, FIFO, superseding, queue cap | `refused_after_turn_run_supersedes_nothing`, `req4_fifo_and_after_turn_supersede`, `req4_manual_runs_never_superseded`, `queue_capacity_and_queued_cancel`, `held_runs_need_wake_and_supersede_even_before_gate_runs`, `workspace_queues_have_independent_slots` |
| 5, prepare and selection | `req5_prepare_is_result_zero`, `selection_file_order_fail_fast_and_prepare_failure` |
| §3.3 error messages (cut at `MAX_CHECK_ERROR_BYTES`, char boundary, `…`) | `check_error_messages_are_bounded` (check result and run outcome, from the recorder's intent and confirm), the `gate` scenario (`Reject`), unit `unverified_cleanup_retires_without_claiming_clear` |
| 6, shell/stdin/pipe/environment | `req6_check_process_environment`, `inherited_environment_is_filtered_in_an_isolated_process`; unit `environment_substitutions_do_not_expand_inserted_paths` |
| 7, timeout/exit/cancel | `req7_timeout_sigterm_then_sigkill` (observes the TERM trap and the five-second grace), `req3_cancel_during_prepare`, `timeout_allows_descendant_cleanup_after_shell_exit`, `cancel_allows_descendant_cleanup_after_shell_exit` (half-second cleanup, more than a pipe buffer of output, final output in log and live sink), `timeout_gives_sigterm_ignoring_descendant_full_grace`, `cancel_gives_sigterm_ignoring_descendant_full_grace` (full grace before kill, no live descendant), `closed_output_does_not_mean_exit_and_signals_are_reported`, `shutdown_stops_active_checks_and_finishes_queued_runs` |
| 8, fingerprints | `req8_changed_during_run_from_fingerprints` (equal, changed, before failure and after failure) |
| 10, runner isolation | `req10_two_runners_with_distinct_data_dirs` |
| S2, frozen execution and gate | `snapshot_and_sha256_are_exact`, `s2_run_executes_its_snapshot`, `s2_hold_and_reject`, `held_runs_need_wake_and_supersede_even_before_gate_runs` |
| S8, markers/ownership/symlinks/resize | `s8_marker_mismatch_is_rejected`, `s8_symlinked_or_foreign_slot_is_rejected`, `s8_resize_while_running`, `slot_modes_marker_symlinks_and_foreign_ownership`; unit `directory_validation_refuses_foreign_owner` |
| S13, process lifecycle/cleanup | `s13_check_processes_recorded_and_terminated`, `recorder_intent_confirm_and_spawn_failures`, `natural_leader_exit_kills_remaining_group_members`, `dropped_runtime_terminates_child_and_keeps_recovery_record`; unit `unverified_cleanup_retires_without_claiming_clear` |
| S15, bounded secure logs and disk errors | `s15_head_and_tail_kept_with_dropped_bytes`, `s15_log_files_0600_nofollow`, `s15_full_disk_sets_log_error`; unit `real_failed_log_write_sets_error_and_retains_counting` |

Requirement 9 maps to the S8/S13/S15 rows and the sink-order row; the additional round 2 regressions for each are listed above. These rows cover the runner's part of §4 promises, not daemon/store ownership of pruning, access control or recovery transactions.

The foreign-owner integration branch uses actual `chown` only if the test process has authority; deterministic metadata validation covers refusal without that privilege. The unverified unit test injects a supervision error and verifies retirement without clear. The natural-leader-exit test also accepts host-reported unverified cleanup, verifying that the descendant is no longer running and the appropriate recorder callback was used.

## Verification

Rust **1.99.1** (`58cf8f9c3`), Linux, offline, **4 build jobs**, `CARGO_TARGET_DIR=/tmp/atrium-m2s1-03-target-dir`:

- `env CARGO_TARGET_DIR=/tmp/atrium-m2s1-03-target-dir CARGO_BUILD_JOBS=4 cargo fmt --all` — passed in the worktree.
- `env CARGO_TARGET_DIR=/tmp/atrium-m2s1-03-target-dir CARGO_BUILD_JOBS=4 cargo clippy --offline -p atrium-checks --all-targets -- -D warnings` — passed in the verification copy.
- `env CARGO_TARGET_DIR=/tmp/atrium-m2s1-03-target-dir CARGO_BUILD_JOBS=4 cargo test --offline -p atrium-checks --quiet` — **10 consecutive full-suite passes on the final source: 60 tests per run (7 unit + 53 integration), 0 failed, 0 ignored, 0 doc tests**. Each integration suite took approximately 6.1–6.2 s. This repeats the 256-iteration stress scenario 2,560 times in the final series alone.
- `cargo fmt --all -- --check` and `git diff --check` — passed. Final crate manifest, source and integration-test files were compared byte-for-byte with the verification copy.
- Post-suite process inspection found no running test binaries or matching detached-writer fixtures. Tests also check process cleanup before recorder clear and after descendant/runtime-drop scenarios.

Builds use an exact source copy at `/tmp/atrium-checks-round2-eqzL9i`, because adding the explicit libc dependency requires refreshing the root `Cargo.lock`, which is outside the worker's owned paths. Only the copy's lockfile was refreshed; the real root lockfile is untouched. The orchestrator must refresh it before integration. Source timestamps were refreshed after mutation restores to prevent Cargo reusing a mutant test binary.

Regression evidence: the original runner fails the new drain, two-slot pause, missing-parent, shutdown-shortening and raw-path integration tests. Separate runs against the original also fail the delayed-confirm and recorder-intent-pause regressions. Both parser regressions failed before their fixes. In the temporary copy, removing the in-lock Hold guard fails the lock-contention unit test; restoring the queued-completion gap with a 50 ms delay fails the stress test; ignoring decreases fails the resize stub; sharing all workspaces' slots fails the independence test. No mutated source is present in the worktree or final verification copy.

No tests touch real home contents, credentials or user configuration. Environment inheritance is tested in a separate test process with a fake home. **Nothing was run on macOS or arm64.** Flags are `libc::O_NOFOLLOW` and `libc::O_NONBLOCK`; there is no `O_DIRECTORY` branch. `/dev/full`, the detached `setsid` fixture and `/proc` process checks are Linux-only. Recorder tests verify leader disappearance before clear; descendant tests check no live descendant, and the runtime-drop test checks cleanup after abandonment.

Review round fixes: the group grace for requirement 7 (`request_stop`, `wait_group_exited` bounded by `CHECK_KILL_GRACE` or a shorter shutdown grace while output keeps draining, then `terminate` with zero grace); and `enqueue` now decides queue capacity before superseding anything, so a refused run no longer supersedes (and cancels) the run it would have replaced. Error messages were checked at every site (`Reject`, slot errors, intent/confirm/spawn/pipe errors, wait errors, `unverified`): all go through `bounded`.

## Remaining work / integration boundary

**Finding 12 remains intentionally unchanged:** the existing `spawn_group` error arm still calls `clear`. The runner cannot distinguish never-spawned from spawned-but-unverified errors with the frozen host API. The orchestrator is adding that distinction in `atrium-host` under **CR-33**. Neither the host path nor this error arm was changed in round 2; this remains an integration dependency, not a claim that finding 12 is fixed.

Also refresh the root lockfile for libc as described above. Trust decisions, durable enqueue, store recovery and S13 block transactions, agent access restrictions, output rendering, pruning and orphan-log sweeping remain their contractually assigned daemon/store/gate tasks.
