# issue76-exiting-daemon handoff

A daemon that closes before the client could ask who it is now counts as gone, and the client tries again. All points of the brief are done.

## What changed
`crates/atrium-client/src/connection.rs`: the match on `peer_cred()` moved out of `connect` into `same_user`, and got one more case.

| The system's answer | Before | Now |
|---|---|---|
| This user | Goes on to the check | The same |
| Another user | Refused | The same, same messages |
| `ENOTCONN` | Refused, waits for a click | `Unreachable`, tried again with backoff |
| Any other error | Refused | The same, same messages |

Nothing is sent in any case but the first. The `PeerCheck` comes after it, as before.

**Why `ENOTCONN` is enough:** tokio asks macOS for `LOCAL_PEEREPID` first, and the kernel answers `ENOTCONN` when the connection has no other end any more. Linux keeps the credentials of a peer that closed, so nothing changes there: the handshake finds that it is gone, which was `Unreachable` already.

**The start hook:** `Unreachable` calls it on the first attempt, as for a daemon that closes before it answers `Hello`. If the old daemon still holds its lock at that moment, the new one refuses with "another daemon is already running", which the client already takes for a passing error.

## Tests
- `only_a_peer_that_closed_is_tried_again`: every row of the table, for both roles.
- `a_closed_connection_is_never_refused`: what the system answers for a real connection that was closed.
- `a_daemon_that_closes_before_it_is_named_is_tried_again` (`tests/m2s1_client.rs`): the whole client, both roles. The daemon accepts and closes four times, then welcomes it.

**Without the fix, on macOS:** all three fail. The last one failed in 30 of 30 runs, with CI's log line ("it isn't a process of this user"), and in 0 of 30 with the fix.

## Verification
macOS 27: fmt and clippy (`atrium-client`, `atrium-app`, `--all-targets -- -D warnings`) clean; the tests of both pass (163 passed, 0 failed, 6 ignored, all M2S1-18's). Linux: CI.

## Not covered
- **The test that failed in CI** (`s16_interim_macos_sends_nothing_to_protocol_2`) doesn't fail on this machine: 0 of 100 runs, with the old code as well. That its failure was this race follows from its log line.
- **M2S1-18 (#11):** once the macOS check looks at the connection, a daemon can also go while the check runs, or between the check and the greeting. The check's error has no reason in it, so the client can't tell that from a refusal today.

## Found in review, already on `dev`
The review (`docs/agents/reviews/issue76-exiting-daemon-round1.md`) approved the change with no findings. It named two older bugs, which are issues now (D-P012):
- #78: the start hook isn't called again for about 16 s when the old daemon still held its lock.
- #79: a daemon that exits while the app checks it is refused (Linux now, macOS with #11).
