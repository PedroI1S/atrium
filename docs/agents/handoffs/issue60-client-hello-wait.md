# issue60-client-hello-wait handoff

The client now waits 8 s for the answer to its `Hello`. A full daemon lets the app wait up to 6 s for a place, so the app no longer gives up just before one frees. If no place frees in that time, the daemon says "too many clients". The app tries again if the daemon is of its own version, and stops if it is of another. All points of the brief, the second round and review round 1 are written. What was run is under "Verified".

## What changed
**`crates/atrium-client/src/connection.rs`**
- **`ANSWER_TIMEOUT`** is `HELLO_TIMEOUT` + 3 s = 8 s: the daemon's `APP_PLACE_WAIT` (`HELLO_TIMEOUT` + 1 s) and 2 s for a slow machine. It follows `HELLO_TIMEOUT` (`atrium-protocol`) if that changes.
- **`connect`** takes this limit as a parameter, so that a test can pass a shorter one. Both callers, `run` and `replace_hello`, pass `ANSWER_TIMEOUT`.
- **"Too many clients" passes.** With the longer wait the app hears this answer, which it gave up on before at 5 s. For the App role, from a daemon of the client's own version, it now counts as `Unreachable`. Every other `Incompatible` is final, as before: another version (full or not), "unverified client", any other message, any other role.
- **The peer checks come first.** The rule is applied after both checks and the comparison of the pid, so an answer from a peer that fails one is a refusal or `Gone`, whatever it says.
- **`replace_hello`** doesn't take "too many clients" for a daemon that stops (see below).
- **`IO_TIMEOUT`** stays 5 s for connecting, for writing `Hello` and for later writes. They don't wait for a place: the daemon accepts a connection before it looks for one, and `Hello` fits in the socket's buffer.

**`crates/atrium-client/src/delivery.rs`, `app/src/daemon/types.ts`:** the comments about too many clients.

## A full daemon of the app's own version, before and now
Another version is under "What a user can still notice".

| | Before | Now |
|---|---|---|
| A place frees in time | The app could give up at 5 s, just before | It gets in on its first try |
| No place frees in 6 s | It gave up at 5 s and tried again | It hears "too many clients" at 6 s and tries again |
| The daemon says "too many clients" at once | Final, and the banner blamed another version | It tries again |

**The start hook and the backoff** are the ones of every `Unreachable`, which is also what giving up at 5 s was. The hook runs after failed attempts 1, 5, 7, 11, 21, 41 and so on. The daemon that it starts finds the lock taken and ends, which isn't shown as a failure. After each failed attempt, the first included, there is a wait: 50 ms, 100 ms, and so on up to 1 s. So there is no loop without a wait when the daemon answers at once. The window shows "Connecting" all the time.

## `replace_hello` and "too many clients"
It talks to a daemon of another version, so the new rule for `run` doesn't reach it. A full daemon refuses without reading `Hello`, so it doesn't stop.
- **On `dev`:** after 5 s of waiting it returned the error `unverified(socket)`. An answer that came at once was taken for "it stops": `Ok`, which was wrong.
- **With the longer wait alone** (`b77fd3ec`) the answer at 6 s would have been `Ok` too.
- **Now** it returns `unverified(socket)` in both cases, the same error as after 5 s on `dev`.

## What a user can still notice
- **A full daemon of another version** (the app was upgraded, and no place of the old daemon frees in 6 s):
  - **Before,** the app gave up at 5 s and stayed "Connecting". The banner for another version came only once it got a place.
  - **Now** the app stops at 6 s with that banner, "The background service is from another version of Atrium", and "too many clients" in its text. That is true, but the app doesn't try again by itself.
  - **"Restart it"** (protocol 3 or later) works once a place is free. While the daemon stays full, it fails after about 6 s with "Atrium couldn't verify its daemon (<socket>)", and the user can press it again. The message doesn't say that the daemon is full; it is the one that `replace_hello` gave after 5 s before.
- **A daemon that accepts and never answers:** each try takes 8 s instead of 5 s.
- Nothing changes when the daemon welcomes the app or isn't there.

## Tests
**`connection.rs`** (about 0.2 s together)

| Test | What it shows |
|---|---|
| `the_app_gets_the_place_of_a_silent_connection_on_its_first_try` | `MAX_CONNECTIONS` silent connections hold all places of a scripted daemon. They free when the app has waited for all of `APP_PLACE_WAIT`, and its one `connect` succeeds. |
| `the_client_waits_longer_than_a_full_daemon_lets_the_app_wait` | `ANSWER_TIMEOUT` is at least 1 s above `APP_PLACE_WAIT`. |
| `a_daemon_that_never_answers_is_given_up_when_the_wait_is_over` | `connect` ends as `Unreachable` after the limit it was given, not after `IO_TIMEOUT`. |
| `the_message_of_a_full_daemon_is_the_one_the_protocol_fixes` | The client's text is the one in the comment on `MAX_CONNECTIONS` in `limits.rs`. |

**`tests/m2s1_client.rs`**

| Test | What it shows |
|---|---|
| `a_full_daemon_is_tried_again_with_backoff_until_a_place_frees` | Four answers "too many clients" at once, then a place: the app connects, after at least 750 ms of waits and one call of the hook. |
| `every_other_incompatible_answer_is_never_tried_again` | Final: another version that is full, "unverified client" from the same version, and the Dev role at a full daemon. |
| `a_full_daemon_is_never_reported_as_replaced` | `replace_hello`: "protocol version mismatch" is `Ok`, "too many clients" is the error above. |
| `a_refusal_by_the_check_is_never_tried_again` (one case more) | The second check refuses a peer that said "too many clients": final. |
| `s16_fabricated_handshake_pid_is_dropped` (one case more; ignored on macOS) | The same for an answer that names another pid. |

**How the first test avoids 6 real seconds:** it subtracts `APP_PLACE_WAIT` from `ANSWER_TIMEOUT` and gives `connect` what is left (2 s). With the old limit nothing is left, so it fails on any machine. With the new one it passes unless the machine stalls for about 2 s. Tokio's paused time needs its `test-util` feature in `crates/atrium-client/Cargo.toml`, which this task doesn't own.

**How the second test knows the daemon's number:** `docs/contracts/` has `HELLO_TIMEOUT` but not the extra second. So the test reads the `APP_PLACE_WAIT` line from `crates/atrium-daemon/src/server.rs` with `include_str!`. It fails if that wait grows to more than 7 s, or if the line is written another way; the message then says what to do. **Whoever changes that line in `atrium-daemon` will meet this test.**

## To see them fail
All edits are in `connection.rs`; undo each one before the next.
- **Old limit:** write `const ANSWER_TIMEOUT: Duration = IO_TIMEOUT;`. The first two tests of `connection.rs` fail, the first with "the app gave up before its place freed". (`HELLO_TIMEOUT` is then unused outside the tests: a warning.)
- **The limit isn't used:** in `connect`, write `within(codec::read_control(&mut reader))` instead of `within_limit(patience, …)`. `a_daemon_that_never_answers_…` fails after 2.5 s with "no other limit applies". (On `7492a0df` it still passed: the test's own limit was `IO_TIMEOUT` too. It is now half of that.)
- **The rule for a full daemon,** the first `Incompatible` arm of the last `match` in `connect`:
  - remove the whole arm: `a_full_daemon_is_tried_again_…` fails after 10 s with "scripted peer timed out";
  - remove one of the three conditions of its guard: `every_other_incompatible_answer_…` fails and names the case (role: `Dev`; version: `App, 4`; message: "unverified client").
- **Replacing:** remove `&& message != TOO_MANY_CLIENTS` in `replace_hello`: `a_full_daemon_is_never_reported_as_replaced` fails.
- **The checks first:** apply the rule above `if let Some(peer) = checked`: the two tests with one case more fail (on macOS only the first of them runs).
- **The text:** change `TOO_MANY_CLIENTS`: `the_message_of_a_full_daemon_…` fails.

## For the verification task
```
cargo fmt --all --check
env CARGO_TARGET_DIR=/Users/pedro/.t-60 cargo clippy -p atrium-client --all-targets -- -D warnings
env CARGO_TARGET_DIR=/Users/pedro/.t-60 cargo test -p atrium-client
```
Repeat the first test of `connection.rs`, for example 20 times, also on a busy machine. `types.ts` has only a changed comment.

## Verified
- **By the orchestrator, on `7492a0df`, macOS:** format and clippy are clean; 72 tests passed, 0 failed, 3 ignored. With seven of the changes above, the tests named there fail. The one for "the limit isn't used" didn't fail; that is fixed since.
- **After `7492a0df`** only that test and this handoff changed. `cargo fmt --all` and `cargo check -p atrium-client --tests` ran without warnings. Still to run: `a_daemon_that_never_answers_…`, with and without its change.

## Not covered
- **That `run` and `replace_hello` pass `ANSWER_TIMEOUT`:** no test would notice another limit there. It would need 6 real seconds or paused time.
- **The real daemon:** its places and its answers are scripted here. `the_app_gets_the_first_place_that_frees_while_silent_sockets_hold_them_all` in `atrium-daemon` tests its side.
- **An app that a full daemon can't verify** hears "too many clients" at once, because a full daemon doesn't say why. It now tries again until a place frees, and only then hears "unverified client", which is final. Before, it stopped at the first answer.
