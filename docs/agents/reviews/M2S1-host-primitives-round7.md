<!-- Reviewer: Claude Opus 5.5, read-only (D-249). Round 7 = agent/orchestrator/M2S1-host-primitives 52b36eb. 2026-12-13. -->

# M2S1-host-primitives review, round 7

Reviewed `52b36eb` against `dev`. Round 7's own change is `git diff 35ce6b6..HEAD`.

## Verdict

**approve**. All three round 6 findings are fixed, and I found no new defect in the change or on the branch. The round changes only `supervise.rs`, its tests and three contract lines. No tracked file was changed.

**One thing to follow up outside this branch:** the sentence at the top of `crates/atrium-git/src/lib.rs` is not fixed on M2S1-02's branch yet. At `f06accb`, line 7 still says `spawn_group`, and that worktree has no uncommitted change to the file. Its `runner.rs` already calls `spawn_recorded`, so only the comment is out of date.

## Findings

None.

## Requirements

- **CR-29 declarations: met.** Signatures match §3.5 and are unchanged this round.
- **CR-33: met.** `Verified` is now given only for errors that come before the process exists. `spawn_group` keeps its signature and errors.
- **`CancelToken`: met.** Both `cancel_token_tests` pass.
- **`wait_exited` reports code and signal: met on Linux, and on macOS by reading.**
- **Nothing reaps the leader (S13), and waits are safe to drop: met.**
- **`request_stop`: met on Linux, and on macOS by reading.**
- **`wait_group_exited`, "never early; doubt counts as alive": met on Linux, and on macOS by reading.**
- **M2S1-03 requirement 7 and M2S1-02: the API is sufficient.**
- **M1 behaviour preserved: met.** `terminate`, `terminate_blocking` and `kill_recorded` are unchanged.
- **Stubs and scope: met.** Both `m2s1_supervise.rs` stubs are still ignored, and the branch still touches only its four files.

## Earlier findings

- **Round 6, 1 (last pid from another namespace): fixed.** I re-ran the simulated mount against the real `platform_look_at_group`. For the fallback, I forced the code to skip `ns_last_pid` in a scratch copy.

  | `/proc/loadavg` | Source used | Group | `Dead` | `Alive` |
  |---|---|---|---|---|
  | Outer namespace's | `ns_last_pid` | living lineage | 0 | 11,850 |
  | Outer namespace's | none (doubt) | living lineage | 0 | 46,218 |
  | Outer namespace's | `ns_last_pid` | dead | 558 | 0 |
  | Outer namespace's | none (doubt) | dead | 0 | 2,706 |
  | Own | `loadavg` | living lineage | 0 | 18,253 |
  | Own | `loadavg` | dead | 1,376 | 0 |

  In round 6 the first case gave 1,251 false `Dead` results. The fourth row is the intended doubt: the wait then lasts until the caller's deadline.
- **Round 6, 2 (`Verified` with a process running): fixed.** Errors without an errno are now `Unverified`, except `InvalidInput`. `spawn_recorded_says_when_a_process_may_be_left` covers the dropped runtime, and the unit test uses a real NUL-byte error.
- **Round 6, 3 (contract lines): fixed.** Lines 305, 334 and 721 and the comment on `ProcessRecorder::clear` now agree with CR-33.
- **Round 5, 1 (`exec` from a non-leader thread): still fixed.** 34,740 looks, none `Dead`.
- **Rounds 1 to 4: still fixed.** That code is unchanged.

## Checked and fine

- **`ns_last_pid`:** The kernel takes it from the reader's own pid namespace and the same counter as `loadavg`, so the round 6 proof carries over unchanged.
- **Choosing the source:** It is chosen once per look, so one look never mixes the two. If the `ns_last_pid` check fails, the code falls back to `loadavg`, and that is safe.
- **`mountinfo` check:** It reads the mount point field, and the test uses an lxcfs-style line.
- **Errors without an errno:** I found no other such error that std gives before the process starts. If one exists, it would count as doubt, which is the safe side.
- **Gates:** Clippy with `--all-targets -- -D warnings`, formatting and whitespace checks are clean. The full `atrium-host` run gave 78 passed, 0 failed, 16 ignored.
- **Probes:** All used the reaping init, the process cap and time limits. The host stayed at about 400 to 600 tasks, and no probe process is left.
- **Not run:** real lxcfs, and anything for macOS.
