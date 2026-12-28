# contract-s16-macos review, round 9 (Claude Sonnet)

Reviewed by a fresh, read-only Claude Sonnet subagent, because Gemini's quota is used up: the exception to the pairing rule in D-P016.

## Verdict

**request changes**

## Findings

1. **The new interim-rule line gives a wrong text for `ATRIUM_DAEMON`, and a pid to ends that have none.** (`docs/contracts/m2-stage1.md:955`; also :956, :1003, :1329)
   - The line lists seven ends and says for all of them: "as on Linux today, with the next line's text". The next line's text is "Atrium couldn't verify its daemon (<path>, process <pid>)".
   - `ATRIUM_DAEMON` case: on `dev`, Linux doesn't say that. `chosen_daemon` (`app/src-tauri/src/bridge.rs`) returns `InvalidInput` with "ATRIUM_DAEMON points to <chosen>, but this app only accepts the daemon at <sibling>: unset it, or build the daemon there". The client shows it as a failed start (`is_transient_start_error`, `crates/atrium-client/src/connection.rs:148`). No daemon was started or verified, so there is no verified path and no pid. The test `daemon_override_fixture` in `app/src-tauri/tests/m2s1_bridge.rs` expects this message with the check active, and requirement 5 (:1329) says `ATRIUM_DAEMON` "stays as it is". One implementer keeps that message ("as on Linux today"). Another replaces it with the "couldn't verify" text ("with the next line's text"). The row "every line of the table, word for word" (:1003) can't be written.
   - No-pid cases: "the check gives no pid" (`connection.rs:364`) and "a replacement has no pinned process" (`app/src-tauri/src/upgrade.rs:259`) have no pid on Linux today, and the next line's rule for leaving the pid out names only a failed `verify_daemon_peer`. The same list has that failure too, which the next line says has no pid.
   - Fix: end the line with, for example: "as on Linux today. Where that is "couldn't verify", the text has the pid only as the next line says, and never where there is none. `ATRIUM_DAEMON` keeps its own message."

## Already on dev

- A half-closed connection counts as an ended peer when a check has failed (`closes`, `app/src-tauri/src/upgrade.rs`). The handoff records it.
- On Linux the parser's message of a bad first frame reaches the window (`connection.rs`); the contract names it.
- On macOS a program that the app starts can get the app's own connection; the handoff records it.

## Checked and fine

- Round 8's finding 1 is closed: the next line now says whose path and pid the text has, for "another process answers now", for `Upgrade` and for a second failed `verify_daemon_peer`.
- Round 8's finding 2 is closed: the check without a pid and the same process after an `exec` are in the table. What is left is the wording of the interim line (finding 1).
- The findings of rounds 5 to 7 are still closed.
- The other lines of the table are real changes against `dev`, sit at the right place, and don't contradict step 7, the four rules or a Test row. No missing change found.
- "on Linux" for the exited pinned process matches `exited` in `upgrade.rs`, which always answers no on macOS.
- Ownership and order (19, 20, 07b, 18) and §8 are unchanged by this round's diff and agree.
- Names and constants quoted match `dev`; `peer.rs` agrees with what the contract says of `before_hello`, `after_reply`, `is_same_process`, `Closed` and `own_daemon`.
- No contradiction found with `m1.md` §4, S10, S13 or S17. No security or approval default changes, and nothing gets weaker than on `dev`.
