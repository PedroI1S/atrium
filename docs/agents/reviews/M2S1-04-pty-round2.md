<!-- Reviewer: GPT-6.1 Sol via Codex, read-only. Round 2 = agent/opus/M2S1-04-pty 06e6e91. 2026-12-14. -->

# M2S1-04-pty review, round 2

## Verdict

**request changes**. The four earlier majors are addressed, with meaningful regression coverage. One timing finding remains: cleanup does not enforce its documented deadline during enumeration. The two explicitly excluded CR-35 gaps are not findings. No tracked files were changed; no commit was made.

## Findings

1. **Minor — [pty.rs:858](/home/rodrigo/atrium-wt/M2S1-04-pty/crates/atrium-host/src/pty.rs:858): enumeration can overrun the cleanup deadline.**

   `wait_until_empty` checks the deadline only after `look()` and all signalling finish. On macOS, one `look_at_all` can perform 64 complete listing rounds without checking elapsed time ([pty.rs:1333](/home/rodrigo/atrium-wt/M2S1-04-pty/crates/atrium-host/src/pty.rs:1333)). With continuous process churn preventing convergence, 40 ms per round already means 2.56 seconds inside one look. Linux likewise completes an entire `/proc` scan before checking time.

   This exceeds the documented `grace + 2 s` close bound and two-second recovery bound, repeated in [the handoff:118](/home/rodrigo/atrium-wt/M2S1-04-pty/docs/agents/handoffs/M2S1-04-pty.md:118). During recovery, the recorded shell can remain stopped throughout this extra work. The initial hang-up scan also occurs before either wait deadline starts.

   **Fix:** propagate an operation deadline through enumeration, macOS listing rounds, and signalling loops; stop additional work when it expires and return `Unverified`, while retaining the recorded-leader release path. Add a deterministic regression using a clock or enumeration hook that exhausts the budget during a scan. The existing build-load test does not establish this bound.

## Requirements

Evidence below refers to `crates/atrium-host/`; macOS execution remains untested.

| Requirement or promise | Status and evidence |
|---|---|
| **§8.1: `Pty` and recorded-session recovery, Linux/macOS** | **Implemented; timing incomplete:** `src/pty.rs:168`, `:319`, `:544`; finding 1. Ordinary close, natural-exit and recovery tests pass. |
| **§8.2: no fd above 2 reaches the shell** | **Met by inspection and Linux tests:** `src/pty.rs:1689`, `:1744`; `req2_no_fd_above_2_leaks_into_the_shell`, `both_sides_are_close_on_exec`, `a_terminal_doesnt_leak_into_other_processes`. |
| **§8.3: document the boundary** | **Met:** `src/pty.rs:9`; session, `setsid`, inaccessible members, namespace mismatch and CR-35 limits are described. |
| **S10: shell environment and cwd** | **Met for host support:** `src/pty.rs:186`; `the_shell_leads_its_session_with_the_given_environment_and_folder`. Login invocation and `ATRIUM_*` filtering belong to the caller. |
| **S10: session boundary and safe targeting** | **Met within the expressly excluded CR-35 cases:** `src/pty.rs:670`, `:820`, `:988`; boundary, namespace and leader-release regressions pass. |
| **S10: explicit close ends jobs and pipelines** | **Functional tests pass:** `s10_close_kills_jobs_and_pipeline`, `s10_close_hangs_up_before_killing`; timing finding remains. |
| **S10: cleanup after natural exit** | **Functional tests pass:** `s10_natural_exit_kills_remaining_jobs`, `s10_natural_exit_of_a_lone_shell_is_verified_at_once`; `src/pty.rs:544`. |
| **S10: recovery after daemon kill** | **Functional test passes:** `s10_kill_recorded_session_after_daemon_kill`; `src/pty.rs:319`. Timing finding remains. |
| **S10: non-reading shell and output separation** | **Met for host I/O:** `src/pty.rs:438`, `:470`; `s10_non_reading_shell_doesnt_block_output`, `s10_close_of_a_shell_stuck_on_output`. |
| **S10: resize** | **Met:** `src/pty.rs:243`, `:1611`; `s10_resize`. |
| **S10: authority, input queue, client lag and continuous draining** | **Outside owned implementation:** daemon task M2S1-07b. |
| **S13: verified-empty result** | **Linux proof checked:** `src/pty.rs:705`, `:1238`; session-number lifetime, exec and short-lived-lineage tests pass. macOS’s excluded CR-35 gap remains accurately disclosed. |
| **S13: gone or mismatched recorded leader** | **Met:** `src/pty.rs:330`; both `s13_recorded_session_*` tests pass. |
| **S13: leader exits while children remain** | **Test passes:** `tests/m2s1_supervise.rs:19`; approved primitives were not re-reviewed. |
| **S13: durable recording, retirement, blocks and removal** | **Outside owned implementation:** daemon/store tasks. |
| **CR-30: repeatable, cancellable, non-reaping exit wait** | **Met by inspection and Linux tests:** `src/pty.rs:256`; all five `cr30_wait_exited_*`/concurrent-close tests pass. |
| **CR-30: passwd login shell** | **Met:** `src/pty.rs:380`; account lookup, buffer growth, missing-entry, empty-field and relative-path tests pass. |
| **Drop and cancelled-close cleanup** | **Functional tests pass:** `src/pty.rs:287`, `:603`; `dropping_a_terminal_ends_its_session`, `a_cancelled_close_finishes_in_the_background`. Timing finding applies to their cleanup machinery. |
| **Stub preservation** | **Met:** original task stub names retained and unignored; only eight M2S1-09 stubs remain ignored. |
| **Scope and frozen declarations** | **Met:** task changes are owned implementation paths, accepted CR-30/31 changes, or already-approved material from `dev`. |
| **Handoff accuracy** | **Needs correction with finding 1:** its timeout claims exceed enforcement. Its macOS execution disclaimer and CR-35 disclosures are clear. |

## Earlier findings

1. **Linux signalling after leader release — fixed.** The pin check follows target validation, and release disables further targeting. The reap and recovery hooks exercise the old failure; the delayed-member test requires retaining the leader across initially empty scans.
2. **Foreign `/proc` namespace — fixed.** Member signalling and recovery are guarded; close/abandon retain only the pinned shell-group fallback. The regression supplies an unrelated local victim.
3. **macOS fork-then-`setsid` proof — fixed for the reported sequence.** Outside observations must precede the proving list. The scripted regression exposes the old false-empty result; the model explicitly excludes CR-35’s overlapping-thread case.
4. **macOS bare-pid signalling — fixed.** Runtime audit-token signalling binds the signal to a pid version. The regression forces replacement between reading the version and sending; bare-pid behaviour would hit the replacement.

Regression effectiveness was checked against the old code by inspection; mutation runs were not repeated because this review was read-only.

## Checked and fine

- Clippy passed offline for all `atrium-host` targets with `-D warnings`.
- All task tests passed. Excluding one unrelated lifecycle assertion, the suite produced **128 passed, 0 failed, 8 ignored**.
- The excluded assertion expects a different `/usr` owner; this sandbox reports uid 65534. PTYs and task signals worked.
- Five missed Linux scans cannot produce a wrong `Verified`: a surviving member retains the session number. Losing the leader prevents subsequent member signalling.
- Continuing, tracing or losing the recorded Linux shell does not bypass the post-target pin check. Killing recovery can leave its shell stopped until another recovery; the durable record remains necessary.
- Before macOS 14.2, the implementation sends no enumerated-pid signals. Recovery sends none; ordinary cleanup uses only the unreaped shell’s pinned group.
- The audit-token signature, error-code convention, pid/version fields and privilege checks match Apple’s implementation. The kernel holds the target reference through version comparison and signalling; another user’s inaccessible process yields `EPERM`. [Apple libproc wrapper](https://github.com/apple-oss-distributions/xnu/blob/xnu-10002.61.3/libsyscall/wrappers/libproc/libproc.c#L427), [kernel implementation](https://github.com/apple-oss-distributions/xnu/blob/xnu-10002.61.3/bsd/kern/proc_info.c#L3264).
- CR-35’s hidden-child explanation matches the separate session-inheritance and list-insertion stages in XNU. I found no better supported mechanism that closes that gap. The model’s exclusion is explicit. [Fork inheritance](https://github.com/apple-oss-distributions/xnu/blob/xnu-10002.61.3/bsd/kern/kern_fork.c#L945), [list insertion](https://github.com/apple-oss-distributions/xnu/blob/xnu-10002.61.3/bsd/kern/kern_proc.c#L2278).
- No tracked files were edited, created or deleted; no commit was made.
