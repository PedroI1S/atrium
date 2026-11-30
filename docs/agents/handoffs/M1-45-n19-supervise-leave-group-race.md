# Handoff: M1-45-n19-supervise-leave-group-race

Branch: `agent/sonnet/M1-45-n19-supervise-leave-group-race` (Claude Sonnet 5.5)

## Summary

- **Classification:** two races in the test, not in `src/`. `spawn_group`'s check (`identity.pgid == pid`) is right and untouched.
- **Fix:** test-side only, in `crates/atrium-host/tests/supervise.rs`. No change to `src/`, to any public item or to any contract.
- **Checks run (D-123):** `cargo fmt --all` and `cargo check -p atrium-host --tests` are clean, 0 warnings, on Linux. No test was run. macOS was not built here; see "Both platforms" below.

## Cause

Both failures are in `terminate_blocking_kills_a_leader_that_left_its_group`, at two ends of the same test.

### Linux (rodrigo, 2026-11-26): the helper left too early

- The helper `helper_leader_leaves_its_group` called `setpgid(0, new_pgid)` as soon as it started.
- `spawn_group` (`src/supervise.rs`) spawns the child as its own group's leader, then reads its identity and refuses it unless `identity.pgid == pid`.
- Under heavy CPU oversubscription the helper (a fresh process that has already `exec`ed) can run `setpgid` before the parent's `spawn_group` reads the identity. `spawn_group` then correctly returned `spawned child 3467031 has pgid 3467033, expected 3467031` and the test panicked at `spawn_group(...).expect(...)`.
- Not proven by a log of the interleaving (the failure was 1 of 100 and only the error text was kept); it is the only path in the code that produces that exact error for this helper.

### macOS (Pedro, 2026-11-25): the old group disappears a moment later

- `wait_until_left` asserted `!group_exists(old_pgid)` once, right after the helper printed `LEFT <pgid>` and `identify` showed the leader in its new group.
- `group_exists` is `kill(-old_pgid, 0)`. The suspected cause (from N19; not reproduced or proven here) is that XNU frees the old process group after the leader's `setpgid` returns, so `kill(-old_pgid, 0)` can still find the group for a moment. The single assert raced it and failed at `supervise.rs:964`.
- On Linux the old group is gone as soon as `setpgid` returns (the leader was its only member), so this end of the race did not show there.

## What changed (`crates/atrium-host/tests/supervise.rs`)

1. **`helper_leader_leaves_its_group` waits for a start byte.**
   - After the env-var guard, and before it spawns its group-maker child and calls `setpgid`, it does `read_exact` of one byte from stdin.
   - EOF (the test died without sending) fails the helper with `helper: read the start byte from stdin`; it does not proceed.
   - The doc comment explains the byte.
2. **`leave_group_command` spawns the helper with `stdin(Stdio::piped())`** (was `Stdio::null()`).
3. **`wait_until_left` sends the byte.** It is called only after `spawn_group` returned in both callers. It takes `sup.child.stdin`, writes one byte (`g`), flushes and drops the pipe. Only then it reads stdout up to `LEFT <pgid>`. So `spawn_group`'s check always sees a child that still leads its own group.
4. **`wait_until_left` polls for the old group.** The single `assert!(!group_exists(old_pgid))` is now a loop: while `group_exists(old_pgid)`, fail if 2 s have passed (`OLD_GROUP_GONE_TIMEOUT`), else `tokio::time::sleep(10 ms)` (`OLD_GROUP_GONE_POLL`). The failure message names the old group, the timeout, the leader pid and the new group. The earlier checks are kept: `new_pgid != old_pgid`, and the live leader's `pgid == new_pgid`.

No sleep is used as synchronisation: the stdin byte orders the helper after `spawn_group`; the bounded 10 ms poll waits on the observable condition (`group_exists`) with a deadline.

### Other helpers in the file

I checked every `setpgid`/`setsid`/`process_group`/`current_exe`/`exit` in the file:

- `setpgid` appears only in `helper_leader_leaves_its_group`. There is no `setsid` call (only a comment).
- `leave_group_command` has exactly two callers, both through `wait_until_left`: `terminate_kills_a_leader_that_left_its_group` and `terminate_blocking_kills_a_leader_that_left_its_group`.
- The `/bin/sh -c "exit 0"` / `"exit 3"` leaders (`fast_exiting_process_records_identity_and_terminates_cleanly`, `terminate_blocking_with_only_the_zombie_leader_in_the_group`, `terminate_blocking_handles_macos_mid_exit_eperm`, `terminate_handles_macos_mid_exit_eperm`) exit on their own right after start by design. They do not change their group, so `spawn_group`'s pgid check cannot trip on them, and `spawn_group` has an explicit path for a child that has already exited. The fast exit is what they exercise, so a start signal would defeat them. Left unchanged.
- `kill_recorded_kills_matching_live_orphan_group` (the `ATRIUM_SUPERVISE_ORPHAN_HELPER` helper) and the Linux `leader_exited` helper do not go through `spawn_group` and do not change group. Left unchanged.

## Tests that use the changed helpers and what they still assert

Both go through `leave_group_command()` and `wait_until_left()`; the only difference in what they see is that the helper starts on the byte and the old-group check is bounded.

- `terminate_kills_a_leader_that_left_its_group` (async, `terminate`):
  - `wait_until_left` returns the new pgid (different from the old one, leader live in the new group, old group gone within 2 s);
  - `terminate(&mut sup, Duration::ZERO)` returns within 10 s and `started.elapsed() < 5 s`;
  - `term.killed`, `term.exit_code == None`;
  - the leader pid is gone, the old group is gone, the new group is gone.
- `terminate_blocking_kills_a_leader_that_left_its_group` (sync, `terminate_blocking` on a worker thread; the N19 test):
  - the same `wait_until_left` checks;
  - `terminate_blocking` returns within 10 s on the worker thread (else the leader is killed and the test fails) and `started.elapsed() < 5 s`;
  - `reaped` (tokio `Child` records the leader as reaped), `term.killed`, `term.exit_code == None`;
  - the leader pid is gone, the old group is gone, the new group is gone.

Their final asserts are untouched (`assert!(!group_exists(old_pgid))`, `assert!(!group_exists(new_pgid))`): the old group had to be gone before `terminate*` ran, so these still pin that both groups are gone afterwards.

## Both platforms

- `helper_leader_leaves_its_group` and the changes use only `std::io::Read`, `libc::setpgid`, `tokio::io::AsyncWriteExt` (already imported) and `tokio::time::sleep` (the runtime has `enable_all()`/`#[tokio::test]` time). No `cfg(target_os = ...)` block was added or touched. The `cfg` blocks nearby (`exited_unreaped`, `wait_for_zombie_only_group`, `wait_for_mid_exit_eperm_group`, `leader_exited`) are not in the changed code.
- The Linux build was checked here. macOS compiles the same code path; the orchestrator's clippy/test run on Linux does not cover it, so Pedro's macOS run is the confirmation (below).

## Verification commands for the orchestrator

All run from the worktree, one build folder. For fish, wrap in `env`/`bash -lc` as shown; none uses `$(...)` in fish.

- Format, workspace clippy, tests:
  - `cargo fmt --all -- --check`
  - `cargo clippy --workspace --all-targets -- -D warnings`
  - `cargo test --workspace --no-fail-fast`
- Confirm the name matches exactly one test:
  - `cargo test -p atrium-host --test supervise -- --exact terminate_blocking_kills_a_leader_that_left_its_group --list` must list 1 test (the helper `helper_leader_leaves_its_group` has a different name, and `--exact` does not match `terminate_kills_a_leader_that_left_its_group`).
- The test, 100 times, quiet:
  - `bash -c 'for i in $(seq 100); do cargo test -p atrium-host --test supervise -- --exact terminate_blocking_kills_a_leader_that_left_its_group || exit 1; done'` (build once first so the loop only runs the test; or run the built binary `target/debug/deps/supervise-<hash>` directly with the same `--exact` argument).
- The test, 100 times, with the CPU oversubscribed (16 busy loops on 4 cores, as in the Linux failure): start the loops, run the same loop, then stop the loops (`pkill -f` your own loop script, nothing else).
- The sibling test, same loops: `--exact terminate_kills_a_leader_that_left_its_group`.
- Pedro repeats the 100 of 100 on macOS on his shift.

## Not done / follow-ups

- Nothing open in this task. The macOS explanation (XNU frees the old group after `setpgid` returns) is still a suspicion, not proven; the bounded poll makes the test correct whichever way the old group goes away, and its failure message now says how long it waited.
