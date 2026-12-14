# M2S1-03-checks — current handoff

State: round 3 rework implemented, 2026-12-14. All seven round 2 findings are addressed. All 22 original stubs remain implemented, unignored and named as frozen. Public declarations, fixtures, contracts, dependencies and the root lockfile are unchanged this round. The lockfile already lists this crate's `libc` dependency. No commit, merge or push was made; no change request was needed.

The crate implements parsing, immutable execution snapshots, FIFO workspace queues, AfterTurn superseding, prepare/selection/fail-fast, sink ordering and pause/wake, isolated slots, supervised shell processes, timeout/cancel/shutdown, fingerprints and bounded secure logs.

## Review findings

Integration tests below are in `crates/atrium-checks/tests/m2s1_checks.rs`; private tests are in `src/runner.rs::tests`.

| Finding | Fix and regression |
|---|---|
| 1 — ancestors | Resolve the deepest existing parent and use that resolved path below it. Existing parents retain their symlinks, modes and owners; missing parents are created 0700. Strict validation remains at the slots root, hash directory, slot and marker. `missing_slot_parents_are_private_and_existing_parents_are_accepted` covers missing parents, a symlink, a 0775 parent and a foreign-owned parent when `chown` is permitted. It failed on the original validator. |
| 2 — marker/full disk | Read and validate existing markers before writing. Publish absent markers by writing/syncing a private temporary and atomically hard-linking it. Retry temporary-name collisions; only the link's `AlreadyExists` denotes another published marker. Clean up our temporary when possible, without turning successful publication into failure if cleanup fails. Private `existing_marker_needs_no_write_even_on_full_disk` rejects every publication attempt for a valid marker. Private `leftover_marker_temporary_is_retried` injects an exact collision and checks that a write's `AlreadyExists` is not misclassified. The existing partial-write atomicity test still passes. |
| 3 — stopped output | Cancel, shutdown and timeout share the final drain, capped at 65,536 bytes and 100 ms. Private `cancelled_final_drain_keeps_buffered_bytes_and_counts` uses a child/file handshake to leave 4,096 bytes buffered behind the first callback. It checks all three stop states, 4,101 bytes in live output/log/`output_bytes`, and zero dropped bytes. Cancel/shutdown use an expired stopping deadline; timeout uses its actual one-second timer. Restoring the cancellation guard fails it. The detached-writer test retains byte/time-bound assertions. |
| 4 — two-slot test | `failed_write_preserves_other_active_run_until_wake_cancel_or_shutdown` holds the other run on a release file until the failing callback is consumed, waits for its first result, then checks wake/cancel/shutdown. Release no longer depends on elapsed time. |
| 5 — descendant tests | The descendant writes its own PID before `ready`; both cancellation tests wait for readiness and retain cleanup/full-grace/liveness assertions. |
| 6 — missing coverage | `shutdown_failed_store_does_not_repause_queued_runs` queues five held runs, fails closing writes and requires shutdown to finish without spawning. Private `failed_spawn_call_site_preserves_unverified_record` injects both failed-spawn dispositions through the actual call site's private test-only hook and checks cleanup, recorder callbacks and absence of command side effects. Both fail when the reviewed defective behavior is restored. Public declarations are unchanged. |
| 7 — handoff | This replaces the old document. Its lockfile statement agrees with the checked-in lockfile; no refresh is outstanding. Verified by document/diff inspection, not a runtime test. |

The same-pattern audit covered every Rust test. Gate waits now observe captured decisions; fingerprint holds observe entry; delayed confirm observes child readiness; shortening an existing stop observes its TERM trap; FIFO/superseding holds the first child on a release file. Detached fixture cleanup observes recorded process exits. Remaining sleeps are event polling, deliberate slow-output injection, actual timeout/duration/grace stimuli, or child loops waiting on events. Negative observations at pause/slot barriers retain affirmative completion/slot assertions after release.

## Requirements and promise tests

| Requirement / promise | Tests |
|---|---|
| 1 — §3.7 parser | `fixtures_valid_parse_as_expected`, `fixtures_invalid_report_expected_errors`, `parser_defaults_and_strict_tables`, `parser_bounds_errors_and_environment`, `parser_bounds_worktree_fields_and_notices`, `parser_error_lines_follow_toml_spans` |
| 2 — environment grammar | `req2_env_references_and_refused_keys`, `parser_rejects_invalid_process_strings` |
| 3 — sink order/failure | `req3_run_sink_order`, `req3_cancel_during_prepare`, `req3_store_failure_mid_run_stops_and_holds`, two-slot pause, recorder-intent pause and failed-store shutdown tests above |
| 4 — FIFO/superseding/bounds | `req4_fifo_and_after_turn_supersede`, `req4_manual_runs_never_superseded`, `refused_after_turn_run_supersedes_nothing`, `queue_capacity_and_queued_cancel`, `held_runs_need_wake_and_supersede_even_before_gate_runs`, `workspace_queues_have_independent_slots`, `hold_cancel_shutdown_supersede_and_wake_stress`; private `hold_rechecks_cancel_shutdown_and_supersede_under_state_lock` |
| 5 — prepare/selection | `req5_prepare_is_result_zero`, `selection_file_order_fail_fast_and_prepare_failure` |
| 6 — process environment | `req6_check_process_environment`, `inherited_environment_is_filtered_in_an_isolated_process`, `non_utf8_shared_directory_is_passed_without_loss`; private `environment_substitutions_do_not_expand_inserted_paths`, `environment_expansion_preserves_non_utf8_paths` |
| 7 — stopping/exit status | `req7_timeout_sigterm_then_sigkill`, `req3_cancel_during_prepare`, `timeout_allows_descendant_cleanup_after_shell_exit`, `cancel_allows_descendant_cleanup_after_shell_exit`, `timeout_gives_sigterm_ignoring_descendant_full_grace`, `cancel_gives_sigterm_ignoring_descendant_full_grace`, `closed_output_does_not_mean_exit_and_signals_are_reported`, `shutdown_shortens_existing_stop`, `confirm_failure_skips_grace_for_sigterm_ignoring_command`, `shutdown_stops_active_checks_and_finishes_queued_runs` |
| 8 — fingerprints | `req8_changed_during_run_from_fingerprints`: equal, changed, and either fingerprint failing |
| 9 — safety/sink promises | S8/S13/S15 and sink-order rows here, plus review regressions above |
| 10 — runner isolation | `req10_two_runners_with_distinct_data_dirs`: both finish before output/isolation assertions |
| S2 — snapshot/gate | `snapshot_and_sha256_are_exact`, `s2_run_executes_its_snapshot`, `s2_hold_and_reject`, Hold race/stress tests |
| S8 — slots | `s8_marker_mismatch_is_rejected`, `s8_symlinked_or_foreign_slot_is_rejected`, `s8_resize_while_running`, `slot_modes_marker_symlinks_and_foreign_ownership`, new ancestor/marker tests; private `directory_validation_refuses_foreign_owner` |
| S13 — process lifecycle | `s13_check_processes_recorded_and_terminated`, `recorder_intent_confirm_and_spawn_failures`, `natural_leader_exit_kills_remaining_group_members`, `dropped_runtime_terminates_child_and_keeps_recovery_record`; private `unverified_cleanup_retires_without_claiming_clear`, new spawn-call-site test |
| S15 — logs/disk errors | `s15_head_and_tail_kept_with_dropped_bytes`, `s15_log_files_0600_nofollow`, `s15_full_disk_sets_log_error`, `detached_continuous_output_has_bounded_final_drain`; private `real_failed_log_write_sets_error_and_retains_counting`, marker and stopped-drain tests |
| §3.3 bounded messages | `check_error_messages_are_bounded`, Reject scenario, private unverified-cleanup test |

## Preservation audit

- Relaxed ancestors do not relax the slots root or descendants: canonicalization stops at the parent. Strict directories retain no-symlink, ownership and writable-mode checks; new directories remain 0700.
- Marker validation retains descriptor-based no-follow/nonblocking reads, exact owner/length/content checks, atomic publication, sync-before-link and no replacement. Partial-write failure cannot publish a partial marker. Temporary cleanup errors do not invalidate a successful publication.
- Every other runner filesystem write was inspected. Log directory/file creation and final write/flush failures set `log_error`, preserving execution, live output and counting. Slot creation/publication failures still refuse an unvalidated slot. Valid slots require no new mandatory write.
- The final drain retains both numeric bounds and accounting through `Log::push`. Group termination still precedes it. Detached writers cannot extend it indefinitely.
- Event-based tests retain wake/cancel/grace/FIFO/slot/cleanup/output assertions. The Hold contention test retains its state-lock/barrier ordering without a sleep. Private `pause_and_resize_barriers_prevent_slot_reservation` synchronously checks reservations while paused and after freeing a retired slot, preserving the strength of negative integration assertions without scheduling guesses; both ignoring pause and ignoring decreases fail it.
- Production still calls `spawn_recorded` under the state lock; the private injection is test-only. Both cleanup dispositions are checked at the caller as well as the existing helper.

## Verification and limits

Linux, Rust **1.99.1** (`58cf8f9c3`), offline, `CARGO_TARGET_DIR=/tmp/atrium-m2s1-03-target-dir`, `CARGO_BUILD_JOBS=4`. Commands run in this worktree without a verification copy or lockfile changes.

- `cargo fmt --all`, `cargo fmt --all -- --check`, `cargo clippy --offline -p atrium-checks --all-targets -- -D warnings`, and `git diff --check` pass.
- Final source: **10 solo full-suite passes + 5 rounds of 16 simultaneous full-suite passes = 90 suites**. Each has **66 tests: 12 unit + 54 integration, 0 ignored, 0 failed, 0 doc tests**. Total: **5,940 top-level test executions**, including **23,040** iterations of the 256-iteration Hold stress scenario. The environment test also re-executes its isolated child test once per suite.
- Each suite process group has a 90-second external bound; internal event waits and detached fixtures are also bounded. Exits are awaited. Final temporary-path comparison/process inspection found no test-owned folder or live fixture remaining. Pre-existing shared folders and the designated build cache were not removed.
- Eight mutation checks restored ancestor rejection, publication before read, temporary collision failure, cancellation skipping drain, shutdown re-pause, caller always clearing failed spawn, scheduling while paused, and ignoring slot decreases. Each regression failed by assertion, not compilation. Mutations were restored and fault-test folders removed before final verification.

Not proven here: macOS or arm64 execution, or a privileged mounted-full-filesystem end-to-end run. Disk behavior is covered by rejecting every attempted publication for an existing marker, real `/dev/full` writes, and nonfatal log-creation failure. Actual foreign-owner integration checks require `chown` authority; metadata owner refusal is always tested. The private drain test directly exercises stop states/deadlines; public stop behavior is additionally covered by process integration tests.

Trust/re-trust, durable enqueue, S12 verdict ordering, pruning/orphan sweeping, agent access control, rendering, recovery transactions and S13 block persistence remain their assigned daemon/store/UI tasks. No requested runner work is deferred.
