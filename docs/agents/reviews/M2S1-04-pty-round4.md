<!-- Reviewer: GPT-6.1 Sol via Codex, read-only. Round 4 = agent/opus/M2S1-04-pty dbb4968. 2026-12-14. -->

# M2S1-04-pty review, round 4

## Verdict

**request changes**. The signalling deadline fix is complete, and ordinary late exits are now reaped. Two gaps remain: external reaping can invalidate the signalling guards before they notice, and a failed reaper-thread start can still leave a permanent zombie. The two excluded CR-35 limitations are not findings.

## Findings

1. **Major — [pty.rs:858](/home/rodrigo/atrium-wt/M2S1-04-pty/crates/atrium-host/src/pty.rs:858): external reaping does not immediately revoke signalling authority.**

   `is_pinned` and `signal_shells_group` trust `state.reaped`. Something else calling `waitpid` does not update that flag. If the shell is externally reaped and its number becomes another session’s leader/group, a subsequent close can enumerate and signal that unrelated session. `shell_exit` returning an unknown exit on `ECHILD` does not update the flag.

   There is another unsafe path at [pty.rs:675](/home/rodrigo/atrium-wt/M2S1-04-pty/crates/atrium-host/src/pty.rs:675): after `reap` handles `ECHILD`, `state.reaped` is true but the standard-library `Child` has no cached successful wait status. If close returns `Unverified`, `abandon` still calls `Child::kill`, potentially signalling a replacement pid.

   The new regression at `pty.rs:3069` manually calls private `reap` before exercising close, masking the first problem and avoiding the second.

   **Fix:** make external loss of the child revoke all signalling authority, and never call `Child::kill` after that loss. Enforce coordinated ownership of reaping or use targeting that remains safe when external reaping occurs; another check followed by a bare group signal does not close the race. Test the public close/drop paths without manually updating their state, including expiry immediately after discovering `ECHILD`.

2. **Minor — [pty.rs:730](/home/rodrigo/atrium-wt/M2S1-04-pty/crates/atrium-host/src/pty.rs:730): failed thread creation still permits permanent abandonment of reaping.**

   If the first reaper start fails temporarily, the queue retains the shells but nothing schedules another attempt. Only a later terminal spawn or takeover calls `resume`. With no further terminal activity, a shell that subsequently exits remains a zombie for the daemon’s lifetime—even after thread resources recover.

   The handoff describes this limitation, but it leaves round 3’s eventual-reaping finding unresolved on this error path. `a_shell_that_exits_late_is_still_reaped` only exercises successful thread creation.

   **Fix:** retain an active retry/reaping responsibility independent of future terminal activity, or establish the required reaper successfully before creating children. Add an injected thread-start failure regression that recovers without opening or dropping another terminal.

## Requirements

Paths below are relative to `crates/atrium-host/`. Unchanged earlier conclusions are retained.

| Requirement or promise | Status and evidence |
|---|---|
| §8.1: `Pty` and recovery on Linux/macOS | **Incomplete:** `src/pty.rs:165`, `:347`, `:585`; findings 1–2. Linux functional tests pass; macOS execution remains untested. |
| §8.2: no inherited fd above 2 | **Met:** descriptor protection in `src/pty.rs`; `req2_no_fd_above_2_leaks_into_the_shell`, `both_sides_are_close_on_exec`, `a_terminal_doesnt_leak_into_other_processes`. |
| §8.3: document boundary | **Met:** `src/pty.rs:9`; sessions, `setsid`, inaccessible processes and CR-35 limits documented. |
| S10: shell, environment and cwd | **Met for host support:** `src/pty.rs:165`, `:416`; `the_shell_leads_its_session_with_the_given_environment_and_folder`, `cr30_login_shell_is_the_passwd_entrys`. Login arguments/filtering belong to the caller. |
| S10: session boundary and safe targeting | **Incomplete for external reaping:** `src/pty.rs:858`, `:1027`; finding 1. Existing namespace, replacement and normal leader-release regressions pass. |
| S10: explicit close, jobs and pipelines | **Functional coverage passes:** `src/pty.rs:585`; `s10_close_kills_jobs_and_pipeline`, `s10_close_hangs_up_before_killing`; finding 1 applies to external reaping. |
| S10: natural-exit cleanup | **Functional coverage passes:** same close machinery; both `s10_natural_exit_*` tests. |
| S10: crash recovery | **Met within excluded CR-35 cases:** `src/pty.rs:347`; `s10_kill_recorded_session_after_daemon_kill`, recovery deadline/release regressions. |
| S10: non-reading shell/output | **Met for host support:** `src/pty.rs:479`, `:507`; non-reading and stuck-output tests pass. |
| S10: resize | **Met:** `src/pty.rs:251`; `s10_resize`. |
| S10: authority, continuous draining, lag and input queue | **Outside owned implementation:** daemon task M2S1-07b. |
| S13: verified-empty result | **Met within excluded CR-35 case:** `src/pty.rs:896`, `:955`, `:1055`; timeout, session-number, exec and lineage regressions pass. |
| S13: gone/mismatched recorded leader | **Met:** `src/pty.rs:347`; both `s13_recorded_session_*` tests pass. |
| S13: leader exits with children | **Covered:** `tests/m2s1_supervise.rs:19`; corresponding test passes; approved primitives not re-reviewed. |
| S13: durable recording, retirement, blocks and removal | **Outside owned implementation:** daemon/store tasks. |
| CR-30: repeatable, cancellable exit wait | **Met under coordinated reaping:** `src/pty.rs:261`, `:655`; exit-status, cancellation, concurrent-close and retained-terminal tests pass. External-reap safety remains finding 1. |
| CR-30: passwd login shell | **Met:** `src/pty.rs:416`; system lookup, buffer-growth, missing-entry and malformed-field tests. |
| Drop/cancelled-close cleanup | **Incomplete:** `src/pty.rs:307`, `:665`, `:730`; ordinary regressions pass; findings 1–2. |
| Stubs | **Met:** task stubs retained and enabled; all eight ignored tests belong to M2S1-09. |
| Scope/frozen declarations | **Met:** merge-base diff contains owned work and accepted CR-30/31 changes; approved primitive changes excluded. |
| Handoff and loop table | **Needs correction with fixes:** external-reap safety and eventual-reaping claims exceed enforcement. Other listed bounds and retained resources match the inspected code, subject to documented syscall exceptions. |

## Earlier findings

- **Round 3, signalling deadline — fixed:** deadline reaches validation and version retries; strengthened tests cover the first target and the gap between signals.
- **Round 3, late reap — partially fixed:** successful reaper startup handles late exits; finding 2 remains.
- **Round 2, operation deadline — fixed:** enumeration and signalling stop at expiry, preserving recovery’s final leader kill.
- **Earlier Linux signalling after this implementation reaps the leader — remains fixed:** shared state lock serializes close and the reaper. External reaping is finding 1.
- **Earlier foreign `/proc` namespace targeting — remains fixed.**
- **Earlier macOS fork-then-`setsid` sequence — remains fixed within the excluded CR-35 limitation.**
- **Earlier macOS bare-pid member signalling — remains fixed.**

## Checked and fine

- Offline clippy passed with `-D warnings`.
- Tests excluding the sandbox-specific lifecycle assertion: **139 top-level passed, 0 failed, 8 ignored**. The unfiltered run failed because `/usr` appears owned by uid 65534, as in round 3. PTYs and signals worked.
- Reaper start/last-removal decisions share one lock; arrivals cannot be stranded by normal thread exit. Poisoned locks are recovered, busy shells are skipped, and the production loop has no identified recoverable panic source.
- The reaper holds no terminal descriptor and never signals. Its reaping is serialized with close and cached exit inspection.
- Before macOS 14.2, enumerated members receive no signals; recovery signals nobody. The shell-group fallback is safe while ownership of the unreaped shell holds, subject to finding 1.
- Apple’s [wrapper](https://github.com/apple-oss-distributions/xnu/blob/xnu-10002.61.3/libsyscall/wrappers/libproc/libproc.c#L427) and [kernel implementation](https://github.com/apple-oss-distributions/xnu/blob/xnu-10002.61.3/bsd/kern/proc_info.c#L3264) confirm the signature, error convention, pid/version comparison and retained process reference. The wrapper is present in `10002.61.3` and absent from `10002.41.9`, consistent with the previously checked 14.2 boundary.
- CR-35’s hidden-fork limitation remains accurately described. I found no better verified mechanism closing either excluded gap. macOS was not executed.
- No tracked files changed; no commit was made.
