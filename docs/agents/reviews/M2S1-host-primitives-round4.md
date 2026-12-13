<!-- Reviewer: Claude Opus 5.5, fresh read-only session (D-249). Round 4 = agent/orchestrator/M2S1-host-primitives 5e6a489. 2026-12-13. -->

# M2S1-host-primitives review, round 4

Reviewed `5e6a489` against `dev` (merge base `7312cb6`).

## Verdict

**request changes**. Round 3's finding is fixed: the chain test now fails when `wait_group_exited` returns early. The whole-branch pass found four defects the earlier rounds missed. Two break "never early" or "doubt counts as alive" on Linux, and I reproduced both. Two are wrong results on macOS, found by reading the XNU and libproc sources. No tracked file was changed.

## Findings

1. **Minor: `crates/atrium-host/src/supervise.rs:1153` and `:1161-1163`. A member that calls `exec` from a non-leader thread can be missed, so the wait returns early.**
   - **Problem:** The proof assumes that if no process started, the scan saw every living member. That is false during such an `exec`. The kernel swaps the calling thread into the process's pid and releases the old leader task. A reader already holding the old task gets `Z` or `X` with group `-1` for a pid that is still alive. `is_living_member` takes `-1` as "not a member". `exec` doesn't advance `processes`, so the second count matches and the look returns `Dead`.
   - **Reproduced:** In a scratch copy I looped the real `platform_look_at_group` on a living group whose one member keeps re-executing itself from a second thread.
     - In a small pid namespace, 61 of about 617,000 looks returned `Dead`.
     - On the host's full `/proc`, none of about 75,000 did.
     - A separate C reader on the host's `/proc`, checking only that pid, misread it 14 times in 419,000 reads with the count unchanged.
   - **Concrete case:** A check's descendant is a multi-threaded launcher that `exec`s off its main thread (Go's `syscall.Exec` can). It does so during the grace period, `wait_group_exited` returns, and `terminate(ZERO)` kills it before `CHECK_KILL_GRACE`. This is rare, but the contract says "never early".
   - **Fix:** Treat group `-1` as doubt. Open `/proc/<pid>/stat` again until it is gone or shows a real group, or return `Unsure`. Correct the proof comment. `living_members_are_told_apart_in_any_stat` currently asserts that `-1` means "not living", so change it too.

2. **Minor: `crates/atrium-host/src/supervise.rs:1115-1128`. A `/proc` mounted with `hidepid` breaks the wait in both directions.**
   - **`hidepid=1`:** Reading any process the daemon can't inspect, such as pid 1, gives `EPERM`, and line 1128 returns it as an error. `wait_group_exited` therefore fails whenever the scan reaches such a process before a living member. In a namespace with `hidepid=1` it returned `PermissionDenied` with a member alive. Three of the new tests also fail there: the grace, ignores-`SIGTERM` and chain tests. Every timed-out check would lose its grace period or hit an error path.
   - **`hidepid=2`:** Hidden processes are missing from the listing, so a living member can be invisible. With a same-user, non-dumpable member (`PR_SET_DUMPABLE` 0) alive, `wait_group_exited` returned `Ok(())`. A setuid descendant such as `sudo` should be hidden the same way.
   - **Contract:** Both cases break "doubt counts as alive".
   - **Fix:** Count an unreadable entry as doubt, not an error. Return `Dead` only if the scan could see other users' processes, for example if `/proc/1/stat` is readable. Otherwise return `Unsure` and let the caller's deadline decide. Add a test for the unreadable case.

3. **Minor: `crates/atrium-host/src/supervise.rs:603` and `:620`. On macOS `wait_exited` can report a wrong exit code, and a different one on the next call.** By reading; not run on a Mac.
   - **Problem:** XNU's `waitid` returns more than the 8-bit status. `exit()` saves the top byte of its argument in `p_xhighbits`. `waitid` ORs that byte into `si_status` and then clears it, even with `WNOWAIT` (`bsd/kern/kern_exit.c:1482`, `:3255-3256`).
   - **Concrete case:** The leader calls `exit(-1)`, which is common in C programs, and `sh -c prog` can `exec` the program as the leader. The first `wait_exited` gives `Some(-16776961)`. A second call gives `Some(255)`, and so does `terminate`. Requirement 7 of M2S1-03 tells the runner to take the code from `wait_exited`, so the check records the wrong one. `exit(0x01000000)` is reported as 16777216, although its ordinary status is 0.
   - **Fix:** Use `si_status & 0xff` for `CLD_EXITED`. Add an `exit(-1)` case that looks twice and compares with `terminate`. It must call `exit` directly, because a shell may mask the value.

4. **Minor: `crates/atrium-host/src/supervise.rs:862-865`. On macOS `wait_group_exited` fails when the leader has left its group.** By reading; not run on a Mac.
   - **Problem:** The comment "The unreaped leader is always listed" is wrong. `proc_listpids(PROC_PGRP_ONLY)` filters on each process's current group. M1 explicitly supports a leader that moved itself with `setpgid` (`kill_leader_while_unreaped`, and the test `terminate_kills_a_leader_that_left_its_group`).
   - **Concrete case:** Such a leader exits and its original group is empty. The call succeeds with 0 bytes, and the code returns `Err(last_os_error())`. That errno is stale, because a successful call doesn't set it. The contract promises `Ok` when no member is alive, and Linux returns that.
   - **Fix:** Clear `errno` before the call. Treat 0 bytes with `errno` still 0 as an empty group, and return an error only when `errno` was set. Add a test using the existing leave-group helper.

## Requirements

- **CR-29 / §3.5 declarations: met.** `LeaderExit`, `wait_exited`, `request_stop` and `wait_group_exited` match the contract (`supervise.rs:154-230`).
- **`CancelToken` (shared, sticky, repeatable, wakes every waiter): met.** See `supervise.rs:1220-1232`; both `cancel_token_tests` pass.
- **`wait_exited` reports code and signal: met on Linux, not on macOS (finding 3).** `wait_exited_reports_the_exit_and_leaves_the_leader_to_terminate` covers 0, 7 and SIGKILL, each looked at twice.
- **Nothing reaps the leader (S13): met.** The same test checks that the pid exists before `terminate` and that all three calls are refused after it.
- **Waits are safe to drop: met.** They hold no cleanup state, and the timeout tests terminate normally afterwards.
- **`request_stop` signals the group and accepts an exited one: met on Linux.** `a_descendant_that_outlives_the_leader_gets_the_grace_period` proves it. The macOS `EPERM` branch is sound by reading.
- **`wait_group_exited`, "no member alive; never early; doubt counts as alive": not met.** See findings 1, 2 and 4.
- **M2S1-03 requirement 7: the API is sufficient.** The grace period is incomplete because of findings 1 and 2, and the exit code because of finding 3.
- **M2S1-02 API sufficiency: met by inspection.**
- **M1 behaviour preserved: met.** `terminate`, `terminate_blocking` and `kill_recorded` are unchanged, and `peek_exited` keeps its result and errors.
- **Stubs: met.** None was renamed or weakened, and both `m2s1_supervise.rs` stubs are still ignored for M2S1-04.
- **Scope: met.** Four files changed, all within CR-29, and no unrelated frozen declaration was altered.

## Earlier findings

- **Round 3, 1 (chain test could pass despite an early return): fixed.** I ran two mutations in a scratch copy, three times each, and the test failed every time with "ended in the middle of the chain". One waited only for the leader; the other treated `Unsure` as `Dead`. Unmutated, it passed three out of three.
- **Round 2, 1 (two empty scans prove nothing): fixed for the fork handoff it described.** Finding 1 is a different hole in the new proof.
- **Round 1, 1 to 4: still fixed.** These were the group grace period, macOS `EPERM`, test proof and guard cleanup.

## Checked and fine

- **Round 4's diff:** It only changes the test. The temp folder is removed on drop, and on failure the script's group is killed only while its leader is unreaped.
- **macOS listing:** XNU walks live processes and then zombies under one lock, and a full buffer counts as alive. The proof holds while the leader is still in its group.
- **`unsafe` blocks:** I found no soundness defect. `siginfo_t` is zero-initialised and the pid buffer size is right.
- **Concurrent waits:** They use `WNOWAIT`, and borrowing rules out a `terminate` at the same time.
- **Gates:** Clippy with `--all-targets -- -D warnings` is clean. The full `atrium-host` test run gave 67 passed, 0 failed, 16 ignored, including the `/usr` ownership test that failed in earlier reviewers' environments.
- **Merge with `dev`:** `docs/agents/change-requests.md` has a text conflict to resolve at merge. The contract file merges cleanly. I don't count this as a finding.
- **Not run:** nothing was compiled or run for macOS, because no macOS target is installed here.
