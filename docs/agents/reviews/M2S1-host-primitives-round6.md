<!-- Reviewer: Claude Opus 5.5, read-only (D-249). Round 6 = agent/orchestrator/M2S1-host-primitives 35ce6b6. 2026-12-13. -->

# M2S1-host-primitives review, round 6

Reviewed `35ce6b6` against `dev`. Round 6's own change is `git diff 5eca849..HEAD`.

## Verdict

**request changes**. Round 5's finding is fixed, and the new proof holds for every case I tried, as long as `/proc/loadavg` describes the daemon's own pid namespace. In LXC-style containers it doesn't, and the wait can then return early (finding 1). `spawn_recorded` can also say `Verified` while the process is running (finding 2). No tracked file was changed.

**My probes disrupted the host.** My first lineage runs had no reaping pid 1, so they filled the pid table and made your verification fail. I stopped them and discarded those results. All lineage and `exec` figures below come from new, time-limited runs with a reaping init and a process cap. No probe process is left.

## Findings

1. **Minor: `crates/atrium-host/src/supervise.rs:1250`, with the checks at `:1296` and `:1307`. `last_pid` can come from another pid namespace, and then a living group is reported dead.**
   - **Problem:** The proof needs pids from `/proc/loadavg` to be comparable with the pids in `/proc`. `proc_shows_our_pids` checks only the `/proc` mount itself. LXC's lxcfs hook bind-mounts its own files over `/proc/*`, including `loadavg`. By default lxcfs passes through the host's file, so the last pid is the host's. With its load option on, it gives the highest pid in the container's cgroup instead. Either way the follow-up looks at pids that mean nothing here, finds them gone, and returns `Dead`.
   - **Reproduced by simulation:** I bind-mounted a file that mirrored the outer namespace's `loadavg` over `/proc/loadavg`, then ran the real `platform_look_at_group` on an endless fork-and-exit lineage. I did not run real lxcfs.

     | `/proc/loadavg` | `Dead` | `Alive` |
     |---|---|---|
     | Own namespace (4 runs) | 0 | 134,308 |
     | Outer namespace (2 runs) | 1,251 | 64,143 |

   - **Concrete case:** The daemon runs in such a container. A check's descendants hand over by forking and exiting during the grace period. The wait returns, and `terminate(ZERO)` kills them before `CHECK_KILL_GRACE`.
   - **Fix:** Read `/proc/sys/kernel/ns_last_pid`, which gives the reader's own namespace and which lxcfs doesn't cover. Where it is missing, use `loadavg` only if `mountinfo` shows nothing mounted on `/proc/loadavg`; otherwise treat the look as doubt. Add a test with such a `mountinfo` line.

2. **Minor: `crates/atrium-host/src/supervise.rs:119-123`. `spawn_recorded` reports `Verified` for a Tokio error that comes after the process exists.**
   - **Problem:** The comment says only `ENOMEM` and `ENOSPC` can mean that. In the locked Tokio 1.54.1, `build_child` runs after the fork and can also fail with errors that carry no errno:
     - "A Tokio 1.x context was found, but it is being shutdown", from registering a pipe or the pidfd;
     - "signal driver gone", on the `SIGCHLD` path that macOS always uses.
   - **Reproduced:** I entered the handle of a runtime that had been dropped and called `spawn_recorded` for `/bin/sleep`, once with a pipe and once without. Both calls returned that shutdown error with `cleanup: Verified`, and both processes were still running afterwards.
   - **Concrete case:** A thread holding a runtime `Handle`, such as a blocking task or a `Drop`, spawns while the daemon shuts down. The caller clears the S13 record although the process runs on. A task on a worker thread shouldn't reach this, because the driver stops after the workers.
   - **Fix:** Return `Unverified` for every error without an errno, except `InvalidInput` (a NUL byte in the command), which comes before the fork. Add the dropped-runtime case as a test.

3. **Nit, contract issue: `docs/contracts/m2-stage1.md:334`, `:721` and `:305`. CR-33 left three contract lines that contradict it.**
   - Lines 334 and 721 (S13, step 2) still tell the runners to use `spawn_group`.
   - Line 305 allows `clear` "only after `terminate` returned a verified-empty group", but CR-33 wants `clear` after a failed spawn with `Verified`.
   - **Concrete case:** An M2S1-02 worker who follows line 334, or the same sentence at the top of `crates/atrium-git/src/lib.rs`, builds the behaviour CR-33 was accepted to remove.
   - **Fix:** Name `spawn_recorded` in those places and add the failed-spawn case to line 305.

## Requirements

- **CR-29 declarations: met.** Signatures match §3.5.
- **CR-33: partly met.** The signature matches, and `spawn_group` keeps its signature and errors. The promise that `Verified` means "no process was started" fails in finding 2.
- **`CancelToken`: met.** Both `cancel_token_tests` pass.
- **`wait_exited` reports code and signal: met on Linux, and on macOS by reading.**
- **Nothing reaps the leader (S13), and waits are safe to drop: met.**
- **`request_stop`: met on Linux, and on macOS by reading.**
- **`wait_group_exited`, "never early": met, except where finding 1 applies.** On macOS it is met by reading.
- **M2S1-03 requirement 7 and M2S1-02: the API is sufficient.**
- **M1 behaviour preserved: met.** `terminate`, `terminate_blocking` and `kill_recorded` are unchanged.
- **Stubs and scope: met.** Both `m2s1_supervise.rs` stubs are still ignored, and only the same four files changed.

## Earlier findings

- **Round 5, 1 (`exec` from a non-leader thread): fixed.** No look returned `Dead`:

  | `exec` reproduction | Looks | `Dead` |
  |---|---|---|
  | Normal `/proc`, 15 s | 52,520 | 0 |
  | Normal `/proc`, 55 s | 132,920 | 0 |
  | Fresh `/proc` mount per look | 29,679 | 0 |
  | With four fork-load workers | 4,808 | 0 |

- **Round 4, 2 to 4 (`hidepid`, macOS exit code, macOS empty group): still fixed.** That code is unchanged.
- **Rounds 1 to 3: still fixed.**

## Checked and fine

- **The proof:** I checked it against how Linux gives out pids, makes a child visible and lists `/proc`, and found no hole within one namespace. Any living member has a forker that the scans or the rising pass must see.
- **"Gone twice with no new pid":** It is sound. An `exec` leaves the process with one thread, so a repeat needs a new pid.
- **The model test:** It is fair to the kernel, and it has teeth. It failed when I removed the second scan, skipped the follow-up, or followed pids in falling order. It still passed when I listed entries one at a time or in pid order.
- **Lineage under load:** With eight fork-load workers, all 2,038 looks at a living lineage said `Alive`.
- **`NSpid` check:** It is right for the `/proc` mount itself. A kernel without pid namespaces would always give doubt, which is safe.
- **Cost of one look at a dead group:**

  | Setup | Mean | Longest |
  |---|---|---|
  | Host, about 145 processes | 2.3 ms | 6.6 ms |
  | Namespace, 9,900 forks/s | 0.8 ms | 2.5 ms |
  | Namespace, 23,700 forks/s | 5.3 ms | 26 ms |
  | Namespace, 34,300 forks/s | 70 ms | 4.3 s |

  Most looks still said `Dead` at every load. A dropped wait leaves its current look running on a blocking thread for that long.
- **Wrap guard, not counted:** `processes` doesn't count forks that fail after taking a pid, such as at a cgroup pid limit. A full pid cycle could in theory pass unnoticed. With `pid_max` at 32,768 that needs thousands of failed forks within one look, usually a few milliseconds. I did not run it.
- **Joining the group from outside, not counted:** This is the same constructed case as in round 5.
- **Gates:** Clippy with `--all-targets -- -D warnings`, formatting and whitespace checks are clean. The full `atrium-host` run gave 76 passed, 0 failed, 16 ignored.
- **Not run:** Nothing was compiled or run for macOS.
