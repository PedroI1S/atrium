<!-- Reviewer: Claude Opus 5.5, read-only (D-249). Round 5 = agent/orchestrator/M2S1-host-primitives 5eca849. 2026-12-13. -->

# M2S1-host-primitives review, round 5

Reviewed `5eca849` against `dev`. Round 5's own change is `git diff 5e6a489..HEAD`.

## Verdict

**request changes**. Round 4's findings 2, 3 and 4 are fixed. Finding 1 is only partly fixed: my reproduction still gets `Dead` for a group whose member is alive, through two other paths of the same `exec` race. My round 4 report named only the group `-1` path, so its suggested fix was incomplete. I tried a small fix for both remaining paths in a scratch copy, and the false results stopped. No tracked file was changed.

## Findings

1. **Minor: `crates/atrium-host/src/supervise.rs:1196` and `:1146-1148`. A living member that calls `exec` from a non-leader thread can still be taken for dead, so `wait_group_exited` can return early.** During such an `exec` the old leader task is released and the calling thread takes over the pid. No process starts, so the `processes` count doesn't move. Group `-1` is now doubt, but two other views of the same moment are not:
   - **State `X` with the real group (line 1196).** The kernel marks the old leader `X` before it detaches it from the group. The read then gives, for example, `3 (exe) X 1 3 … 2 …`: state `X`, the right group, two threads. `may_be_living_member` treats every `X` as dead. The unit test row `(b"sh", "X", "42", 1, false)` at line 1407 asserts that rule.
   - **`ENOENT` or `ESRCH` for a living pid (lines 1146-1148).** If this is the first time that `/proc` entry is looked up, the lookup can bind to the old leader task. The open or read then fails although the pid is alive, and the scan skips it as gone.

   **Reproduced** by looping the real `platform_look_at_group` for 60 s in a pid namespace, on a living group whose one member keeps re-executing itself from a second thread:

   | Setup | `Dead` | `Alive` | `Dead` with the fix below (two runs) |
   |---|---|---|---|
   | Normal `/proc` | 11 | 318,292 | 0 of 270,565 and 0 of 219,803 |
   | Fresh `/proc` mount per look, so every lookup is a first one | 177 | 152,855 | 0 of 114,122 and 0 of 108,991 |

   An instrumented run showed the cause of each false result. With the normal `/proc`, every one was the `X` case. With fresh mounts, 127 of 130 were `ESRCH` or `ENOENT`, and the rest were `X`. I only saw the second path with fresh mounts. On a real system it needs the race to hit a process's first lookup, so it is rarer still.

   **Concrete case:** the same as in round 4. A descendant that `exec`s off its main thread during the grace period is killed by `terminate(ZERO)` before `CHECK_KILL_GRACE`. It is rare, but the contract says "never early", and the proof comment at lines 1199-1202 ("the scan saw it or had a doubt about its pid") is not true yet.

   **Fix:**
   - For a process in the group, count only `Z` with at most one thread as dead. Treat `X` as doubt, and change the test row at line 1407.
   - On `ENOENT` or `ESRCH`, read `/proc/<pid>/stat` once more and treat a successful read as doubt. One retry is enough: this `exec` ends all the process's other threads, so a second one needs a new thread, which moves the count.

## Requirements

- **CR-29 / §3.5 declarations: met.** Signatures are unchanged. The contract line now says the wait can be "late or never when it can't be sure", which matches the code.
- **`CancelToken`: met.** Both `cancel_token_tests` pass.
- **`wait_exited` reports code and signal: met on Linux, and on macOS by reading.** `wait_exited_gives_the_same_exit_code_as_terminate` covers -1, 0x01000000 and 0x0203, each asked twice.
- **Nothing reaps the leader (S13): met.** `wait_exited_reports_the_exit_and_leaves_the_leader_to_terminate` proves it.
- **Waits are safe to drop: met.** The timeout tests terminate normally afterwards.
- **`request_stop`: met on Linux, and on macOS by reading.**
- **`wait_group_exited`, "never early; doubt counts as alive": not met on Linux (finding 1).** On macOS it is met by reading.
- **M2S1-03 requirement 7: the API is sufficient.** The grace period has only the gap in finding 1.
- **M2S1-02 API sufficiency: met by inspection.**
- **M1 behaviour preserved: met.** `terminate`, `terminate_blocking` and `kill_recorded` are unchanged.
- **Stubs and scope: met.** Both `m2s1_supervise.rs` stubs are still ignored for M2S1-04. Only the four CR-29 files changed.

## Earlier findings

- **Round 4, 1 (`exec` from a non-leader thread): partly fixed.** Group `-1` is now doubt; finding 1 above covers what remains.
- **Round 4, 2 (`hidepid`): fixed.** I re-ran the reproduction with a living non-dumpable member. With `hidepid` at 0, 1 and 2, the wait now lasts until the caller's deadline. Before, 1 gave `PermissionDenied` and 2 gave `Ok(())`.
- **Round 4, 3 (macOS exit code): fixed by reading.** `& 0xff` drops the byte XNU adds on the first call.
- **Round 4, 4 (macOS leader that left its group): fixed by reading.** `errno` is cleared first, libproc returns 0 for both cases, and only a failure sets `errno`. The new leave-group test passes on Linux.
- **Round 3, 1 (chain test): still fixed.** The test is unchanged since I checked it by mutation in round 4.
- **Rounds 1 and 2: still fixed**, apart from the "never early" gap in finding 1.

## Checked and fine

- **`hidepid` detection:** It reads the right `mountinfo` fields and handles both the numeric and the named forms. If `/proc/stat` or `mountinfo` can't be read, that counts as doubt.
- **Group `-1` as doubt:** It is transient, because a reaped process leaves `/proc`. It can delay the wait but not block it for good.
- **macOS listing during `exec`:** XNU swaps the old and new process under the same list lock that the listing holds, so the Linux race has no counterpart there.
- **`unsafe` blocks:** No soundness defect found. The new `__error()` write is to the calling thread's own `errno`.
- **Considered, not counted:** A process outside the group that joins it during a scan, just as the last member leaves, could also be missed. I could only construct this deliberately, and I did not run it. Such a process was outside the group when it was read, and the caller gets the same result if the group really empties a moment before it joins.
- **Gates:** Clippy with `--all-targets -- -D warnings`, formatting and whitespace checks are clean. The full `atrium-host` run gave 71 passed, 0 failed, 16 ignored.
- **Not run:** I ran nothing for macOS. The `aarch64-apple-darwin` clippy result is yours; that target isn't installed for the toolchain I used.
