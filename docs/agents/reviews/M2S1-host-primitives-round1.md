<!-- Reviewer: GPT-6.1 Sol via Codex, read-only. Round 1 = agent/orchestrator/M2S1-host-primitives 14ffbe4. 2026-12-13. -->

# M2S1-host-primitives review, round 1

## Verdict

**request changes**. The declarations and cancellation implementation match CR-29, and M1 behavior is preserved. Findings remain in the prescribed grace-period sequence, macOS exit handling, and test coverage and cleanup. No tracked files were changed.

## Findings

1. **Major — Contract issue — `docs/contracts/m2-stage1.md:1013`.** The prescribed `request_stop` → `terminate(CHECK_KILL_GRACE)` sequence does not give surviving descendants that grace period. If SIGTERM ends the shell leader immediately while a descendant starts cleanup, `terminate` observes the leader’s exit and immediately SIGKILLs the group (`crates/atrium-host/src/supervise.rs:112`). This conflicts with “SIGKILL after `CHECK_KILL_GRACE`”; changing M1 termination behavior would conflict with §3.5’s preservation requirement. **Fix:** amend the caller sequence to preserve the group’s grace deadline without reaping the leader, then call `terminate`; add a regression with an early-exiting leader and a descendant performing delayed cleanup.

2. **Minor — `crates/atrium-host/src/supervise.rs:193`.** `request_stop` can return spurious `EPERM` during macOS’s mid-exit window. The existing `try_kill_group` comment and `wait_for_mid_exit_eperm_group` test helper explicitly describe a period when group signalling returns `EPERM` but `peek_exited` remains false. This new path checks only once, unlike M1’s bounded retry. **Fix:** handle that transient state explicitly and add a macOS regression using the existing helper. This finding is from reading; macOS was not run.

3. **Minor — `crates/atrium-host/tests/supervise.rs:1382` and `:1400`.** Two tests do not establish their stated promises:
   - The group-SIGTERM test passes if `request_stop` signals only the leader: the trap supplies exit code 3, and subsequent `terminate` kills the surviving `sleep`. `Termination.killed` describes the leader’s timing, so asserting false does not detect this.
   - The grace-period test asserts only `ended.killed`; it also passes with immediate SIGKILL.

   **Fix:** require a synchronized descendant to acknowledge SIGTERM before calling `terminate`, and assert a conservative elapsed-time lower bound for escalation.

4. **Minor — `crates/atrium-host/tests/supervise.rs:1350`** (also `:1371`, `:1385`, `:1403`). The new tests leave `KillGroupGuard` armed after `terminate` reaps the leader and verifies the group empty. If that pgid is reused before guard destruction, `Drop` sends SIGKILL to an unrelated group. **Fix:** disarm cleanup guards when ownership ends, accounting for termination errors that occur after reaping, or use cleanup that tracks the unreaped child.

## Requirements

- **CR-29 / §3.5 signatures — met:** `LeaderExit`, `wait_exited`, and `request_stop` match the declarations (`supervise.rs:157`, `:171`, `:186`); integration tests exercise them.
- **CancelToken sharing, sticky cancellation, repeated cancellation — met:** implementation at `supervise.rs:1060`; both `cancel_token_tests` pass.
- **CancelToken waiting and wakeup — met:** `cancelled` at `supervise.rs:1070`; `every_waiter_wakes_and_none_before_the_cancel` passes.
- **Exit code and signal reporting — met on Linux:** `wait_exited_reports_the_exit_and_leaves_the_leader_to_terminate` checks exits 0/7 and SIGKILL, including repeated observations.
- **Non-reaping and S13 compatibility — met under the documented unreaped-leader precondition:** the same test checks leader existence before termination and rejection after reaping.
- **Droppable wait — met:** `wait_exited_can_be_dropped_while_the_leader_runs` passes; the future owns no cleanup state.
- **Group SIGTERM and exited-group handling — partial:** implementation signals the group; findings 2 and 3 cover the error path and insufficient proof.
- **M2S1-03 requirement 7 — contract conflict:** finding 1.
- **M2S1-02 API sufficiency — met by inspection:** cancellation, selectable exit observation, and subsequent S13 termination are available.
- **M1 behavior preservation — met:** `terminate`, `terminate_blocking`, and `kill_recorded` retain their behavior; all 25 supervision integration tests and nine adversarial tests pass.
- **Scope and frozen declarations — met:** four changed files; contract changes correspond to accepted CR-29. No unrelated declaration changes.
- **Test-stub preservation — unchanged:** neither stub was renamed or weakened. Both `m2s1_supervise.rs` stubs remain ignored for M2S1-04; active cancellation tests were added separately.

## Earlier findings

Not applicable; round 1.

## Checked and fine

- Concurrent immutable waits use `WNOWAIT`; Rust borrowing excludes simultaneous mutable termination through these references.
- The `peek_exited` split preserves its boolean and error behavior.
- The added `si_status` read uses the same initialized SIGCHLD layout; no unsafe soundness defect found.
- Clippy with `--all-targets -- -D warnings` and diff whitespace checks pass.
- Full tests initially fail at the unchanged lifecycle assertion expecting `/usr` ownership uid 0; this environment reports uid 65534. With that single test skipped: **63 passed, 16 ignored**.
- All builds used the requested toolchain, target directory, job limit, and offline mode. macOS remains unexecuted.
