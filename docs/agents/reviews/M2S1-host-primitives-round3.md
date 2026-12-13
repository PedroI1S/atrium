<!-- Reviewer: GPT-6.1 Sol via Codex, read-only. Round 3 = agent/orchestrator/M2S1-host-primitives e156761. 2026-12-13. -->

# M2S1-host-primitives review, round 3

## Verdict

**request changes**. Round 2’s implementation defect is fixed: both platforms now use conservative exit proofs consistent with the kernel sources. One Minor finding remains in the new regression test, which can pass despite an early return. No tracked files were changed.

## Findings

1. **Minor — `crates/atrium-host/tests/supervise.rs:1471`.** The chain test does not prove that `wait_group_exited` waited until the chain ended. If the wait returns early, `run.line()` subsequently waits for the remaining descendants to print `end`; the test then terminates the group and passes. For example, replacing the wait with leader-only observation can still pass whenever the remaining chain completes within that extra second. **Fix:** synchronize a surviving link, assert that the group wait remains pending while it is held alive, then release it and verify completion. Check completion evidence already exists when the wait returns, without another asynchronous wait masking an early return.

## Requirements

- **CR-29 / §3.5 declarations — met:** `supervise.rs:157`, `:171`, `:190`, `:212`; signatures match the amended contract.
- **Shared, sticky, repeated cancellation — met:** `supervise.rs:1220`; both `cancel_token_tests` pass.
- **Cancellation waiting and wakeup — met:** `every_waiter_wakes_and_none_before_the_cancel` passes.
- **Leader exit code and signal — met on Linux:** `wait_exited_reports_the_exit_and_leaves_the_leader_to_terminate` covers exits 0/7, SIGKILL and repeated observation.
- **Non-reaping / S13 sequencing — met:** `supervise.rs:171`, `:244`, `:578`; the same test verifies the pinned leader and rejection after termination.
- **Droppable waits — met:** leader-wait timeout and group-wait timeout tests subsequently terminate successfully; detached blocking scans only read process information.
- **Group SIGTERM and exited-group handling — met:** `supervise.rs:190`; synchronized descendant acknowledgment exercises group delivery. macOS error handling checked by reading.
- **Linux group-exit proof — met:** `supervise.rs:1113`, `:1165`; `a_scan_during_which_something_started_proves_nothing` tests rejection of an empty scan spanning a real process start.
- **macOS group-exit proof — met by inspection:** `supervise.rs:851`; one locked listing includes live processes and zombies. Additional listed members conservatively prolong the wait.
- **Non-UTF-8 names / negative pgrp — met:** `supervise.rs:1142`; `living_members_are_told_apart_in_any_stat` covers both, parentheses, dead states and remaining threads.
- **M2S1-03 requirement 7 — API sufficient:** separate group grace wait preserves descendant cleanup before zero-grace termination; ordinary cleanup and TERM-ignoring cases pass.
- **M2S1-02 API sufficiency — met by inspection:** sticky cancellation, selectable non-reaping exit observation and final termination are available.
- **M1 behavior preservation — met:** termination and recovery bodies are unchanged; `peek_exited` retains its previous boolean/error behavior. All 26 supervision and nine adversarial tests pass.
- **Test promises — incomplete:** finding 1; the deterministic Linux counter test separately passes.
- **Stub preservation — met:** no renamed or weakened stubs; both M2S1-04 supervision stubs remain unchanged and ignored.
- **Scope / frozen declarations — met:** four changed files, within the orchestrator’s accepted CR-29 scope; no unrelated frozen declaration changes.

## Earlier findings

- **Round 2, finding 1 — fixed:** counter-bracketed Linux scans and atomic macOS listings replace the unsound consecutive-empty-scan rule.
- **Round 1, finding 1 — remains fixed:** the amended caller sequence grants descendants their group grace period.
- **Round 1, finding 2 — remains fixed:** macOS transient EPERM handling is conservative.
- **Round 1, finding 3 — remains fixed:** descendant acknowledgment and a pending grace wait establish signalling and survival.
- **Round 1, finding 4 — remains fixed:** test cleanup signals only while Tokio retains the unreaped leader.

## Checked and fine

- Linux’s counter advances before a forked child can run; `/proc/stat` exposes that counter. This supports the scan proof. [Linux fork implementation](https://github.com/torvalds/linux/blob/master/kernel/fork.c), [counter export](https://github.com/torvalds/linux/blob/master/fs/proc/stat.c).
- XNU enumerates `allproc` and `zombproc` under one process-list lock, supporting the macOS proof. [XNU listing implementation](https://github.com/apple-oss-distributions/xnu/blob/main/bsd/kern/proc_info.c).
- Concurrent immutable waits use WNOWAIT; borrowing excludes simultaneous mutable termination. No new unsafe soundness defect found; initialized `siginfo_t` reads and the PID buffer satisfy their SAFETY comments.
- Clippy with `--all-targets -- -D warnings` and diff whitespace checks pass.
- Full tests hit the unchanged `/usr` ownership assertion, which encounters uid 65534 here. With that test skipped: **66 passed, 16 ignored**.
- All Cargo runs used the requested toolchain, target directory, job limit and offline mode. macOS was reviewed, not executed.
