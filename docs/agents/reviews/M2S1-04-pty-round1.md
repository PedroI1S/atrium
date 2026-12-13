<!-- Reviewer: GPT-6.1 Sol via Codex, read-only. Round 1 = agent/opus/M2S1-04-pty 90c4e0d. 2026-12-13. -->

# M2S1-04-pty review, round 1

## Verdict

**request changes**. Four cleanup safety issues remain: Linux can signal a reused session during the same close, namespace mismatches can direct signals at unrelated processes, and macOS can both falsely verify an occupied session and signal a reused pid. The existing tests pass but do not cover these interleavings. No tracked files were changed.

## Findings

1. **Major — [pty.rs:638](/home/rodrigo/atrium-wt/M2S1-04-pty/crates/atrium-host/src/pty.rs:638): signalling continues after the shell is reaped within the same close.**

   `look` can reap the shell when a scan misses the remaining member. However, `close_locked` captured `pinned` before that happened, and `wait_until_empty(..., true)` continues signalling subsequent scans.

   Concrete case: a scan misses a member during `exec`, reaps the shell, and finds the number still taken. Before the next scan, that member exits; the number is reused by another session whose leader exits and is reaped, leaving a child. `read_member(sid)` returns `None`, so reuse is not detected, and the new session’s child receives `SIGKILL`. Its pidfd correctly identifies the child, but cannot establish that it belongs to the original session.

   **Fix:** stop acquiring new signal targets once the original session’s identity is no longer pinned, including within the current close and recovery operation. Retain identity-bound targets where needed. Add a regression covering reap and reuse within one operation; `a_close_after_the_shell_was_reaped_signals_nobody` tests only a *later* close.

2. **Major — [pty.rs:1002](/home/rodrigo/atrium-wt/M2S1-04-pty/crates/atrium-host/src/pty.rs:1002): `/proc` namespace validation does not protect signalling.**

   `session_members` and the revalidation here interpret `/proc` numbers, while `pidfd_open` interprets numbers in the caller’s pid namespace. `proc_has_our_pids` at line 658 only disables the reuse shortcut; it does not prevent signalling.

   With an ancestor namespace’s `/proc`, a listed host pid `q` can correspond to an unrelated local process `q`. Opening that local process’s pidfd and rechecking the unchanged *host* stat succeeds, then signals the unrelated local process. This path is also reachable through `shell.abandon()` after spawn identity inspection fails.

   **Fix:** establish matching pid namespaces before using `/proc` identities for any signal, including spawn-error cleanup and recovery. On mismatch, signal no enumerated pid and report uncertainty, or translate identities correctly. Add a namespace-mismatch regression with an unrelated local victim.

3. **Major — [pty.rs:896](/home/rodrigo/atrium-wt/M2S1-04-pty/crates/atrium-host/src/pty.rs:896): macOS’s empty-session proof overlooks members that leave after forking.**

   The proof assumes that observing `Seen::Other` establishes nonmembership at the listing instant. It does not.

   Concrete case: the shell has exited; the complete listing contains member A. After the listing, A forks B, which inherits the terminal session, then A calls `setsid` before `look_at_process(A)`. A is classified `Other`; B was absent from the listing. With no vanished processes or observed members, `look_at_all` returns `Proof::Empty`, allowing `Verified` while B lives.

   **Fix:** account for session changes between listing and inspection; observing another session now cannot establish the process’s earlier membership. Use a proof that covers this transition or return `Unverified`. Add a deterministic fork-then-`setsid` regression. Existing scripted tests cover vanished parents, but not this case. The handoff’s proof claim at [line 37](/home/rodrigo/atrium-wt/M2S1-04-pty/docs/agents/handoffs/M2S1-04-pty.md:37) must also be corrected.

4. **Major — [pty.rs:1138](/home/rodrigo/atrium-wt/M2S1-04-pty/crates/atrium-host/src/pty.rs:1138): macOS signals a bare pid after identity validation.**

   A member can exit and be reaped after the session/start-time checks, with its pid reused before `kill`. The signal then reaches a process outside the terminal session. Rechecking before each signal narrows this window but does not close it. The module documents this limitation, but the supplied decisions grant no exception to the session boundary.

   **Fix:** use a kernel identity-bound signalling mechanism, with a regression forcing replacement between validation and signalling. XNU provides an [audit-token signalling path](https://github.com/apple-oss-distributions/xnu/blob/main/bsd/kern/proc_info.c#L3465); establish its supported-platform availability and identity guarantees before adopting it.

## Requirements

| Requirement or owned promise | Status and evidence |
|---|---|
| **§8 requirement 1: `Pty` and session recovery on Linux/macOS** | **Not met:** findings 1–4. Implementation: `pty.rs:126`, `:282`, `:628`, `:672`. Ordinary close/recovery tests pass; the reported races are uncovered. |
| **§8 requirement 2: no fd above 2 reaches the shell** | **Met by inspection and Linux tests:** `pty.rs:1291`, `:1346`; `req2_no_fd_above_2_leaks_into_the_shell` at `tests/m2s1_pty.rs:736`. |
| **§8 requirement 3: document the boundary** | **Present:** `pty.rs:9`. Its safety/proof claims need correction alongside findings 1–4. |
| **S10: shell environment and cwd support** | **Met for host-owned support:** `pty.rs:143`; `the_shell_leads_its_session_with_the_given_environment_and_folder`, test line 804. Selecting `-l` and filtering `ATRIUM_*` belong to the daemon caller. |
| **S10: session boundary** | **Not met under races:** findings 1–4. The ordinary `setsid` exclusion test at test line 369 passes. |
| **S10: explicit close kills foreground/background/stopped jobs and pipelines** | **Ordinary cases pass:** tests at lines 262 and 338. Safety remains blocked by findings 1, 2 and 4. |
| **S10: cleanup after natural shell exit** | **Ordinary cases pass:** tests at lines 293 and 322. Verified-empty correctness remains blocked by finding 3. |
| **S10: recovery after daemon kill** | **Ordinary case passes:** `s10_kill_recorded_session_after_daemon_kill`, test line 477. Findings 1, 2 and 4 affect safe signalling. |
| **S10: non-reading shell does not block output** | **Met for host I/O separation:** `pty.rs:388`, `:419`; test line 585. Continuous draining and client lag handling belong to the daemon. |
| **S10: resize** | **Met:** `pty.rs:212`, `:1213`; `s10_resize`, test line 675. |
| **S10: connection authority and bounded input queue** | **Outside owned implementation:** M2S1-07b. |
| **S13: verified-empty session before clearing its record** | **Not met:** finding 3 permits premature `Verified`; findings 1, 2 and 4 violate safe targeting. |
| **S13: gone/mismatched recorded leader** | **Ordinary cases pass:** tests at lines 507 and 539; recovery implementation at `pty.rs:282`. |
| **S13: leader exits while children remain** | **Test passes:** `tests/m2s1_supervise.rs:19`; approved host primitives were not re-reviewed. |
| **S13: durable recording, blocks and resource removal** | **Outside owned implementation:** daemon/store tasks. |
| **CR-30: repeatable, cancellable, non-reaping `wait_exited`** | **Met by inspection and Linux tests:** `pty.rs:225`; tests at lines 884, 903, 918, 952 and 975. macOS execution remains untested. |
| **CR-30: passwd login shell, growth and malformed/missing fields** | **Met:** `pty.rs:331`, `:373`; unit tests at lines 1817–1834 and integration test line 997. |
| **Drop/cancellation cleanup** | **Ordinary cases pass:** `pty.rs:247`, `:552`; tests at lines 1013 and 1031. Findings 1–4 still apply to the cleanup machinery. |
| **Stub preservation** | **Met:** original task test names retained and unignored; only M2S1-09 stubs remain ignored. |
| **Scope and frozen declarations** | **Met:** changes outside owned implementation paths are the accepted CR-30/31 edits, approved primitives, or documents already on `dev`. |
| **Handoff accuracy** | **Needs correction:** its general safety/proof claims exceed what the code establishes, as detailed above. Its disclosure that macOS has never run is clear. |

## Earlier findings

Not applicable: round 1.

## Checked and fine

- Clippy passed for all `atrium-host` targets with `-D warnings`, offline, using the requested toolchain and target directory.
- All 25 PTY integration tests and both task supervision tests passed.
- The full suite encountered an unchanged lifecycle test’s sandbox ownership assumption: `/usr` appeared owned by uid 65534. Excluding that single test, the remaining suite passed; eight M2S1-09 tests remained ignored.
- Linux’s `F_SETOWN` test itself is sound as a sufficient emptiness check: it resolves the number through the caller’s pid namespace, and the kernel retains the number while pid/group/session associations remain. The findings concern how that proof is combined with enumeration and signalling. See Linux’s [fcntl implementation](https://github.com/torvalds/linux/blob/v6.18/fs/fcntl.c#L142) and [pid lifetime implementation](https://github.com/torvalds/linux/blob/v6.18/kernel/pid.c#L329).
- Child setup contains no evident allocation or locking; descriptor protection preserves the spawn error pipe. macOS’s `proc_pidinfo` wrapper is a thin syscall wrapper by [source inspection](https://github.com/apple-oss-distributions/xnu/blob/main/libsyscall/wrappers/libproc/libproc.c#L94).
- No tracked files were edited, created or deleted; no commit was made.
