# contract-process-identity review, round 2 (Neon)

## Verdict

**approve**

## Findings

None. All four findings from [contract-process-identity-round1.md](../../../docs/agents/reviews/contract-process-identity-round1.md) are fixed accurately and without contradiction:

- [m2-stage1.md:293-295](../../../docs/contracts/m2-stage1.md#L293-L295) now states directly that read failure during spawn leaves `kernel_id` as `None` without failing the spawn, that `identify` always leaves it `None`, that overwriting a record with `identify` must copy the record's `kernel_id` (or the write erases it), and that comparing an `identify` result with a record must leave `kernel_id` out.
- [m2-stage1.md:806](../../../docs/contracts/m2-stage1.md#L806) (S13) now requires pid, group, start time and `KernelId` to match.
- [D-P018-recovery-after-exec.md:12](../../../docs/agents/decisions/D-P018-recovery-after-exec.md#L12) now includes "or boot".

## For pull request 64

Round 1's list covers every file and line on `origin/agent/astra/M2S1-07a-daemon-workspaces` that breaks. Two small refinements to its suggested fixes:

- `crates/atrium-daemon/tests/m2s1_recovery.rs:124` (`daemon_to_kill`): round 1 offered "Strip `kernel_id` (or compare `(pid, pgid, start_time)` when `row.kernel_id.is_some()`)". Simply stripping `kernel_id` still compares `executable`, which will hang on macOS whenever the recorded process `exec`s without `follow` (Apple's `/usr/bin/git` in `killed_during_a_commit`, and checks in `killed_during_a_check` if `follow` is skipped when `kernel_id.is_some()`). Use the second option: compare `(pid, pgid, start_time)` when `row.kernel_id.is_some()`, and include `executable` only when `row.kernel_id.is_none()`.
- `crates/atrium-daemon/src/checks/tests.rs:888, 893` (`the_row_of_a_check_names_the_program_it_runs_now`): if `sink.rs:570` skips spawning `follow` when `identity.kernel_id.is_some()`, the row's `executable` never updates after `exec` on macOS or 64-bit Linux 6.9+, so `:893` will not pass merely by stripping `kernel_id` (that test needs `follow` to keep running with `kernel_id` copied, or to cover the `kernel_id: None` fallback directly).

## Already on dev

Unchanged from round 1:

- Short TOCTOU window in `kill_recorded` ([supervise.rs:467-471](../../../crates/atrium-host/src/supervise.rs#L467-L471)) between identity verification and `signal_group`.
- Four `identify` vs `Pty.identity` equality checks in [m2s1_pty.rs:786](../../../crates/atrium-host/tests/m2s1_pty.rs#L786), [:943](../../../crates/atrium-host/tests/m2s1_pty.rs#L943), [:1071](../../../crates/atrium-host/tests/m2s1_pty.rs#L1071) and [:1310](../../../crates/atrium-host/tests/m2s1_pty.rs#L1310) (alongside its struct literals at [:1048-1058](../../../crates/atrium-host/tests/m2s1_pty.rs#L1048-L1058)) that #69 will need to update.

## Checked and fine

- **Consistency, rule coverage and security:** [m1.md:11](../../../docs/contracts/m1.md#L11), [m1.md:184](../../../docs/contracts/m1.md#L184), [m2-stage1.md:101](../../../docs/contracts/m2-stage1.md#L101), [m2-stage1.md:290-296](../../../docs/contracts/m2-stage1.md#L290-L296), [m2-stage1.md:806](../../../docs/contracts/m2-stage1.md#L806) and [D-P018-recovery-after-exec.md](../../../docs/agents/decisions/D-P018-recovery-after-exec.md) all agree and cover all six rows of the proposal's table. No reading permits killing a process with a mismatched pid, group, start time, number or boot, or with a mismatched executable when no number is available.
- **Code on `dev` and existing promises (S10, S13, S16, `m1.md` §4):** [supervise.rs](../../../crates/atrium-host/src/supervise.rs) (`spawn_group`/`spawn_recorded`/`identify_spawned`/`identify`), [pty.rs](../../../crates/atrium-host/src/pty.rs) (`Pty::spawn`/`kill_recorded_session`), [lifecycle.rs:220-235](../../../crates/atrium-host/src/lifecycle.rs#L220-L235), [peer.rs:850](../../../crates/atrium-host/src/peer.rs#L850), [peer.rs:1100](../../../crates/atrium-host/src/peer.rs#L1100), [upgrade.rs:267](../../../app/src-tauri/src/upgrade.rs#L267), [workspaces.rs:355](../../../crates/atrium-core/src/store/workspaces.rs#L355), [workspaces.rs:1073](../../../crates/atrium-core/src/store/workspaces.rs#L1073), [writer.rs:482](../../../crates/atrium-core/src/store/writer.rs#L482), [sessions.rs:834](../../../crates/atrium-daemon/src/sessions.rs#L834) and [upkeep.rs:46](../../../crates/atrium-daemon/src/upkeep.rs#L46) match the contract text; leaving `kernel_id: None` in `identify` with `skip_serializing_if` keeps JSON storage, the lock file, peer verification and upgrades compatible. No other contract section or non-#69 doc/comment contradicts the new text.
