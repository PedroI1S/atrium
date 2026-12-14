<!-- Reviewer: GPT-6.1 Sol via Codex, read-only. Round 3 = agent/opus/M2S1-04-pty 8a70c56. 2026-12-14. -->

# M2S1-04-pty review, round 3

## Verdict

**request changes**. The deadline fix addresses enumeration and outer signalling loops, and all six regressions pass. Two cleanup gaps remain: an individual signal operation can continue after expiry, and the drop path can permanently abandon an unreaped shell. CR-35’s two excluded gaps are not findings.

## Findings

1. **Minor — [pty.rs:1082](/home/rodrigo/atrium-wt/M2S1-04-pty/crates/atrium-host/src/pty.rs:1082): deadline enforcement stops outside the signal operation.**

   `signal_member` receives no deadline. If target validation consumes the remaining budget, it still checks the pin and sends every signal. On macOS, [signal_by_version:1217](/home/rodrigo/atrium-wt/M2S1-04-pty/crates/atrium-host/src/pty.rs:1217) can additionally perform eight inspection/send attempts after expiry. The documented exception for one blocking syscall does not describe continuing with subsequent calls.

   The existing between-signals regression expires time at `Step::Checked`, before the first member is signalled, but only asserts that the **second** member survives. It therefore passes despite signalling the first after expiry.

   **Fix:** propagate the deadline through target validation and signal retries; check it before subsequent inspections and signals. Add an assertion that expiry at `Checked` leaves that target untouched. Preserve recovery’s explicitly documented final leader kill.

2. **Minor — [pty.rs:630](/home/rodrigo/atrium-wt/M2S1-04-pty/crates/atrium-host/src/pty.rs:630): the extra second does not ensure eventual reaping.**

   After one second, `abandon` returns even if `try_wait` still reports a running child. The drop thread then releases its last ownership; dropping `std::process::Child` does not reap it. A shell delayed in uninterruptible I/O for longer than this interval can subsequently exit and remain a zombie for the daemon’s lifetime.

   `a_dropped_shell_is_reaped_when_time_runs_out` proves prompt exit after SIGKILL, but does not exercise expiry of the **reap** deadline. The handoff’s unconditional “kills the shell and reaps it” claim is unsupported.

   **Fix:** retain responsibility for eventual reaping after the bounded cleanup interval, through a background waiter or reaper. Add deterministic coverage where reaping remains unavailable beyond the extra second and later succeeds.

## Requirements

Evidence paths below are relative to `crates/atrium-host/`. Earlier round-2 conclusions are retained where unchanged.

| Requirement or promise | Status and evidence |
|---|---|
| §8.1: `Pty` and recovery, Linux/macOS | **Incomplete:** `src/pty.rs:156`, `:327`, `:555`; findings 1–2. Functional Linux tests pass; macOS execution remains untested. |
| §8.2: no inherited fd above 2 | **Met:** `src/pty.rs:1780`; `req2_no_fd_above_2_leaks_into_the_shell`, `both_sides_are_close_on_exec`, `a_terminal_doesnt_leak_into_other_processes`. |
| §8.3: document boundary | **Met:** `src/pty.rs:9`; session, `setsid`, inaccessible processes and CR-35 limits documented. |
| S10: shell environment and cwd | **Met for host support:** `src/pty.rs:156`; `the_shell_leads_its_session_with_the_given_environment_and_folder`. Login arguments and filtering remain caller responsibilities. |
| S10: session boundary and safe targeting | **Met within excluded CR-35 cases:** `src/pty.rs:740`, `:1068`; namespace, replacement and leader-release regressions. |
| S10: explicit close, jobs and pipelines | **Functional coverage passes; deadline incomplete:** `src/pty.rs:555`; `s10_close_kills_jobs_and_pipeline`, `s10_close_hangs_up_before_killing`; finding 1. |
| S10: natural-exit cleanup | **Functional coverage passes:** same close machinery; both `s10_natural_exit_*` tests. Finding 1 also applies. |
| S10: crash recovery | **Functional coverage passes; deadline incomplete:** `src/pty.rs:327`; `s10_kill_recorded_session_after_daemon_kill`, `recovery_lets_the_shell_go_when_time_runs_out`. |
| S10: non-reading shell/output | **Met for host support:** `PtyReader`/`PtyWriter`; both non-reading/stuck-output integration tests pass. |
| S10: resize | **Met:** `src/pty.rs:237`; `s10_resize`. |
| S10: authority, input queue, client lag, continuous draining | **Outside owned implementation:** M2S1-07b. |
| S13: verified-empty result | **Met within excluded CR-35 case:** `src/pty.rs:767`, `:920`; `time_running_out_is_never_verified`, session-number, exec and lineage regressions. |
| S13: gone/mismatched recorded leader | **Met:** `src/pty.rs:327`; both `s13_recorded_session_*` integration tests. |
| S13: leader exits with children remaining | **Covered:** `tests/m2s1_supervise.rs:19`; corresponding test passes; approved primitives not re-reviewed. |
| S13: durable recording, retirement, blocks, removal | **Outside owned implementation:** daemon/store tasks. |
| CR-30: repeatable, cancellable, non-reaping exit wait | **Met:** `src/pty.rs:247`; exit-status, cancellation, concurrent-close and retained-terminal tests pass. |
| CR-30: passwd login shell | **Met:** `src/pty.rs:390`; account lookup and malformed/missing-field tests pass. |
| Drop and cancelled-close cleanup | **Incomplete:** `src/pty.rs:293`, `:621`; ordinary regressions pass; finding 2. |
| Stubs | **Met:** task stubs retained and enabled; eight ignored tests belong to M2S1-09. |
| Scope/frozen declarations | **Met:** task diff contains owned implementation and accepted CR-30/31 changes; inherited `dev` documents excluded. |
| Handoff | **Needs correction:** deadline and guaranteed-reaping claims exceed enforcement; findings 1–2. |

## Earlier findings

1. **Round 2, deadline — partially fixed:** enumeration, listing rounds and between-member checks are covered; finding 1 remains inside signalling.
2. **Earlier Linux signalling after leader release — remains fixed.**
3. **Earlier foreign `/proc` namespace targeting — remains fixed.**
4. **Earlier macOS fork-then-`setsid` proof — remains fixed for the reported sequence; CR-35 excluded.**
5. **Earlier macOS bare-pid signalling — remains fixed.**

## Checked and fine

- Offline clippy passed with `-D warnings`.
- All six new regressions passed. Inspection supports that each detects its intended old behaviour; mutation runs were not performed in this read-only review.
- Full-suite execution encountered the unrelated lifecycle assertion expecting a different `/usr` owner; this sandbox reports uid 65534. Excluding that assertion: **134 passed, 0 failed, 8 ignored**. PTYs and task signals worked.
- Expired scans cannot supply an empty-session proof. A later close retains signalling authority when the shell remains unreaped; after reaping, it only checks emptiness.
- Recovery retains its final leader-release path after timeout.
- Before macOS 14.2, enumerated members receive no signals; ordinary close uses the unreaped shell’s pinned group, and recovery signals nobody.
- Apple’s implementation confirms the audit-token signature, error convention, pid/version comparison and retained process reference through signalling. The symbol exists in `xnu-10002.61.3` and is absent from `10002.41.9`. [Wrapper](https://github.com/apple-oss-distributions/xnu/blob/xnu-10002.61.3/libsyscall/wrappers/libproc/libproc.c#L427), [kernel comparison](https://github.com/apple-oss-distributions/xnu/blob/xnu-10002.61.3/bsd/kern/proc_info.c#L3264).
- CR-35’s hidden-child gap matches XNU’s separation between session inheritance and insertion into the process list. I found no better verified mechanism closing either excluded gap. [Inheritance](https://github.com/apple-oss-distributions/xnu/blob/xnu-10002.61.3/bsd/kern/kern_fork.c#L945), [list insertion](https://github.com/apple-oss-distributions/xnu/blob/xnu-10002.61.3/bsd/kern/kern_proc.c#L2311).
- No tracked files were changed; no commit was made.
