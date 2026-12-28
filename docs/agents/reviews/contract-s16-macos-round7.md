# contract-s16-macos review, round 7 (Claude Sonnet)

Reviewed by a fresh, read-only Claude Sonnet subagent, because Gemini's quota is used up: the exception to the pairing rule in D-P016.

## Verdict

**request changes**

## Findings

"contract" is `docs/contracts/m2-stage1.md`; "connection.rs" is `crates/atrium-client/src/connection.rs`.

1. **An unsafe socket is "unreachable" under the first table, not refused.** (contract:955, 957; connection.rs:340-356)
   - On `dev`, `connect` runs `verify_socket` first and refuses before it connects. The table puts "no socket file, or the connection can't be made" above "the socket's file isn't safe to use", and the first line that fits decides.
   - Case: the socket's folder is open to other users and a dead daemon left its socket there, or the path holds a plain file. The connection fails, so line 955 fits: the app retries for ever and starts a daemon. `dev` stops with "isn't safe to use" and starts nothing. That is weaker than `dev`.
   - Fix: the order of the code: "no socket file, or no folder" (unreachable), then "isn't safe to use" (refused), then "the connection can't be made" (unreachable).

2. **A failed start that may pass is now a refusal.** (contract:956; connection.rs:147-157, 281-286)
   - On `dev`, `is_transient_start_error` lets the app go on trying when the start failed but another daemon is there: `AddrInUse`, "another daemon is already running", somebody listened on the attempt before, or the socket takes a connection now.
   - The line says that an `atriumd` that can't be started is refused, without that exception.
   - Case: a daemon that is ending has stopped listening and still holds the lock. The started one exits with "another daemon is already running". By the table the app stops until the user asks; on `dev` it tries again and gets in.
   - Fix: "... `atriumd` can't be started and no other daemon is there (`is_transient_start_error`, as today)", and unreachable otherwise. `InvalidInput` stays a refusal.

3. **"A newer request takes its place" is the last line, so an earlier line wins.** (contract:994; `app/src-tauri/src/upgrade.rs`, `replace`, the `superseded` check right after `stop`)
   - On `dev`, a call that was overtaken returns `Ok` before its error is looked at.
   - Case: the user asks for the replacement, the fresh connection hangs, and the user reconnects. The old call later ends without an answer. Line 988 fits first, so "The older daemon didn't answer. Try again." appears over the new connection. `dev` shows nothing.
   - Fix: move line 994 to the top of the replacement table, after "no daemon of another version had refused the app", and say that it applies to every later line.

4. **A signalled protocol 2 daemon has no line once the signal is sent.** (contract:992-993)
   - Both lines begin with "accepted", which the contract uses for "replacement accepted". For protocol 2 on Linux nothing is accepted: the pidfd is signalled and the app waits for the lock in the same way (`upgrade.rs`, `stop`, then `wait_for_exit`).
   - Case: the signalled daemon still holds the lock after `REPLACE_LIMIT`. `dev` says "the older daemon is still running; ...". In the table no line fits.
   - Fix: "accepted, or signalled, and ..." in both lines.

5. **The fresh connection whose peer has ended fits two lines.** (contract:986, 988)
   - Line 986 ("the fresh connection fails a check") comes before line 988 ("everything that is unreachable in the table above"). In the first table an ended peer is a check that failed and is nevertheless unreachable.
   - Case: the old daemon exits while `verify_daemon_peer` runs on the fresh connection, and the look at the lock and the process does not yet show it gone. One implementer says "The older daemon didn't answer. Try again." Another keeps `same_daemon` of `dev`, which "never answers `Gone`", reads line 986 first and says T1.
   - Fix: line 986: "the table above refuses the fresh connection, or its first frame ...", or put line 988 above it.

## Already on dev

- The client takes a half-closed connection for an ended peer at a check that failed (`closes` in `upgrade.rs`), although the process may live on. The contract's "the end of the stream" (contract:950) keeps that.
- On Linux the parser's message of a bad first frame reaches the window (connection.rs:468); the contract names it.
- The app's own connection can reach a program that the app starts on macOS (the handoff records it).

## Checked and fine

- Round 6's finding 1: closed. A proven end at the second look is unreachable, `after_reply` errors are no proof, and there is a row.
- Finding 2: closed. 07b writes the hostile versions, and 13b's sentence names it.
- Findings 3 and 4: the user check keeps the socket's path and a replacement that isn't accepted has its own text with only the fixed words. The gaps that remain in the tables are findings 1 to 5.
- Finding 5: closed. The hook row and the two extra frame kinds are there.
- The other lines of the first table match `connect`, `same_user` and `Upgrade` on `dev`, or change a text in a way that M2S1-18 owns. `by_exit` covers every `verify_daemon` error on Linux except another user, as contract:960 says.
- `PeerError::Closed`, §3.5 and `peer.rs` agree. No exhaustive match on `PeerError` breaks.
- §2, S16 and §8 agree on 19, 20, 07b and 18. `atriumd`'s `main` is a plain function, so "first statement" means before any thread.
- No contradiction found with `m1.md` §4, S10, S13 or S17. No approval default changes.
