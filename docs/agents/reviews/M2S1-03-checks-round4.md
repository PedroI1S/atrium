<!-- Reviewer: Claude Opus 5.5, read-only, on the real host. Round 4 = agent/sol/M2S1-03-checks f51b8af. 2026-12-14. -->

# M2S1-03-checks review, round 4

Reviewed at HEAD `f51b8af`; the round 4 commit is `e1d01fc`. Only the round 3 finding and its fix were checked.

## Verdict
**request changes**, for one Minor finding in the same test. I found no defect in the runner.

The round 3 finding is fixed: the test now catches the round 1 defect every time, for all three actions, and nothing of the hook is in a normal build. But the new barrier waits without a limit, so some other breakages hang the test instead of failing it.

## Findings

**1. Minor: the `Hold` race test can hang instead of failing.**
- **Where:** `crates/atrium-checks/src/runner.rs:1465` (`before_lock.wait()`), with the hook at lines 398-401.
- **Problem:** `std::sync::Barrier` has no timeout. The test thread waits on it while it holds the state lock. If `execute` never reaches the hook, the test waits forever. The test's 1-second limit starts only afterwards, and it couldn't interrupt a blocked thread anyway.
- **Reproduced:** two changes to `execute`, 3 runs each. I stopped every run after 10 s.

| Change to `execute` | Now | Round 3 test with its old 25 ms sleep |
|---|---|---|
| A `Hold` answer is treated as `Start` (a real defect, against S2) | hangs, 3 of 3 | fails |
| The state lock is also taken briefly before the hook (harmless) | hangs, 3 of 3 | passes |

- **Effect:** plain `cargo test` has no limit per test, so a `Hold` regression would stall the whole run without naming a cause.
- **Handoff:** line 61 says "internal event waits and detached fixtures are also bounded". That isn't true of this wait. From reading the code, it isn't true of `sink.entered.notified().await` (line 1461) or `sink.release.wait()` (line 1464) either, though those are older.
- **Fix:** use a one-way signal with a limit. The hook sends on a `std::sync::mpsc` channel, and the test calls `recv_timeout(5 s).expect(…)`. The hook needn't wait for an answer, because `execute` then blocks on the state lock the test holds. Put a `tokio::time::timeout` around the `entered` wait too.
- **Fix tried in my copy** (the channel only):
  - The correct code passed 5 of 5 runs.
  - The round 1 defect failed 5 of 5 runs for each action.
  - Both changes in the table now fail instead of hanging.

## Requirements
I didn't repeat the full check. All of them stay **met**, as in round 3, because the runner's behaviour hasn't changed. The `Hold` race under requirement 4, unproven in round 3, is now proven by its test.

## Earlier findings

| Round 3 | Status |
|---|---|
| 1. `Hold` race test no longer catches the race | Fixed. Its fix causes finding 1 above |

With the round 1 defect put back, every failure was the intended assertion, "cancelled Hold must finish without wake":

| Code | Action | Failed | Hung |
|---|---|---|---|
| Round 1 defect | cancel | 20 of 20 | 0 |
| Round 1 defect | shutdown | 20 of 20 | 0 |
| Round 1 defect | supersede | 20 of 20 | 0 |
| Round 1 defect | all three, as committed | 20 of 20 | 0 |
| Unchanged | all three | 0 of 20 | 0 |

## Checked and fine
- **Normal build:** the field, its initial value and the hook are all under `#[cfg(test)]`. The name `hold_before_lock` doesn't appear in the normally built library, but does in the test binary.
- **Hook position:** it comes after the `Hold` decision and after the place where the old token check stood, and just before the state lock. The order the test needs is now guaranteed.
- **Handoff:** apart from the sentence in finding 1, the round 4 text matches the code. Its mutation results agree with mine, and its test totals add up.
- **Suite:** 66 of 66 tests pass, 0 ignored.
- **Cleanup:** my scratch folder, including its build folder, and my processes are gone. The worktree is clean.
