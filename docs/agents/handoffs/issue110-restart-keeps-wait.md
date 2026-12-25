# issue110-restart-keeps-wait handoff

When a second "Restart it" fails, the app still waits for the older daemon that the first one asked to stop, and connects when it exits. Written and checked with `cargo check` on macOS; **no test has been run**.

## What changed
The fix is only in `app/src-tauri/src/upgrade.rs`.

- **A new call takes the wait over at once.** `replace` used to begin with `cancel()`. It now begins with `take_turn`, which ends the earlier call as before and, under the same lock, starts its wait again in the new call's name. So the wait also runs while the new call is at work, and every way to fail leaves it there. `Leaving` holds what is waited for: the refusal, the daemon and its open lock file.
- **A newer wait replaces it only if it can start.** If the newer call's lock can't be looked at, the call reports that error as before and the earlier wait stays.
- **A request that a newer call overtook still counts** (`hand_over`). The first call can still be asking the daemon when a second one fails. If the daemon then agrees to stop, the first call used to return `Ok` and nobody waited. Now the wait runs in the newest call's name, unless one runs already.
- A reconnect, a newer refusal and the end of the client end the wait as before: it keeps the refusal it was started for.

`next`, `stop`, the pins, the lock checks and the messages are unchanged.

## The old rule, "a refused call leaves no wait"
Two tests in `app/src-tauri/tests/m2s1_bridge.rs` asked for it. The orchestrator gave them to this task after the first round:
- `s16_the_wait_for_an_old_daemon_is_cancelled`: the case `"replace"` is gone. A reconnect, a shutdown and dropping the bridge stay.
- `s16_a_newer_replacement_ends_the_call_before_it` is now `s16_a_newer_replacement_that_fails_leaves_the_wait_before_it`. It is the issue's scenario with a real process: the first call ends with `Ok`, the wait goes on, and the app connects when the process finishes. The M2S1-09 handoff and review still use the old name; I left those records alone.

Nothing else relies on the old rule (read, not run):
- **The rest of `m2s1_bridge.rs`:** the other tests that expect no wait after `replace` make only one call on a new bridge, so there is no earlier wait to keep.
- **`bridge.rs`:** `replace` passes the call on. `cancel` is called only when the bridge is dropped, which still ends every wait; no `replace` can be running then, because it borrows the bridge. `awaits_exit` is the only caller of `is_waiting`, and only tests call it. The unit test that calls `replace` has no earlier wait.
- **`lib.rs`:** `replace_daemon` only passes the answer on.
- **Pop-outs:** `replace_daemon` refuses every window but the main one, and the banner shows them no buttons.
- **The banner** (`ConnectionBanner.tsx`): after an error it shows its buttons again. It doesn't ask whether the app waits.

## Tests, and how to see each one fail
In `upgrade.rs`, except the first. Make the change, run the test, undo it.

| Test | Change that makes it fail |
|---|---|
| `s16_a_newer_replacement_that_fails_leaves_the_wait_before_it` (`m2s1_bridge.rs`) | in `replace`, `self.take_turn(client)` → `self.cancel()` |
| `a_call_that_fails_leaves_the_wait_before_it` (exit after the second call, and during it) | the same. To see the second round fail too, swap the list to `[true, false]` |
| `interim_a_request_that_fails_leaves_the_wait_before_it` (macOS) | the same |
| `linux::a_request_that_fails_leaves_the_wait_before_it` (Linux) | the same |
| `a_call_that_fails_starts_no_wait_of_its_own` | in `Wait::next_turn`, remove `self.leaving = Weak::new();` |
| `a_wait_that_a_failed_call_left_ends_with_its_refusal` | in `start_wait`, `refusal: leaving.refusal` → `refusal: client.connection_now().1` (fails after 10 s) |
| `only_a_newer_wait_that_starts_replaces_the_one_before` | in `wait_for_exit_with`, remove the `if let Err(error) = released(..)` block; or in `start_wait`, remove `earlier.abort();` (fails after 10 s) |
| `interim_a_request_that_a_failed_call_overtook_is_waited_for` (macOS) | in `replace`, remove `self.hand_over(client, leaving);` after `if stopped.is_ok()` |

Three older tests only have new arguments for `wait_for_exit`.

## To verify
On macOS and on Linux:

```
cargo fmt --all --check
cargo clippy -p atrium-app --all-targets -- -D warnings
cargo test -p atrium-app --lib upgrade::
cargo test -p atrium-app --test m2s1_bridge
```

## Not covered
- **The Linux code was only read, not compiled:** `linux::a_request_that_fails_leaves_the_wait_before_it` and the Linux half of `no_lock` (it opens `/` with `O_PATH`, which `flock` should refuse).
- An overtaken request has no test on Linux, where the test process can't pass the daemon check. The code is the same. Nor is there one for a turn that passes in the moment between the daemon's answer and the wait.
- The two `interim_` tests rely on macOS's interim rule. M2S1-18 has to remove or rewrite them with the rule.
- If looking at the lock fails later, after a newer wait has taken over, that wait ends with the error, as before. The earlier one isn't brought back.
- The banner: after a failed call it shows its buttons again, while the app still waits. Its texts were out of scope.
