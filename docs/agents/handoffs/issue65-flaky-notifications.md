# issue65-flaky-notifications handoff

Round 1: `requests_notifications.rs`. Round 2: the same early reads in `sessions.rs`, with the helper moved to `common/mod.rs`.

## Cause
- `thread_when` polls `GetThread` and `history` replays events; both read the **store**. The daemon stores a batch of events first, then calls `Inner::refresh_thread`, which updates the hub (`thread_changed`: the updates to the clients and the inbox) and only then calls the notifier. So the new state is visible before the inbox has it, and before its notification is posted. The window is a little wider than the issue says: it opens when the batch is stored, not at the update to the clients.
- After a `Failed`, the tests had nothing else to wait for and read `rig.notes()` in that window. That gave "one too few" for `f1` and `f2`, and made the check that `f3` posted nothing nearly empty: it looked before the daemon could have posted.
- The reads after an approval or a question in `requests_notifications.rs` were not racy, because the test waits for `Idle` first (see below).

## What changed
`tests/common/mod.rs`
- `posted(rig, expected, what)`: waits (20 s limit, `SOON`) until as many notifications as expected are there, then compares the **whole list**, thread and reason, in order. At the limit it still compares, so the failure shows what is missing. The module already allows dead code, so the binaries that don't use it give no warning.

`tests/requests_notifications.rs`
- `notify_switches_gate_each_reason_and_persist_across_restart` uses `posted` for every read. The expected list grows as the test goes on.
- `f2`'s notification is waited for before the switches change, or the new switch could suppress it.
- The check right after `f3` failed is gone (it was too early). `f3` is checked after `a3`, and again after the daemon stopped.
- New checks after both `rig.stop(true)` calls.
- The file's other test reads no notifications and is unchanged.

`tests/sessions.rs`
- New helper `inbox_when(wire, check)`: polls `ListInbox` (20 s limit) until the inbox satisfies `check`.
- `a_session_that_cannot_start_fails_or_is_stopped`: the inbox read waits for an item, and the notification is waited for. The test now stops the daemon at its end and compares the list again.
- `the_inbox_stream_follows_threads_without_following_every_token`: the approval's notification is waited for. The check for the focused thread moved from right after the update to after the daemon's stop.
- `a_dead_provider_nobody_reaped_is_not_called_stopped` and `a_stopped_session_with_unverified_cleanup_becomes_interrupted`: found in this round. They read the inbox once, right after the store had `session_ended`, and the hub hears of the unverified cleanup only after that. They now wait for the item.

## Why each check that nothing was posted means something
| Not posted | Looked at after | Why that is late enough |
|---|---|---|
| `a2` (approval off) | `a2` is `Idle` again | One task per session stores a batch, refreshes the thread and posts, and only then takes the next batch. `Idle` comes from a later batch than `NeedsApproval` (the interrupt is sent after `NeedsApproval` was seen), so the posting would be over. |
| `q3` (question off, after the restart) | `q3` is `Idle` again | The same. |
| `f3` (failed off, after the restart) | the daemon stopped | A failed thread has no later state. The stop waits until every session's task is over, and that task posts before it ends. The check after `a3` usually catches it sooner, but `f3` and `a3` are different tasks, so only the stop is certain. |
| Anything extra in the first daemon | the first stop | The same as `f3`. |
| The focused thread, `sessions.rs` | the daemon stopped | The same as `f3`. |
| A second one for the failed start, or one for the stopped start, `sessions.rs` | the daemon stopped | The same as `f3`. |

Limit: the daemon's stop gives up waiting for sessions after a few seconds (`sessions were still ending at exit` on stderr). In that case the check after the stop is weaker, but it can't fail a correct daemon.

One too many, one too few, another reason, another thread and another order all fail the list comparison.

## Other inbox reads in `sessions.rs`, looked at and left as they are
- `full_storage_interrupts_running_turns_and_refuses_new_ones`: the storage-full item is set in the hub before the thread is interrupted in the store, so the read is never early. The empty inbox before that is only a starting condition, and could miss an item that comes late.
- `the_inbox_stream_...`, the approval's item: the update the test waits for and the inbox change under one lock.
- `the_inbox_stream_...`, no update for the forty deltas: each delta's update would come before the next delta is stored, so only the last one could be missed.
- `the_inbox_stream_...`, nothing for the archived thread after its session dies: this looks after a **fixed 200 ms sleep**, as on `dev`. It can't fail a correct daemon, but on a slow machine it could miss a late update. I found nothing visible to a client that comes later in the same order: the thread is no longer listed, and the daemon closes the connections before it waits for the sessions. It is not about notifications, which the check after the stop covers.
- The two `subscribe_inbox` reads of a late client: the daemon refreshes the threads with a session before it answers.

Only two other binaries send `ListInbox` (`gaps_full_storage.rs`, `adversarial_recovery.rs`), and both read it after the hub has the item: storage full as above, and recovery before the socket opens.

## Commands for the verification task
Nothing below was run by the worker, except `cargo fmt --all` and `cargo check -p atrium-daemon --tests` (clean, no warnings). The commands work in fish and bash, from the worktree.

1. Format, lints, tests (all of the crate's, since `common` changed):
   ```
   cargo fmt --all --check
   env CARGO_TARGET_DIR=/Users/pedro/.t cargo clippy --offline -p atrium-daemon --all-targets -- -D warnings
   env CARGO_TARGET_DIR=/Users/pedro/.t cargo test -p atrium-daemon
   ```
2. Repeat run under load: 1,200 runs, 16 at a time (use about twice the number of cores). Build, and take the two binaries' paths from the `Executable` lines:
   ```
   env CARGO_TARGET_DIR=/Users/pedro/.t cargo test -p atrium-daemon --test requests_notifications --test sessions --no-run
   ```
   Then, with a binary's path and a test's name as the last two arguments:
   ```
   bash -c 'export BIN="$1" NAME="$2"; seq 1200 | xargs -P 16 -n 1 bash -c "out=\$(\"\$BIN\" --exact \"\$NAME\" 2>&1); case \$out in *\"1 passed\"*) echo pass;; *) echo \"FAIL \$0\"; echo \"\$out\";; esac" | tee "/tmp/issue65-$2.log" | grep -c "^pass$"' _ BINARY NAME
   ```
   It must print `1200` each time. Failures are in `/tmp/issue65-NAME.log`, with their output. The names:
   - `requests_notifications` binary: `notify_switches_gate_each_reason_and_persist_across_restart` (the issue saw 1 to 5 failures in 1,200; for a comparison, run it on `dev`'s test too)
   - `sessions` binary: `a_session_that_cannot_start_fails_or_is_stopped`, `the_inbox_stream_follows_threads_without_following_every_token`, `a_dead_provider_nobody_reaped_is_not_called_stopped`, `a_stopped_session_with_unverified_cleanup_becomes_interrupted`
3. Defect checks, on the five tests above only (the delays make others slow). Each is a temporary change in `crates/atrium-daemon/src/` (not owned here: put it back with `git checkout -- crates/atrium-daemon/src`, never commit it):
   - (a) In `refresh_thread`, `tokio::time::sleep(Duration::from_millis(200)).await` just before `notifier.notify`. All five must pass. `dev`'s versions of the switches test (at `f1`), `a_session_that_cannot_start_...` and `the_inbox_stream_...` must fail. This is the race, made certain.
   - (b) The same sleep in `refresh_thread`, right after its lock is taken. All five must pass. `dev`'s versions of the switches test, `a_session_that_cannot_start_...`, `a_dead_provider_...` and `a_stopped_session_...` must fail.
   - (c) (a), and `NotifySwitches::enabled` returns `true` for `Failed`: the switches test must fail (`f3`).
   - (d) `enabled` returns `true` for `Approval`, then for `Question`: the switches test must fail (`a2`, `q3`).
   - (e) (a), and `focused` is always `false` in `thread_changed`: `the_inbox_stream_...` must fail at its end.
   - (f) `notify` called twice: the switches test, `a_session_that_cannot_start_...` and `the_inbox_stream_...` must fail.
   - (g) `notify` not called for `Failed`: the switches test and `a_session_that_cannot_start_...` must fail, after 20 s, with the list that shows what is missing.
   - (h) `thread_changed` gives `Question` for `NeedsApproval`: the switches test and `the_inbox_stream_...` must fail.

## Not covered
- `posted` doesn't compare the titles. `the_inbox_stream_...` still checks its one title, as before.
- `NotifyReason::ChecksFailed` has no switch in these tests.

## Found on the way, already on `dev`
The early reads in `sessions.rs` were found in round 1 and are fixed here. Nothing else is open, except the fixed sleep for the archived thread described above.

## Verified (orchestrator, macOS)
- Format and clippy are clean. `atrium-daemon`: 131 passed, 0 failed, 76 ignored.
- The defects (a) to (h) behave as predicted above. `dev`'s versions of the tests fail under (a) and (b).
- The issue's test, alone, 1,200 runs at 16 at a time on 10 cores: 1,200 passed. The five changed tests, 240 runs each at the same load: all passed.
