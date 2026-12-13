<!-- Reviewer: GPT-6.1 Sol via Codex, read-only. Round 2 = agent/orchestrator/M2S1-host-primitives 7ead5c6. 2026-12-13. -->

# M2S1-host-primitives review, round 2

## Verdict

**request changes**. The four earlier findings are addressed, but the new group-exit detection can return while descendants remain alive, allowing premature SIGKILL under the prescribed caller sequence. Linux checks otherwise pass apart from the unchanged environment-dependent ownership test. No tracked files were changed.

## Findings

1. **Major — `crates/atrium-host/src/supervise.rs:213–221`.** Two empty scans do not establish that the group has no living members. On macOS, for example, `proc_listpids` lists descendant A; A then forks B and exits before `proc_bsd_info(A)` runs. B is absent from that list, so the scan reports empty. During the next scan, B can likewise fork C and exit before inspection. Both scans report empty while C remains alive. The Linux enumeration has the same absence-of-atomicity problem. `wait_group_exited` then returns early, and the contract’s immediate `terminate(Duration::ZERO)` kills C before `CHECK_KILL_GRACE`. This breaks §3.5’s “no member alive” promise and requirement 7’s group grace period. **Fix:** use an exit determination that cannot miss this handoff, or amend the API and caller sequence to conservatively retain the full grace deadline when emptiness cannot be established. Add a deterministic regression controlling forks between enumeration and inspection.

## Requirements

- **CR-29 / §3.5 declarations — met:** signatures at `supervise.rs:157–207` match the amended contract.
- **CancelToken sharing, sticky and repeated cancellation — met:** `supervise.rs:1140–1154`; both cancellation tests pass.
- **Cancellation waiting and wakeup — met:** `every_waiter_wakes_and_none_before_the_cancel` passes.
- **Exit code and signal reporting — met on Linux:** `wait_exited_reports_the_exit_and_leaves_the_leader_to_terminate` passes for exits 0/7 and SIGKILL.
- **Non-reaping and S13 sequencing — met:** the same test verifies the unreaped leader and rejection after termination.
- **Droppable waits — met by implementation and Linux tests:** waits hold no cleanup state; timeout tests subsequently terminate successfully.
- **Group SIGTERM — met on Linux:** the synchronized descendant acknowledges SIGTERM in `a_descendant_that_outlives_the_leader_gets_the_grace_period`.
- **Exited-group handling — met by inspection:** ESRCH is accepted; macOS EPERM is accepted while final cleanup remains mandatory.
- **`wait_group_exited` “no member alive” — not met:** finding 1.
- **M2S1-03 requirement 7 — incomplete:** ordinary descendant cases pass, but finding 1 permits premature escalation.
- **M2S1-02 API sufficiency — met by inspection:** cancellation, selectable leader-exit observation and subsequent termination are available.
- **M1 behavior preservation — met:** termination bodies are unchanged; the `peek_exited` wrapper preserves previous boolean/error behavior. All 25 supervision and nine adversarial tests pass.
- **Scope and frozen declarations — met:** four changed files are within the orchestrator’s CR-29 scope; declaration changes correspond to that accepted request.
- **Test-stub preservation — met:** no stubs were renamed or weakened; both M2S1-04 supervision stubs remain ignored.

## Earlier findings

1. **Fixed:** the amended contract gives descendants a separate group grace wait; finding 1 above concerns its new implementation.
2. **Fixed by inspection:** macOS `request_stop` accepts EPERM without requiring immediate exit visibility.
3. **Fixed:** synchronized descendant acknowledgment and a timed pending wait now establish group signalling and survival during grace.
4. **Fixed:** `Script::drop` signals only while Tokio still holds an unreaped leader.

## Checked and fine

- Immutable concurrent waits use WNOWAIT; borrowing excludes simultaneous mutable termination. Dropping a wait does not reap or signal.
- No new unsafe soundness defect found: the `siginfo_t` reads use initialized storage; the macOS PID buffer has the stated capacity.
- macOS’s full-buffer case conservatively continues waiting. macOS branches were reviewed, **not executed**.
- Clippy with `--all-targets -- -D warnings` and diff whitespace checks pass.
- Full tests encounter the unchanged `/usr` ownership assertion: this environment reports uid 65534. With that test skipped: **63 passed, 16 ignored**.
- Builds used the requested toolchain, target directory, job limit and offline mode.
