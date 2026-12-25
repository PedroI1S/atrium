# contract-process-identity review, round 1 (Neon)

## Verdict

**request changes**

## Findings

1. **`docs/contracts/m2-stage1.md:293-294` (§3.5) — "`identify` leaves it `None`, so whoever writes a newer `identify` over a record keeps the record's `kernel_id`" reads backwards.**
   - **Concrete case:** With `skip_serializing_if = "Option::is_none"`, "leaves it `None`, so whoever writes … keeps …" reads as though overwriting a record with a newer `identify` automatically preserves the stored `kernel_id`. In fact both [`WorkspaceStore::process_confirm`](../../../crates/atrium-core/src/store/workspaces.rs#L1073-L1079) and [`Store::set_process`](../../../crates/atrium-core/src/store/writer.rs#L482-L496) replace the whole JSON column. Writing an `identify` result over a record (as PR 64's `follow` does) erases `kernel_id` to `None` and silently reverts recovery to the old executable-only rule.
   - **Fix:** State the caller obligation directly in [m2-stage1.md](../../../docs/contracts/m2-stage1.md#L293-L294): "`identify` leaves it `None`; whoever writes a newer `identify` over a record must copy the record's `kernel_id` into it (or the write erases it)."

2. **`docs/contracts/m2-stage1.md:805` (S13) — omits pid, group and start time.**
   - **Concrete case:** S13 says: "A process that has run another program since it was recorded is still the recorded one if its `KernelId` matches (`m1.md` §10)." Read literally, `KernelId` alone would allow recovery to kill in two cases that row 1 of the proposal's table forbids: (a) a recorded process that ran `exec` and left its process group (`setpgid`) still has the same `KernelId` but a different `pgid`; (b) a VM restored to a snapshot keeps `boot` and replays the kernel counter, so another process can receive the same `KernelId` with a different `start_time` (noted in the proposal's "Not covered").
   - **Fix:** Change [m2-stage1.md](../../../docs/contracts/m2-stage1.md#L805) to: "A process that has run another program since it was recorded is still the recorded one if its pid, group, start time and `KernelId` match (`m1.md` §10)."

3. **`docs/agents/decisions/D-P018-recovery-after-exec.md:12` — omits "or boot".**
   - **Concrete case:** Line 12 says "a process with the same pid, group, start time and executable but another number is no longer ended." After a Linux 6.9+ reboot, the `pidfs` inode counter resets along with pids and jiffies-since-boot (`start_time`), so a different process can have the same pid, group, start time, executable **and** `number`, differing only in `boot`. Both [m1.md](../../../docs/contracts/m1.md#L184) and row 5 of the proposal's table refuse on "another number or boot".
   - **Fix:** Change "another number" to "another number or boot" at [D-P018-recovery-after-exec.md](../../../docs/agents/decisions/D-P018-recovery-after-exec.md#L12).

4. **`docs/contracts/m2-stage1.md:294` (§3.5) — omits read failure during spawn.**
   - **Concrete case:** Line 294 says "`None` also in an older record, and where the system has no such number." On a system that does have such a number (64-bit Linux 6.9+ or macOS), if `spawn_recorded` succeeds and `identify_spawned` succeeds, then reading `kernel_id` fails (for instance `EMFILE` on `pidfd_open` or unreadable `boot_id`), this wording leaves open whether `spawn_recorded` should return `Err` (killing the child and returning `SpawnFailure { cleanup: Unverified }`) or `Ok` with `kernel_id: None`. The proposal explicitly specifies "Any failure is `None`, which means today's rule."
   - **Fix:** Change [m2-stage1.md](../../../docs/contracts/m2-stage1.md#L294) to: "`None` also in an older record, where the system has no such number, or when it can't be read."

## For pull request 64

Once `ProcessIdentity.kernel_id` exists and `spawn_group`/`spawn_recorded`/`Pty::spawn` fill it while `identify` leaves it `None`, these places on `origin/agent/astra/M2S1-07a-daemon-workspaces` must change:

- `crates/atrium-daemon/src/workspaces/tests.rs:259-264`: struct literal `ProcessIdentity { … }` needs `kernel_id: None`.
- `crates/atrium-daemon/src/checks/sink.rs:401-434` (`follow`) and `:570`: `identify(pid)` returns `kernel_id: None`, so on macOS and 64-bit Linux 6.9+ `now != known` is true on the first poll even without `exec`, and `store.process_confirm(id, &now)` erases `kernel_id` to `None`. Either copy `now.kernel_id = known.kernel_id.clone()` before comparing/writing, or skip spawning `follow` at `:570` when `identity.kernel_id.is_some()`.
- `crates/atrium-daemon/src/checks/tests.rs:888, 893, 899-903` (`the_row_of_a_check_names_the_program_it_runs_now`):
  - `:888` (`row().await == identify(pid).unwrap()`) and `:893` (`row().await == Some(now)`) will never match while the stored row keeps `kernel_id: Some(...)` and `identify` returns `None`.
  - `:899-903` expects `kill_recorded(&shell)` to return `Cleanup::Unverified`, which becomes `Cleanup::Verified` once `shell` carries `kernel_id` (needs `shell.kernel_id = None` if testing the fallback path, or updating for the new rule).
- `crates/atrium-daemon/tests/m2s1_recovery.rs:124` (`daemon_to_kill`, used by `s13_killed_during_a_check` and `s13_killed_during_check_commit_and_terminal` including `killed_during_a_commit`): `matches!(now, Ok(Some(now)) if now == *row)` compares `identify(row.pid)` (`kernel_id: None`) against the stored row (`kernel_id: Some(...)`), so `recorded` is never written and the tests hang until timeout. Strip `kernel_id` (or compare `(pid, pgid, start_time)` when `row.kernel_id.is_some()`).
- `crates/atrium-daemon/tests/m2s1_workspaces.rs:1158` (`old_git_is_refused_and_overdue_probes_are_reaped`): `.is_none_or(|now| now != identity)` becomes trivially true even if the process is still alive because `now.kernel_id` is `None` and `identity.kernel_id` is `Some(...)`. Compare `(now.pid, now.pgid, now.start_time) != (identity.pid, identity.pgid, identity.start_time)`.

## Already on dev

- **Short TOCTOU window in `kill_recorded`** ([supervise.rs](../../../crates/atrium-host/src/supervise.rs#L467-L471)): between verifying identity and `signal_group(recorded.pgid, SIGKILL)`, the leader can exit and its group id be reused (unchanged from `dev`; noted in the proposal).
- **Pre-existing test comparison detail for #69 (not a contract issue):** [`crates/atrium-host/tests/m2s1_pty.rs`](../../../crates/atrium-host/tests/m2s1_pty.rs) has four `identify` vs `Pty.identity` equality checks that will need `kernel_id` stripped in #69 (lines [786](../../../crates/atrium-host/tests/m2s1_pty.rs#L786), [943](../../../crates/atrium-host/tests/m2s1_pty.rs#L943), [1071](../../../crates/atrium-host/tests/m2s1_pty.rs#L1071), [1310](../../../crates/atrium-host/tests/m2s1_pty.rs#L1310); the proposal only listed the last two).

## Checked and fine

- **[m1.md](../../../docs/contracts/m1.md#L11) and [§10](../../../docs/contracts/m1.md#L184):** covers all six rows of the proposal's table (pid/group/start time required; `KernelId` = number + boot proves identity across `exec`; fallback to executable when absent or unreadable; another number or boot refused even when everything else matches; gone leader still requires an empty group).
- **Persisted records and JSON compatibility ([m2-stage1.md](../../../docs/contracts/m2-stage1.md#L101)):** `KernelId` listed under persisted records without `specta`; `#[serde(default, skip_serializing_if = "Option::is_none")]` keeps `sessions.process`, `processes.identity` and the daemon lock file backwards- and forwards-compatible with no schema migration.
- **S10, S13, S16, `m1.md` §4, and `dev` callers:** leaving `kernel_id: None` in `identify` keeps [`lifecycle.rs`](../../../crates/atrium-host/src/lifecycle.rs#L220-L234), [`peer.rs`](../../../crates/atrium-host/src/peer.rs#L850-L1100) (`verify_app_peer`, `verify_daemon_peer`), and [`upgrade.rs`](../../../app/src-tauri/src/upgrade.rs#L266-L457) unchanged across old and new daemons/apps. [`supervise.rs`](../../../crates/atrium-host/src/supervise.rs#L59-L93) (`spawn_group`/`spawn_recorded`) and [`pty.rs`](../../../crates/atrium-host/src/pty.rs#L253-L265) (`Pty::spawn`, `kill_recorded_session`) match what §3.5 says about them; no other contract section or non-#69 doc/comment contradicts the new rule.
