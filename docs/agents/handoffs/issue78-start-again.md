# issue78-start-again handoff

When a start meets a daemon that is ending, the client starts another after 0.75 s, not after 16.55 s. All points of the brief are done.

## What changed
`crates/atrium-client/src/connection.rs`: which failed attempts run the start hook is now decided by `starts`.

| | Attempts | After the first one (waits between attempts only) |
|---|---|---|
| Before | 1, 21, 41, … | 16.55 s, 36.55 s, … |
| Now | 1, **5, 7, 11**, 21, 41, … | **0.75 s, 2.55 s, 6.55 s**, 16.55 s, 36.55 s, … |

The backoff, what counts as a passing error and what happens after a refusal are as before.

**Why it doesn't look at the hook's answer:** the issue assumed that the hook reports "another daemon is already running". Often it doesn't. While the old daemon is ending, its socket file is still there (it goes with the lock), and `spawn_detached_wait` takes that file for the new daemon being ready. The hook then answers `Ok` at once, and the new daemon ends a moment later. A rule for the error alone would have missed that case.

**What it costs:** a daemon that needs more than 0.75 s before it listens is met by up to three more starts in its first 16 s. Each of them ends because of the lock, before it opens the store, and leaves one line in the daemon's log. The gaps grow, so a daemon that holds the lock and never listens isn't met with one start after another.

## Tests
- `the_start_hook_runs_again_soon_and_ever_later`: the table above, up to attempt 61.
- `a_start_that_met_an_ending_daemon_is_soon_repeated` (`tests/socket.rs`): the whole client, for both answers of the hook.
- `a_daemon_that_met_an_ending_one_is_soon_started_again` (`crates/atrium-daemon/tests/start_refusal.rs`): the real `atriumd` against a held lock and an old socket file. It never gets the lock, so no daemon is left running.

**Without the fix** all three fail (macOS). With it, the two whole-client tests failed in 0 of 10 and 0 of 15 runs, and `nothing_listening_calls_the_start_hook_once_and_connects_when_it_can`, which counts starts, in 0 of 20.

## Verification
macOS 27: fmt and clippy (`atrium-client`, `atrium-daemon`, `atrium-app`, `--all-targets -- -D warnings`) clean. The tests of `atrium-client` and `atrium-app`, and `client`, `socket` and `start_refusal` of `atrium-daemon`: 183 passed, 0 failed, 6 ignored (M2S1-18's). The other daemon tests and Linux: CI.

## Not covered
- The real app window wasn't opened.
- A stop that takes longer (sessions that end slowly) can still fall between two starts. The wait after the lock is free is at most the gap to the next start: 4 s in the first 6.5 s, 10 s up to attempt 21, about 20 s after that.

## Found on the way, already on `dev`
The review (`docs/agents/reviews/issue78-start-again-round1.md`) approved the change with no findings. An older bug is an issue now (D-P012): #82, the hook's early `Ok` and the start error that nobody sees while an old socket file is there.
