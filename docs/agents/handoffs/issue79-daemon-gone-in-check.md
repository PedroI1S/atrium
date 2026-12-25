# issue79-daemon-gone-in-check handoff

A daemon that closes or exits while the app checks it counts as gone, and the client tries again. Everything else that fails the check is still refused. All points of the brief are written.

## What changed
- **`crates/atrium-client/src/lib.rs`:** a `PeerCheck` now fails with a `CheckError`: `Gone`, or `Refused(path)`. Before, it was only the path.
- **`crates/atrium-client/src/connection.rs`:** `Gone` becomes `Unreachable` (backoff and start hook), at both checks. `Refused` is final, with the same message.
- **`app/src-tauri/src/upgrade.rs`:** when the check fails, `Flaw::gone` looks for proof. There are two:
  1. **The connection:** reading it gives its end, or `ECONNRESET`. That is what Linux says when the peer never accepted the connection or left something unread.
  2. **The pinned process:** `ESRCH` from the pidfd (Linux). Only when the process was verified and the lock was wrong, because the pin exists only then.

**The wait:** a check that failed looks for up to 200 ms before it refuses. A process that exits loses its executable first, and a daemon its lock, and the system closes the connections a moment later. Without the wait, most crashes would still be refused. The wait blocks the client's thread, like the rest of the check, and makes a refusal up to 200 ms later. A check that passes doesn't wait.

**Why `Gone` isn't logged:** nobody was refused, and a daemon that keeps closing would add a line each time. Refusals are logged as before.

## Each outcome of the check
"Closed" is proven as above, within 200 ms. The rows hold for both checks.

| What the check finds | Peer | Before | Now |
|---|---|---|---|
| All fine | any | Goes on | The same |
| The process can't be inspected, or has a wrong path, owner or mode | open | Refused | Refused, same message and log |
| The same | closed | Refused | **Gone** |
| Verified, but the lock is free, names another process or can't be read | open, lives | Refused | Refused, same message and log |
| The same | closed, or the pin says it exited | Refused | **Gone** |
| Another user's process | any | Refused | Refused |
| `Unsupported`, development install on macOS (interim rule) | any | Passes | Passes |
| `Unsupported` anywhere else | any | Refused | Refused |
| The greeting names another pid, or the second check finds another process | any | Refused | Refused |

**After `Incompatible`** a daemon closes the connection by design, also when it goes on living. If the second check fails then, it counts as `Gone`. That costs one more try: the next connection is still open at the first check, so whatever was wrong is refused there.

**Replacing** (`replace_hello`, `Upgrade::replace`) doesn't use `Gone`: its check refuses as before, with the same messages and no wait, and `Upgrade::next` decides what became of the old daemon. If some other check answered `Gone` there, `replace_hello` returns an error and never reports a stop.

## What a hostile process can do with it
A process on the socket that fails the check can close the connection, or only its sending side. Instead of a refusal it then gets another try.
- It gets no `Hello`, no command and no trust. `Gone` can't let a peer pass, and the next connection is checked from the beginning.
- It can keep the app at "connecting", and make it run its own start hook on the usual schedule (#78). A process that the system can't name (macOS), or that closes before it answers `Hello`, can do that already.
- **What it does gain on Linux:** by closing each time it can avoid the message "Atrium couldn't verify its daemon". A process that wants the user to see nothing could already stay off the socket, and one that stays connected is refused.
- It can't make a loop without a wait: the attempt count grows until a handshake is complete. A peer that sends without end is cut off after 200 ms.

## Tests
**Both systems**
- `m2s1_client.rs`:
  - `a_daemon_that_is_gone_when_checked_is_tried_again`: gone at the first check, and at the second after `Welcome` and after `Incompatible`; then the next daemon is accepted.
  - `a_refusal_by_the_check_is_never_tried_again`: the same three, refused.
  - `a_daemon_that_always_goes_during_its_check_is_not_hammered`: the backoff, at both checks.
  - `a_replacement_that_meets_a_daemon_that_has_gone_is_an_error`.
- `upgrade.rs`: `a_failed_check_is_gone_only_when_the_peer_closed` and `a_connection_that_was_never_accepted_closes_with_its_daemon`, on real sockets.
- `m2s1_bridge.rs`: `s16_a_daemon_that_exits_while_it_is_checked_is_tried_again`, a real process and the whole bridge, at both checks. On macOS the interim rule doesn't look at the lock, so there it passes without the fix too.

**Linux only** (`upgrade.rs`)
- `a_daemon_that_exits_before_its_check_is_tried_again`: the whole client; a real process exits between `connect` and the check.
- `a_daemon_that_exits_during_its_check_is_gone`: a process killed at any point of the check.
- `a_free_lock_is_a_refusal_until_the_process_has_exited`: the pin, with the connection still open.

**Expected to fail without the fix:** all of them except `a_refusal_by_the_check_is_never_tried_again`, `a_replacement_that_meets_a_daemon_that_has_gone_is_an_error`, and the bridge test on macOS. The tests use the new type, so `dev`'s code doesn't compile with them. To see them fail:
- in `connection.rs`, let `unchecked` answer `failed("gone")` for `Gone`: the two other tests of `m2s1_client.rs` fail on both systems;
- in `upgrade.rs`, let `closes` return `false`: its two tests for both systems fail.

## For the verification task
```
cargo fmt --all --check
env CARGO_TARGET_DIR=/Users/pedro/.t-79 cargo clippy -p atrium-client -p atrium-app --all-targets -- -D warnings
env CARGO_TARGET_DIR=/Users/pedro/.t-79 cargo test -p atrium-client -p atrium-app
```
`atrium-app` needs `app/dist/index.html`; a one-line placeholder is there (git-ignored). Repeat the new tests, for example 20 times: some depend on time.

So far only `cargo fmt --all` and `cargo check -p atrium-client -p atrium-app --tests` ran, on macOS, without warnings.

## What only Linux CI can show
- That the Linux code compiles: `exited`, `Old::gone`, part of `same_daemon`, the `linux` test module and one assertion in `m2s1_bridge.rs`. This Mac has no Linux toolchain.
- `ECONNRESET` from a connection that was never accepted, and that 200 ms are enough between the lost executable and the closed connection.
- The older S16 tests against a live daemon that is refused (`s16_a_free_lock_signals_nobody_and_accepts_nobody` and those next to it). They now go through the wait.

## Not covered
- **The process has exited, was never verified, and another process still holds its end of the connection:** refused. `verify_daemon_peer` drops its pin and answers with a text, so nothing proves the exit. It should be rare: only a child that inherited the socket can cause it. The fix would be a `PeerError` variant for "exited" in `crates/atrium-host/src/peer.rs` (contract; #45 and #11 own it).
- **macOS (#11):** the connection's proof and `CheckError` work there as they are. Its pin has no way to ask whether the process exited, so `exited` answers `false` there until M2S1-18 adds one. An exit that its check finds must come as `PeerError::Inspect`; `Flaw::of_process` never retries the other errors.
- A daemon that takes longer than 200 ms from the failed check to its closed connection is refused, as before.

## For the contract's owner
S16 says that a peer that exits during the check "is refused". It still gets nothing, but the app now tries again instead of showing the refusal. The code needs no contract change; the text could say so when S16 is next edited.

Nothing else was found that was already on `dev`.

## Verified (orchestrator, macOS)
- Format and clippy are clean. `atrium-client` and `atrium-app`: 172 passed, 0 failed, 6 ignored. The whole workspace compiles.
- With `Gone` handled as a failure in `connection.rs`, `a_daemon_that_is_gone_when_checked_is_tried_again`, `a_daemon_that_always_goes_during_its_check_is_not_hammered` and `a_replacement_that_meets_a_daemon_that_has_gone_is_an_error` fail. With `closes` returning `false`, its two tests in `upgrade.rs` fail.
- The new tests of `m2s1_client.rs` and all of `upgrade.rs`, 20 times: all passed.
