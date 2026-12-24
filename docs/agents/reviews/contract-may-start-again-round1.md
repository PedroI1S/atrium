# contract-may-start-again review, round 1 (Neon)

## Verdict

**request changes**

## Findings

1. **`while it stops` contradicts S13 and `ProcessRecorder::start`**
   - **Where:** [m2-stage1.md:431](../../../docs/contracts/m2-stage1.md#L431)
   - **Case:** Line 431 says *"That the daemon starts no new runs while it stops is no reason to hold a run that is already running."* In this contract, "stopping" means `Phase::Stopping`, where S13 ([m2-stage1.md:793](../../../docs/contracts/m2-stage1.md#L793), [m2-stage1.md:815](../../../docs/contracts/m2-stage1.md#L815)) and `ProcessRecorder::start` ([m2-stage1.md:306-313](../../../docs/contracts/m2-stage1.md#L306-L313)) allow only a write's `cleanup` process—never a check (`cleanup: false`). If the daemon enters `Stopping` before `Runner::shutdown` cancels active runs and a running run asks `may_start`, returning `Start` instead of `Hold` violates S13. The phase that starts no new runs while letting running runs finish is draining (`WhenIdle` / `SIGTERM`, waiting for running turns to finish before stopping; [m1.md:177](../../../docs/contracts/m1.md#L177), [m2-stage1.md:885](../../../docs/contracts/m2-stage1.md#L885), [lib.rs:588-593](../../../crates/atrium-daemon/src/lib.rs#L588-L593)).
   - **Fix:** Replace that last sentence with: *"That the daemon starts no new runs while waiting for running turns to finish (`WhenIdle` / `SIGTERM`) is no reason to hold a run that is already running; once stopping, S13 stops new processes."*

2. **`got Start before it` misses pauses during `may_start`**
   - **Where:** [m2-stage1.md:417](../../../docs/contracts/m2-stage1.md#L417), [lib.rs:120-121](../../../crates/atrium-checks/src/lib.rs#L120-L121)
   - **Case:** `agent/opus/issue69-check-runner:crates/atrium-checks/src/runner.rs:415-420` and `679, 706` record `s.pauses` **before** awaiting `may_start`. If Run 2 calls `may_start`, Run 1's `updated` fails and pauses the runner while Run 2 is inside `may_start`, and Run 2 then returns `Start` (after the pause began), the runner still asks `may_start` again before Run 2's next process. Saying *"a run that got `Start` before it"* covers only calls that returned before the pause.
   - **Fix:** Say *"a run that asked before it and got `Start`, also a running one, is asked again before its next process"* (or *"whose `Start` was asked before it"*) in both files.

3. **`StartDecision` doc still says `Hold` keeps the run queued**
   - **Where:** [lib.rs:87-88](../../../crates/atrium-checks/src/lib.rs#L87-L88)
   - **Case:** `StartDecision`'s doc still reads *"`Hold` keeps the run queued until [`Runner::wake`]; `Reject` finishes it `Error`."* That contradicts `RunSink::may_start` ([lib.rs:122-123](../../../crates/atrium-checks/src/lib.rs#L122-L123)) and [m2-stage1.md:431](../../../docs/contracts/m2-stage1.md#L431), where for a running run `Hold` keeps it running and `Reject` ends its current check and the run as `Error`.
   - **Fix:** Update `StartDecision`'s doc to state both queued and already-running behaviour (or point to [`RunSink::may_start`]).

4. **`RunSink::may_start` doc in `lib.rs` drops slot, process record, and cancel/`shutdown`**
   - **Where:** [lib.rs:122](../../../crates/atrium-checks/src/lib.rs#L122)
   - **Case:** [m2-stage1.md:431](../../../docs/contracts/m2-stage1.md#L431) specifies that a held running run keeps its slot, holds no process record, and ends its wait on cancel or `shutdown`. `lib.rs:122` says only *"`Hold` keeps it running without a process until `wake`"*, dropping those three guarantees.
   - **Fix:** Align `lib.rs:122` with `m2-stage1.md:431`: *"`Hold` keeps it running, in its slot, without a process or a process record, until `wake` (cancel or `shutdown` ends the wait)"*.

5. **S2 still says `may_start` runs only "At start"**
   - **Where:** [m2-stage1.md:575](../../../docs/contracts/m2-stage1.md#L575)
   - **Case:** S2 still reads *"**At start**, `may_start` checks four things:"*, reflecting the old model where `may_start` ran only once at run start, while §3.5 ([m2-stage1.md:431](../../../docs/contracts/m2-stage1.md#L431)) applies S2's four conditions again after a pause for a running run.
   - **Fix:** Change line 575 to *"**At start** (and when asked again after a pause, §3.5), `may_start` checks four things:"*.

## For pull request 64

In `origin/agent/astra/M2S1-07a-daemon-workspaces`:

- **`crates/atrium-daemon/src/checks/sink.rs:114-118` (`may_start`)**: currently returns `StartDecision::Hold` whenever `inner.phase() != Phase::Running`. Must allow already-running runs (`matches!(open.run.state, CheckRunState::Running { .. })`) during `Phase::Draining`, while still holding queued runs in `Phase::Draining` and holding all runs in `Phase::Stopping`.
- **Stale comments describing the old contract**:
  - `crates/atrium-daemon/src/checks/sink.rs:4-7` ("asks once whether a run may start");
  - `crates/atrium-daemon/src/checks/sink.rs:58-61` (`refusal` doc: "How a queued run ends instead of starting");
  - `crates/atrium-daemon/src/checks/sink.rs:100-101` (`may_start` doc: "before the runner prepares anything for the run");
  - `crates/atrium-daemon/src/checks/sink.rs:170-173` (`updated` doc: claims a trust change after `updated(Running)` lets the run keep going, whereas re-asked `may_start` after a pause calls `refusal` and rejects it);
  - `crates/atrium-daemon/src/checks/sink.rs:296-297` (`fingerprint` comment: "Even after a refused start, the runner asks for a closing fingerprint");
  - `crates/atrium-daemon/src/checks.rs:10-13` (module doc on where decisions happen).
- **Tests to add**: `crates/atrium-daemon/src/checks/tests.rs` (around `a_run_starts_only_while_everything_still_holds`, lines 523-579) and `crates/atrium-daemon/tests/m2s1_checks.rs` (around `draining_lets_a_run_start_its_next_check`, line 543) for an already-`Running` run asked again in `may_start` during `Phase::Draining` (`Start`), `Phase::Stopping` (`Hold`), and after a pause with S2's four conditions.

Everything else in PR #64's `RunSink` (`refusal`, `honest`, `updated`, `ends`/`settle`, `open.task` from the run's task, `wake` on block/lock removal and `settle`) already fits this contract.

## Already on dev

- [m2-stage1.md:725](../../../docs/contracts/m2-stage1.md#L725) (S8) says an invalid slot gets `Reject`, whereas `runner.rs` finishes it with `RunOutcome::Error` directly inside `Runner` rather than via `StartDecision::Reject`.
- [m2-stage1.md:315](../../../docs/contracts/m2-stage1.md#L315) and [supervise.rs:1915-1916](../../../crates/atrium-host/src/supervise.rs#L1915-L1916) (`ProcessRecorder::clear`) list only `terminate` and `spawn_recorded` `Verified`, omitting an `intent` row cleared when no spawn is attempted (cancel before spawn on `dev`, `start` returning `false` in #68, or `Hold`/`Reject` after pause in #69).
- [m2-stage1.md:409](../../../docs/contracts/m2-stage1.md#L409) and [lib.rs:176-177](../../../crates/atrium-checks/src/lib.rs#L176-L177) (`Runner::wake`) mention only re-asking held runs (not unpausing after a failed `updated`, which is on `RunSink::updated`), and list `set_slots` even though `set_slots` calls `wake` itself.
- In `runner.rs` on `dev` (and issue 69), if a pause occurs during `may_start` or `fingerprint (before)`, `execute` still calls `updated(Running)` before hitting `wait_unpaused`.

## Checked and fine

- **No deadlock:** Holding a running run in its slot cannot deadlock what ends the hold. `AcknowledgeBlock`, `RefreshWorktree` (lock files), storage becoming writable again (`settle`), `CancelCheckRun`, and `Runner::shutdown` never wait for a check run or its slot; `RemoveRoot`/`RemoveWorkspace`/`RemoveWorktree` return `Busy`/`Blocked` rather than waiting; `may_start`, `intent`, and `clear` run outside `Runner::state`'s lock.
- **Process record while held:** `issue69-check-runner`'s `runner.rs:700-704` clears any `intent` taken before the pause on `Hold` or `Reject`, takes no new `intent` while held, and cancels cleanly on `cancel`/`shutdown`.
- **Closing fingerprint & `changed_during_run`:** [m2-stage1.md:418](../../../docs/contracts/m2-stage1.md#L418), [m2-stage1.md:1093](../../../docs/contracts/m2-stage1.md#L1093), [lib.rs:123-124](../../../crates/atrium-checks/src/lib.rs#L123-L124), [checks.rs:94](../../../crates/atrium-protocol/src/checks.rs#L94), and [protocol.ts:221](../../../crates/atrium-protocol/bindings/protocol.ts#L221) all agree with each other, with `runner.rs:540, 723`, and with CR-33 (`Verified` = no process started; `Unverified` = one may have been).
- **Other promises:** S8 (slot isolation and resize), S12 (inbox verdicts ignore `Error`/`Cancelled`), S14 (`CheckRunList` bound), and S15 (check logs) are preserved.
