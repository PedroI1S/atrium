# issue65-flaky-notifications handoff

## Cause
- `thread_when` polls `GetThread`, which reads the thread from the **store**. The daemon stores a batch of events first, then calls `Inner::refresh_thread`, which updates the hub (`thread_changed`) and only then calls the notifier. So the new state is visible before its notification is posted. The window is a little wider than the issue says: it opens when the batch is stored, not at the update to the clients.
- After a `Failed`, the test had nothing else to wait for and read `rig.notes()` in that window. That gave "one too few" for `f1` and `f2`, and made the check that `f3` posted nothing nearly empty: it looked before the daemon could have posted.
- The reads after an approval or a question were not racy, because the test waits for `Idle` first (see below).

## What changed
Only `crates/atrium-daemon/tests/requests_notifications.rs`:
- New helper `posted(rig, expected, what)`: waits (20 s limit, `SOON`) until as many notifications as expected are there, then compares the **whole list**, thread and reason, in order. At the limit it still compares, so the failure shows what is missing.
- `notify_switches_gate_each_reason_and_persist_across_restart` uses it for every read. The expected list grows as the test goes on.
- `f2`'s notification is waited for before the switches change, or the new switch could suppress it.
- The check right after `f3` failed is gone (it was too early). `f3` is checked after `a3`, and again after the daemon stopped.
- New checks after both `rig.stop(true)` calls.
- The file's other test, `notify_settings_require_booleans`, reads no notifications and is unchanged.

## Why each check that nothing was posted means something
| Not posted | Looked at after | Why that is late enough |
|---|---|---|
| `a2` (approval off) | `a2` is `Idle` again | One task per session stores a batch, refreshes the thread and posts, and only then takes the next batch. `Idle` comes from a later batch than `NeedsApproval` (the interrupt is sent after `NeedsApproval` was seen), so the posting would be over. |
| `q3` (question off, after the restart) | `q3` is `Idle` again | The same. |
| `f3` (failed off, after the restart) | the daemon stopped | A failed thread has no later state. The stop waits until every session's task is over, and that task posts before it ends. The check after `a3` usually catches it sooner, but `f3` and `a3` are different tasks, so only the stop is certain. |
| Anything extra in the first daemon | the first stop | The same as `f3`. |

Limit: the daemon's stop gives up waiting for sessions after a few seconds (`sessions were still ending at exit` on stderr). In that case the check after the stop is weaker, but it can't fail a correct daemon.

One too many, one too few, another reason, another thread and another order all fail the list comparison.

## Commands for the verification task
Nothing below was run by the worker, except `cargo fmt --all` and `cargo check -p atrium-daemon --tests` (clean). The commands work in fish and bash, from the worktree.

1. Format, lints, tests:
   ```
   cargo fmt --all --check
   env CARGO_TARGET_DIR=/Users/pedro/.t cargo clippy --offline -p atrium-daemon --all-targets -- -D warnings
   env CARGO_TARGET_DIR=/Users/pedro/.t cargo test -p atrium-daemon --test requests_notifications
   ```
2. Repeat run under load: 1,200 runs, 16 at a time (use about twice the number of cores). Build, and take the binary's path from the `Executable` line:
   ```
   env CARGO_TARGET_DIR=/Users/pedro/.t cargo test -p atrium-daemon --test requests_notifications --no-run
   ```
   Then, with that path as the last argument:
   ```
   bash -c 'export BIN="$1"; seq 1200 | xargs -P 16 -n 1 bash -c "out=\$(\"\$BIN\" --exact notify_switches_gate_each_reason_and_persist_across_restart 2>&1); case \$out in *\"1 passed\"*) echo pass;; *) echo \"FAIL \$0\"; echo \"\$out\";; esac" | tee /tmp/issue65.log | grep -c "^pass$"' _ BINARY
   ```
   It must print `1200`. Failures are in `/tmp/issue65.log`, with their output. For a comparison, run it on `dev`'s test too (the issue saw 1 to 5 failures in 1,200).
3. Defect checks. Each is a temporary change in `crates/atrium-daemon/src/` (not owned here: put it back with `git checkout -- crates/atrium-daemon/src`, never commit it):
   - (a) In `refresh_thread`, `tokio::time::sleep(Duration::from_millis(200)).await` just before `notifier.notify`. The new test must pass, and `dev`'s test must fail at `f1`. This is the race, made certain.
   - (b) (a), and `NotifySwitches::enabled` returns `true` for `Failed`: must fail (`f3`).
   - (c) `enabled` returns `true` for `Approval`, then for `Question`: must fail (`a2`, `q3`).
   - (d) `notify` called twice: must fail.
   - (e) `notify` not called for `Failed`: must fail, after 20 s, with the list that shows `f1` missing.
   - (f) `thread_changed` gives `Question` for `NeedsApproval`: must fail.

## Not covered
- The titles of the notifications are not compared (they weren't before).
- `NotifyReason::ChecksFailed` has no switch in this test.

## Found on the way, already on `dev`, not fixed (paths not owned)
`crates/atrium-daemon/tests/sessions.rs` has the same kind of early read:
- `a_session_that_cannot_start_fails_or_is_stopped` waits for `Failed` with `thread_when`, then reads `inbox(..)[0]` and `rig.notes()`. The inbox read can panic on an empty list and the count can be 0, for the same reason as here. The history and inbox requests in between make it rarer.
- `the_inbox_stream_follows_threads_without_following_every_token` reads `rig.notes()` twice: the first read comes after one more request, so it is unlikely to be early. The second one checks that nothing was posted right after the update, so it could miss a notification posted too late.

Fix: move `posted` to `tests/common/mod.rs` and use it there. Needs an issue.
