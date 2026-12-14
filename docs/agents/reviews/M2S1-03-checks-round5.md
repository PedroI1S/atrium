<!-- Reviewer: Claude Opus 5.5, read-only, on the real host. Round 5 = agent/sol/M2S1-03-checks e54f280. 2026-12-14. The finding outside the task (atrium-host) went to M2S1-04. -->

# M2S1-03-checks review, round 5

Reviewed at HEAD `e54f280`; the round 5 commit is `c13352a`. I checked the round 4 finding, the test time limits and the handoff.

## Verdict
**request changes**, for one Minor and one Nit, both in the tests. I found no defect in the runner.

The round 4 finding is fixed: the `Hold` test now fails instead of hanging. The limits held at load 169. Under about twice that pressure, one limit expired in 15 of 32 runs on correct code, and three more waits came close to theirs or ran past it.

I also found a problem in `atrium-host` that can stall this suite. It's outside this task, so it isn't counted in the verdict, but it needs an owner.

## Findings

**1. Minor: some test limits are too tight for a busy machine.**
- **How measured:** I timed every `tokio::time::timeout` wait in a copy of the tests on this 24-core machine. The "heavy" run was 16 suite copies with 300 busy loops and 24 loops that keep starting processes. The load average was still rising, at 294 and then 362.

| Line in `tests/m2s1_checks.rs` | Waits for | Limit | Longest, load up to 160 | Longest, heavy |
|---|---|---|---|---|
| **1240** | 4 detached writers started, and the run finished | 800 ms | 400 ms | **1,667 ms; expired in 15 of 32** |
| **1007** | the recorder's `intent` being reached | 1 s | 66 ms | **1,261 ms** |
| **1128** | a run ending after a failed `confirm` | 1 s | 65 ms | **1,182 ms** |
| **1300** | shutdown with a SIGTERM-ignoring check | 3 s | 56 ms or less | **2,376 ms** |
| 281 | shell and descendant ready | 3 s | 551 ms | 2,127 ms |

- **Line 1240 is the real problem.** Its clock starts at `enqueue`, so it mostly times the start of more than 12 processes, not the drain. `detached_continuous_output_has_bounded_final_drain` fails there on correct code.
- **Lines 1007 and 1128** ran past their limit and passed only because the result was ready when the timer was checked.
- **A hidden limit of the same kind:** where a test sets `timeout_s = 1` (`tests/m2s1_checks.rs:277` and `runner.rs:1153`), the child must start and set its trap, or print, within 1 s. Line 281 shows that a start can take 2.1 s. I didn't see this fail.
- **Fix:**
  - Line 1240: start the clock once `writers-ready` exists, let the writers live longer (say 15 s), and allow 5 s. That still separates a bounded drain from an unbounded one. I didn't try this change.
  - Lines 1007, 1300 and 281: use 10 s or more. A longer limit costs nothing when the test passes.
  - Line 1128: it must stay below the 5 s kill grace to prove anything, so use about 4 s.
  - The 1 s check timeouts: use about 3 s, and adjust the elapsed-time assertion at line 305.
- **Wide enough:** the new 5 s channel and `entered` waits (longest measured: 131 ms), the 10 s shutdown waits, and the 2 s stress limit (311 ms). The 1 s wait at `runner.rs:1491` took at most 103 ms.

**2. Nit: the environment test prints a second test result into the suite's output.**
- **Where:** `tests/m2s1_checks.rs:1356-1357`.
- **Problem:** the child process now inherits stdout, so its own `running 1 test` and `test result: ok. 1 passed` appear inside the suite's output. The crate has 66 tests (12 + 54). Adding up the result lines gives 67, which is the number you reported.
- **Effect:** every total added up from this output is one too high.
- **Fix:** send the child's output to a file in its temporary folder, and print it only on failure. A plain pipe that nobody reads could fill up and block the child.

## Requirements
I didn't repeat the full check. All of them stay **met**, because the runner's production code hasn't changed since round 3.

## Earlier findings

| Round 4 | Status |
|---|---|
| 1. The `Hold` race test can hang instead of failing | Fixed |

Each change was tested with one action at a time:

| Change to `execute` | cancel | shutdown | supersede | Hung | Assertion that failed |
|---|---|---|---|---|---|
| `Hold` treated as `Start` | 3 of 3 fail | 3 of 3 fail | 3 of 3 fail | 0 | "Hold must reach the state lock" |
| State lock also taken before the hook | 3 of 3 fail | 3 of 3 fail | 3 of 3 fail | 0 | "Hold must reach the state lock" |
| Round 1 defect | 10 of 10 fail | 10 of 10 fail | 10 of 10 fail | 0 | "cancelled Hold must finish without wake" |

The second change is harmless in itself. Failing there is acceptable, because the test now says why.

## Outside this task: `atrium-host`
**A group look can run long after its caller has given up.**
- **Where:** `wait_group_exited` runs each look at `/proc` through `spawn_blocking` (`crates/atrium-host/src/supervise.rs`). Dropping the wait doesn't stop the look, which is limited only by `FOLLOW_UPS` (1,000 passes), not by time.
- **Seen:** in the heavy runs, no suite copy finished within 48 s, or within 85 s in a repeat. In the process I inspected after 45 s, the only tests left were the four `*_descendant_*` ones. Each was waiting for its runtime to close while a worker thread kept running.
- **It takes both kinds of load**, measured with one copy of those four tests:

| Busy loops | Process-starting loops | Time |
|---|---|---|
| 0 | 0, 8 or 24 | 6.0 s |
| 300 | 0 | 7.2 s |
| 160 | 24 | 7.1 s |
| 300 | 24 | 17.2 s |

- **Why it matters:** the runner uses the function as documented. But a Tokio runtime waits for running blocking tasks when it is dropped, so a daemon that stops this way could exit late on such a machine. I didn't test the daemon.
- **Suggested fix:** give the look a stop flag that is set when the wait is dropped, or a time limit, and check it on every pass.

## Checked and fine
- **Normal load:** at load averages up to 169, the integration and unit binaries each passed 36 of 36 runs. That is 20 unmodified and 16 with timing added.
- **The hook** is still only under `#[cfg(test)]`, and sending on its channel never blocks.
- **A failure while the test holds the state lock** ends the test process cleanly.
- **Handoff:** its description of the channels and limits matches the code. 66 tests is the right number, its totals add up, and its mutation results agree with mine.
- **Cleanup:** my scratch folder and processes are gone, and the worktree is clean.
