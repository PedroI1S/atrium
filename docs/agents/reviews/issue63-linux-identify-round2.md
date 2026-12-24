# issue63-linux-identify review, round 2 (Neon)

## Verdict

**approve**

All three findings from [issue63-linux-identify-round1.md](../../../docs/agents/reviews/issue63-linux-identify-round1.md) are cleanly fixed, no new issues were introduced by the rework (`76aa6379..HEAD`), and the full diff against `origin/dev` satisfies every requirement in [issue63-linux-identify.md](../../../docs/agents/briefs/issue63-linux-identify.md).

## Findings

None.

## Already on dev

- **`platform_zombie_timings` on Linux** ([supervise.rs](../../../crates/atrium-host/src/supervise.rs#L1887-L1893)) reads `/proc/<pid>/stat` without confirming afterwards via `waitid(WNOWAIT)` (or `ppid`) that `pid` is still this process's unreaped child, unlike macOS's `macos_zombie_timings_with` and #54's `spawned_exit_confirmed`.
- **macOS `resolve_spawn_executable`** ([supervise.rs](../../../crates/atrium-host/src/supervise.rs#L834-L839)) still checks `is_file()` without execute bits, ignores `cwd` for relative `PATH` entries, and falls back to this process's `PATH` on `Unset` (kept unchanged per brief point 5).
- **Non-UTF-8 `comm` in `read_linux_stat`** ([supervise.rs](../../../crates/atrium-host/src/supervise.rs#L1471-L1483)) fails closed with `InvalidData` because `/proc/<pid>/stat` is read with `read_to_string`.
- **`env_clear()` without a new `PATH` in `spawn_recorded`** ([supervise.rs](../../../crates/atrium-host/src/supervise.rs#L801-L810)) maps to `ChildPath::Inherited` because `Command::get_env_clear` is unstable (no production caller does this; `Pty::spawn` goes through `identify_shell`, which explicitly passes `ChildPath::Unset`).
- **`ESRCH` during non-leader `exec` (`de_thread`)** in `read_linux_stat` ([supervise.rs](../../../crates/atrium-host/src/supervise.rs#L1475-L1479)) is still mapped directly to `Ok(None)` without re-reading (pre-existing; #63 addresses `pgrp == -1`).

## Checked and fine

- **Round 1 rework ([leader_exited.rs](../../../crates/atrium-host/tests/leader_exited.rs#L1-L168), [issue63-linux-identify.md](../../../docs/agents/handoffs/issue63-linux-identify.md#L21)):**
  - *No vacuous pass:* [leader_exited.rs](../../../crates/atrium-host/tests/leader_exited.rs#L144-L167) polls `relay.look()` until `relay.leader().0 == 'Z'` (10 s deadline), runs `LOOKS = 200` looks while the leader is `'Z'` checking `live.executable == helper`, verifies post-loop `state == 'Z'` and `threads > 1` (field index verified: `next()` is field 3, `nth(16)` is field 20), and asserts `identified > LOOKS / 2`.
  - *Isolation & cleanup:* Moved into its own integration test file so `RELAY_HELPER`'s TID churn never runs alongside `wait_group_exited` tests in [supervise.rs](../../../crates/atrium-host/tests/supervise.rs) (which now has zero diff from `origin/dev`). `Relay::drop` ([leader_exited.rs](../../../crates/atrium-host/tests/leader_exited.rs#L122-L130)) kills `-pid` strictly before `self.0.wait()` while the child is unreaped, and `Dir` drops only after the loop, leaving no process or temp directory behind. `RELAY_HELPER` drops each `JoinHandle` immediately so worker pthreads detach and don't accumulate.
  - *Bounds & docs:* The handoff's spawn bound (~60 ms non-vfork, ~110 ms with `VFORK_EXEC_POLL`), `identify` bound (~10 ms via `EXE_LOOKS = 10` plus up to `STAT_READS = 8` unpaused stat reads), `kill_recorded` bound (~10 ms added to `GROUP_DRAIN_TIMEOUT` of 2 s), test names, and round 2 notes all match the code.
- **Brief points 1–5 & strictness ([supervise.rs](../../../crates/atrium-host/src/supervise.rs)):**
  - `judge_exe_read`, `can_wait_for_spawned_exit`, `spawned_exit_confirmed`, and `kill_recorded` are unchanged.
  - In `look_at_exe` ([supervise.rs](../../../crates/atrium-host/src/supervise.rs#L1529-L1563)) and `look_again_for_exe` ([supervise.rs](../../../crates/atrium-host/src/supervise.rs#L1574-L1588)), PID reuse, group changes, and process exit fail closed; a thread's `exe` is accepted only when `own` returned `NotFound` and `after` is the same `(start_time, pgid)` with `after.num_threads > 1` (discarding thread links from dying processes and across non-leader `exec` / `de_thread` where `num_threads` drops to `1`).
  - `parse_linux_proc_stat` ([supervise.rs](../../../crates/atrium-host/src/supervise.rs#L1347-L1395)) maps only exact `"-1"` (after validating `flags`, `num_threads`, and `start_time`) to `Ok(None)`, and `linux_stat_with` ([supervise.rs](../../../crates/atrium-host/src/supervise.rs#L1409-L1424)) re-reads up to 8 times before returning `WouldBlock`.
  - `ChildPath`, `linux_search_path`, `LIBC_DEFAULT_PATH`, `first_in_path`, and `can_execute` match std 1.99.1 / glibc / musl `execvp` + `faccessat(..., X_OK, AT_EACCESS)` semantics on Linux while preserving macOS behavior identically.
- **Linux compilation, lints & owned paths:** All Linux-only code and tests in [supervise.rs](../../../crates/atrium-host/src/supervise.rs) and [leader_exited.rs](../../../crates/atrium-host/tests/leader_exited.rs) have valid imports, types, `libc` 0.2 items, `// SAFETY:` comments (`undocumented_unsafe_blocks = "deny"`), edition 2024 syntax, and `-D warnings`-clean structure. Only owned paths (plus the orchestrator's brief and round 1 review) are touched in `origin/dev...HEAD`.
