# issue69-check-runner review, round 2 (Neon)

## Verdict

**approve**

## Findings

None.

## Already on dev

- **Cancel during `confirm` is not watched** ([runner.rs:730-734](../../../crates/atrium-checks/src/runner.rs#L730-L734)): a cancel or `shutdown` while `confirm` hangs waits until `timeout_s` (bounded now, whereas `dev` waited forever unless the recorder aborted on cancel as #64 does). Noted in the handoff.
- **Cancel does not interrupt opening/closing `fingerprint`** ([runner.rs:469-473](../../../crates/atrium-checks/src/runner.rs#L469-L473), [runner.rs:537-541](../../../crates/atrium-checks/src/runner.rs#L537-L541)), and **`execute` persists `Running { position: 0 }` right after the opening fingerprint without checking `wait_unpaused` first** ([runner.rs:479-483](../../../crates/atrium-checks/src/runner.rs#L479-L483)). Noted in the handoff / unchanged from `dev`.

## Checked and fine

- **All round 1 findings and the orchestrator's addition are fixed:**
  - `Permit` ([runner.rs:46-52](../../../crates/atrium-checks/src/runner.rs#L46-L52), initialized in `execute` under the state lock before `may_start` at [runner.rs:399-421](../../../crates/atrium-checks/src/runner.rs#L399-L421)) carries `pauses` across every check of the run, so a pause during `may_start`, the opening fingerprint, a store write, between checks, or during `intent` forces `may_start` again before `intent` (when no record exists yet) or before `spawn` (when a record exists).
  - The unified loop in `Inner::check` ([runner.rs:662-715](../../../crates/atrium-checks/src/runner.rs#L662-L715)) keeps strict order (`may_start` → `intent` + `folder.still_at` → `spawn`), clears any existing record on `Reject`/`Hold`/cancel, sets `permit.pauses = None` on `Hold`, and never calls `intent` across repeated `wake()`s while still held. No process can spawn without a record, no record stays after a check exits, no check starts after a "no", and `wait_woken` / `wait_unpaused` / `may_start` all exit promptly on `cancel` or `shutdown`.
  - `Folder::open` ([runner.rs:887-898](../../../crates/atrium-checks/src/runner.rs#L887-L898)) uses `libc::O_SEARCH` (`O_EXEC | O_DIRECTORY`) on macOS and `libc::O_PATH | libc::O_DIRECTORY` on Linux, both with `O_CLOEXEC` from `OpenOptions`. Execute-only (`0111`) folders open and enter cleanly via `/.vol/<dev>/<ino>` and `/proc/self/fd/<n>`, non-executable (`0000`) and non-directory paths fail cleanly without spawning in the daemon's cwd, the descriptor does not leak into `/bin/sh`, `$PWD`/`getcwd()` resolve to the real directory path, and filesystems without `/.vol` or `/proc` fall back to `path`.
  - [issue69-check-runner.md](../../../docs/agents/handoffs/issue69-check-runner.md#L90) now accurately notes the `Phase::Draining` change needed in PR #64's `may_start` alongside the closing-fingerprint note and the `O_SEARCH` vs `O_EVTONLY` rationale.
  - `Temp` drop guard ([runner.rs:1152-1163](../../../crates/atrium-checks/src/runner.rs#L1152-L1163)) wraps every temp-dir unit test in `runner.rs`, and `Mode` in `check_runs_in_an_execute_only_folder` ([m2s1_checks.rs:1281-1312](../../../crates/atrium-checks/tests/m2s1_checks.rs#L1281-L1312)) restores `0o700` before `Harness`'s `Temp` drops.
- **Timeout from spawn and closing fingerprint (brief points 2, 3, 5):** `spawned_at` bounds both `confirm` and execution on one pinned `deadline`, runs the full `request_stop` → `wait_group_exited` → `terminate` → `record_cleanup` path, leaves an identity-less `intent` row for S13 recovery on crash during `confirm`, and skips the closing fingerprint (`changed_during_run: None`) iff no process was started (or left `Unverified`).
- **Tests, numbers, comments, owned paths:** All 4 new round-2 tests (`pause_before_a_check_asks_before_its_record`, `held_check_takes_no_record_before_start`, `pause_before_or_between_checks_asks_again`, `check_runs_in_an_execute_only_folder`) and the 5 round-1 tests are deterministic (no flaky sleeps), fail without their fixes, clean up processes and directories on both Linux and macOS, and match the handoff's counts (14 unit + 58 integration = 72 on macOS; 15 + 60 = 75 on Linux) and commit hashes (`63cca861`, `2b45a455`). Worker commits touch only owned paths (`crates/atrium-checks/src/runner.rs`, `crates/atrium-checks/tests/m2s1_checks.rs`, `docs/agents/handoffs/issue69-check-runner.md`), with no contract changes and no `unsafe`.
