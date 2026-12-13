# M2S1-03-checks — complete

Status: **complete**, 2026-12-13. CR-29 resolved the earlier supervision blocker. Requirements 1–10 are implemented. All 19 original runner stubs are implemented and unignored, with their names preserved. Public declarations, frozen fixtures, dependencies and contracts are unchanged. No commit, push or merge was made.

## Delivered

The earlier parser, SHA-256 utility and snapshot constructor remain intact. `src/runner.rs` now implements the runner behind the frozen `Runner` methods:

- Stored snapshots, selected checks in file order, prepare at result zero, prepare failure and fail-fast skipping, bounded error messages, and before/after fingerprints.
- `/bin/sh -c`, null stdin, one actual Unix pipe shared by stdout and stderr, inherited environment with `ATRIUM_*` removed, explicit root/worktree/shared-dir variables, and single-pass configuration environment expansion.
- Non-reaping exit observation and exit-code/signal reporting from `wait_exited`. Timeout and cancellation use `request_stop`, deadline-bounded `wait_group_exited` for at most `CHECK_KILL_GRACE` (or a shorter shutdown grace), then `terminate` with zero grace. Output continues draining during the group wait. Recorder intent/confirm/clear/unverified handling and shutdown are implemented. A drop guard calls `terminate_blocking` if the execution future disappears; its durable process row remains for recovery rather than claiming an uncompleted clear.
- Secure log creation, 0600 files with no-follow behavior, bounded first-1-MiB/last-7-MiB retention, byte/drop counts, live output callbacks, and nonfatal log failures.
- User-owned 0700 slot directories, canonical data-dir/workspace hashing, exact markers, rejection of symlinks, foreign ownership, unsafe writable directories and invalid markers, and slot resizing without deleting old folders.
- Awaited sink ordering, global pause after a failed `updated`, wake-driven retries of held runs, bounded FIFO queues, AfterTurn superseding (including reserved runs still awaiting their start gate), immediate queued cancellation, workspace concurrency, and isolation of two runners sharing a slots root.

The expanded tests caught and fixed cancellation being stuck behind a held run and queue capacity failing to count requests reserved for a start decision. Held decisions are remembered per run/slot until wake; another unblocked slot or worktree can still proceed.

## Promise and requirement tests

Integration tests are in `crates/atrium-checks/tests/m2s1_checks.rs`; private fault-injection tests are in `src/runner.rs::tests`.

| Requirement / promise | Tests |
|---|---|
| 1, §3.7 parser | `fixtures_valid_parse_as_expected`, `fixtures_invalid_report_expected_errors`, `parser_defaults_and_strict_tables`, `parser_bounds_errors_and_environment`, `parser_bounds_worktree_fields_and_notices` |
| 2, environment grammar | `req2_env_references_and_refused_keys` |
| 3, sink order and failed writes | `req3_run_sink_order`, `req3_cancel_during_prepare`, `req3_store_failure_mid_run_stops_and_holds` |
| 4, FIFO, superseding, queue cap | `req4_fifo_and_after_turn_supersede`, `req4_manual_runs_never_superseded`, `queue_capacity_and_queued_cancel`, `held_runs_need_wake_and_supersede_even_before_gate_runs`, `workspace_queues_have_independent_slots` |
| 5, prepare and selection | `req5_prepare_is_result_zero`, `selection_file_order_fail_fast_and_prepare_failure` |
| 6, shell/stdin/pipe/environment | `req6_check_process_environment`, `inherited_environment_is_filtered_in_an_isolated_process`; unit `environment_substitutions_do_not_expand_inserted_paths` |
| 7, timeout/exit/cancel | `req7_timeout_sigterm_then_sigkill` (observes the TERM trap and the five-second grace), `req3_cancel_during_prepare`, `timeout_allows_descendant_cleanup_after_shell_exit`, `cancel_allows_descendant_cleanup_after_shell_exit` (half-second cleanup, more than a pipe buffer of output, final output in log and live sink), `timeout_gives_sigterm_ignoring_descendant_full_grace`, `cancel_gives_sigterm_ignoring_descendant_full_grace` (full grace before kill, no live descendant), `closed_output_does_not_mean_exit_and_signals_are_reported`, `shutdown_stops_active_checks_and_finishes_queued_runs` |
| 8, fingerprints | `req8_changed_during_run_from_fingerprints` (equal, changed, before failure and after failure) |
| 10, runner isolation | `req10_two_runners_with_distinct_data_dirs` |
| S2, frozen execution and gate | `snapshot_and_sha256_are_exact`, `s2_run_executes_its_snapshot`, `s2_hold_and_reject`, `held_runs_need_wake_and_supersede_even_before_gate_runs` |
| S8, markers/ownership/symlinks/resize | `s8_marker_mismatch_is_rejected`, `s8_symlinked_or_foreign_slot_is_rejected`, `s8_resize_while_running`, `slot_modes_marker_symlinks_and_foreign_ownership`; unit `directory_validation_refuses_foreign_owner` |
| S13, process lifecycle/cleanup | `s13_check_processes_recorded_and_terminated`, `recorder_intent_confirm_and_spawn_failures`, `natural_leader_exit_kills_remaining_group_members`, `dropped_runtime_terminates_child_and_keeps_recovery_record`; unit `unverified_cleanup_retires_without_claiming_clear` |
| S15, bounded secure logs and disk errors | `s15_head_and_tail_kept_with_dropped_bytes`, `s15_log_files_0600_nofollow`, `s15_full_disk_sets_log_error`; unit `real_failed_log_write_sets_error_and_retains_counting` |

The foreign-owner integration branch uses actual `chown` only if the test process has authority; deterministic metadata validation covers refusal without that privilege. The unverified unit test injects a supervision error and verifies retirement without clear. The natural-leader-exit test also accepts host-reported unverified cleanup, verifying that the descendant is no longer running and the appropriate recorder callback was used.

## Verification

Rust **1.99.1**, Linux, offline, four build jobs, temporary target directory only:

- `cargo fmt -p atrium-checks` — passed.
- `env CARGO_TARGET_DIR=/tmp/atrium-m2s1-03-target-dir CARGO_BUILD_JOBS=4 cargo clippy --offline -p atrium-checks --all-targets -- -D warnings` — passed.
- `env CARGO_TARGET_DIR=/tmp/atrium-m2s1-03-target-dir CARGO_BUILD_JOBS=4 cargo test --offline -p atrium-checks` — **45 tests passed: 4 unit + 41 integration; 0 failed, 0 ignored; 0 doc tests**, on three full-suite runs, repeating all timing tests.
- `git diff --check` — passed.
- Process inspection after tests found no running task children. Recorder tests additionally verify leader disappearance before `clear`; the descendant cleanup test verifies no live descendant, and the runtime-drop test verifies cleanup when a future is abandoned.

No tests touch real home contents, credentials or user configuration. Environment inheritance is tested in a separate test process with a fake home. macOS was not run on this machine; `/dev/full` and runtime-drop process assertions have Linux-specific tests.

Continuation: updated only requirement 7's stop sequence and its four regression tests, plus this handoff. No additional implementation defects found. Changes are uncommitted as requested.

## Remaining work / integration boundary

No remaining implementation work or frozen-API blocker for this task. Trust decisions, durable enqueue, store recovery and S13 block transactions, agent access restrictions, output rendering, pruning and orphan-log sweeping remain their contractually assigned daemon/store/gate tasks. The runner records cleanup uncertainty through `ProcessRecorder::unverified` and never claims verified cleanup on that path.
