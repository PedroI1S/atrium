# issue60-client-hello-wait handoff

The client now waits 8 s for the answer to its `Hello`. A full daemon lets the app wait up to 6 s for a place, so the app no longer gives up just before one frees. All points of the brief are written; no test has run yet.

## What changed
Only `crates/atrium-client/src/connection.rs`:
- **`ANSWER_TIMEOUT`** is `HELLO_TIMEOUT` + 3 s = 8 s: the daemon's `APP_PLACE_WAIT` (`HELLO_TIMEOUT` + 1 s) and 2 s for a slow machine. It follows `HELLO_TIMEOUT` (`atrium-protocol`) if that changes.
- **`connect`** takes this limit as a parameter, so that a test can pass a shorter one. Both callers, `run` and `replace_hello`, pass `ANSWER_TIMEOUT`.
- **`replace_hello`** had the same fault, because it also opens a new connection that may have to wait for a place. It gets the same limit.
- **`IO_TIMEOUT`** stays 5 s for connecting, for writing `Hello` and for later writes. They don't wait for a place: the daemon accepts a connection before it looks for one, and `Hello` fits in the socket's buffer.

The checks of the peer and what counts as `Unreachable` or `Refused` are unchanged.

## What a user can notice
- **A daemon that is full of greeted connections:** the app now hears the daemon's answer after 6 s, `Incompatible` with "too many clients". It then stops trying until asked, as `ConnectionState::Incompatible` documents. Before, it gave up after 5 s, never heard the answer and kept trying, so it connected by itself once a place was free. The banner for `Incompatible` says that the service is "from another version of Atrium" and offers to restart it, which is wrong here. Every limit above `APP_PLACE_WAIT` has this effect. **It needs a decision:** a fix would be in the client's handling of this answer or in the banner, and the brief keeps both out of this task.
- **A daemon that accepts and never answers:** each try takes 8 s instead of 5 s. The start hook and the backoff follow as before.
- Nothing changes when the daemon answers or isn't there.

## Tests
All in `connection.rs`. They take about 0.2 s together.

| Test | What it shows |
|---|---|
| `the_app_gets_the_place_of_a_silent_connection_on_its_first_try` | `MAX_CONNECTIONS` silent connections hold all places of a scripted daemon. They free when the app has waited for all of `APP_PLACE_WAIT`, and its one `connect` succeeds. |
| `the_client_waits_longer_than_a_full_daemon_lets_the_app_wait` | `ANSWER_TIMEOUT` is at least 1 s above `APP_PLACE_WAIT`. |
| `a_daemon_that_never_answers_is_given_up_when_the_wait_is_over` | `connect` ends as `Unreachable` after the limit it was given, not after `IO_TIMEOUT`. |

**How the first test avoids 6 real seconds:** it subtracts `APP_PLACE_WAIT` from `ANSWER_TIMEOUT` and gives `connect` what is left (2 s). With the old limit nothing is left, so it fails on any machine. With the new one it passes unless the machine stalls for about 2 s. Tokio's paused time needs its `test-util` feature in `crates/atrium-client/Cargo.toml`, which this task doesn't own.

**How the second test knows the daemon's number:** `docs/contracts/` has `HELLO_TIMEOUT` but not the extra second. So the test reads the `APP_PLACE_WAIT` line from `crates/atrium-daemon/src/server.rs` with `include_str!`. It fails if that wait grows to more than 7 s, or if the line is written another way; the message then says what to do. **Whoever changes that line in `atrium-daemon` will meet this test.**

## To see them fail
- **Old limit:** write `const ANSWER_TIMEOUT: Duration = IO_TIMEOUT;`. The first two tests fail, the first with "the app gave up before its place freed". (`HELLO_TIMEOUT` is then an unused import outside the tests: a warning.)
- **Third test:** in `connect`, write `within(codec::read_control(&mut reader))` instead of `within_limit(patience, …)`. It fails after 5 s with "no other limit applies".

## For the verification task
```
cargo fmt --all --check
env CARGO_TARGET_DIR=/Users/pedro/.t-60 cargo clippy -p atrium-client --all-targets -- -D warnings
env CARGO_TARGET_DIR=/Users/pedro/.t-60 cargo test -p atrium-client
```
Repeat the first test, for example 20 times, also on a busy machine.

So far only `cargo fmt --all` and `cargo check -p atrium-client --tests` ran, on macOS, without warnings.

## Not covered
- **That `run` and `replace_hello` pass `ANSWER_TIMEOUT`:** no test would notice another limit there. It would need 6 real seconds or paused time.
- **The start hook and the backoff after a daemon that never answers:** not tested for this case. The code after `Unreachable` is unchanged, and other tests cover it.
- **The real daemon:** the first test scripts its places. `the_app_gets_the_first_place…` in `atrium-daemon` tests the daemon's side.
