# contract-s16-macos review, round 10 (Claude Sonnet)

Reviewed by a fresh, read-only Claude Sonnet subagent, because Gemini's quota is used up: the exception to the pairing rule in D-P016.

## Verdict

**approve**

## Findings

None.

## Already on dev

- `closes` in `app/src-tauri/src/upgrade.rs` counts a half-closed connection as an ended peer when a check has failed, so a live process that does this is tried again instead of refused. It gets nothing but `Hello`.
- On Linux the parser's message of a bad first frame reaches the window (`crates/atrium-client/src/connection.rs`). The contract names it.
- On macOS a program that the app starts can get the app's own connection (the handoff records it).

## Checked and fine

- Round 9's finding is closed. The interim rule's line now takes Linux's outcome and text, except where the next line changes the text on both systems.
- Each of the seven ends has one text on Linux against `upgrade.rs`, `connection.rs` and `bridge.rs`:
  - failed check: the path that the app looked for;
  - failed lock, another `daemon_pid` and the second check: the next line's text with path and pid, without a pid where `verify_daemon_peer` itself fails;
  - check without a pid: the path that the check gave;
  - replacement without a pinned process: the path that the app looked for;
  - `ATRIUM_DAEMON`: `chosen_daemon`'s own message, which the next line doesn't touch.
- The findings of rounds 4 to 8 stay closed. The round 9 diff changes only that line in the contract.
- The table's other lines are changes against `dev`, sit at the right place and don't contradict step 7, the four rules or a Test row. No missing change found.
- No end found where the app waits or retries for ever against a peer that failed a check, beyond the half-close above. Nothing from an unverified peer is shown, Linux's parser message aside.
- §2, S16 and §8 agree on 19, 20, 07b and 18. The order works, and no requirement was found without an owned path.
- §3.5 and `peer.rs` agree (`before_hello`, `after_reply`, `is_same_process`, `BeforeHello`, `PeerError::Closed`, `OwnDaemon`, `own_daemon`). The limits' sums hold against the values on `dev`.
- No contradiction found with `m1.md` §4, S10, S13 or S17. No security or approval default changes, and nothing found that gets weaker than on `dev`.
