# issue110-restart-keeps-wait handoff

When a second "Restart it" fails, the app still waits for the older daemon that the first one asked to stop, and connects when it exits. Written and checked with `cargo check` on macOS; **no test has been run**.

## Needed before merging: two tests outside my paths
`app/src-tauri/tests/m2s1_bridge.rs` has two tests that ask for the old behaviour, so they fail with this fix. In both, the second call is refused and the test then expects that nobody waits. I didn't change them, because the brief doesn't own that file.

1. `s16_the_wait_for_an_old_daemon_is_cancelled`, case `"replace"`: the first call's wait now goes on. Remove the case (from the list and from the `match`). The new unit tests cover it.
2. `s16_a_newer_replacement_ends_the_call_before_it`: the first call still ends with `Ok`, but the wait goes on. Change `assert!(!b.awaits_exit())` after `first.unwrap()` to `assert!(b.awaits_exit())`. Better, also write the file `finish` at the end and expect `old.reconnected().await`: that is the issue's own scenario with a real process.

## What changed
Only `app/src-tauri/src/upgrade.rs`.

- **A new call takes the wait over at once.** `replace` used to begin with `cancel()`. It now begins with `take_turn`, which ends the earlier call as before and, under the same lock, starts its wait again in the new call's name. So the wait also runs while the new call is at work, and every way to fail leaves it there. `Leaving` holds what is waited for: the refusal, the daemon and its open lock file.
- **A newer wait replaces it only if it can start.** If the newer call's lock can't be looked at, the call reports that error as before and the earlier wait stays.
- **A request that a newer call overtook still counts** (`hand_over`). The first call can still be asking the daemon when a second one fails. If the daemon then agrees to stop, the first call used to return `Ok` and nobody waited. Now the wait runs in the newest call's name, unless one runs already.
- A reconnect, a newer refusal and the end of the client end the wait as before: it keeps the refusal it was started for.

`next`, `stop`, the pins, the lock checks and the messages are unchanged.

## Tests, and how to see each one fail
All in `upgrade.rs`. Make the change, run the test, undo it.

| Test | Change that makes it fail |
|---|---|
| `a_call_that_fails_leaves_the_wait_before_it` (exit after the second call, and during it) | in `replace`, `self.take_turn(client)` → `self.cancel()`. To see the second round fail too, swap the list to `[true, false]` |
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

The last one fails in the two tests above until they are changed.

## Not covered
- **The Linux code was only read, not compiled:** `linux::a_request_that_fails_leaves_the_wait_before_it` and the Linux half of `no_lock` (it opens `/` with `O_PATH`, which `flock` should refuse).
- An overtaken request has no test on Linux, where the test process can't pass the daemon check. The code is the same. Nor is there one for a turn that passes in the moment between the daemon's answer and the wait.
- The two `interim_` tests rely on macOS's interim rule. M2S1-18 has to remove or rewrite them with the rule.
- If looking at the lock fails later, after a newer wait has taken over, that wait ends with the error, as before. The earlier one isn't brought back.
- The banner: after a failed call it shows its buttons again, while the app still waits. Its texts were out of scope.
