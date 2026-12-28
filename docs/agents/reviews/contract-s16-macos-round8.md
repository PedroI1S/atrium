# contract-s16-macos review, round 8 (Claude Sonnet)

Reviewed by a fresh, read-only Claude Sonnet subagent, because Gemini's quota is used up: the exception to the pairing rule in D-P016.

## Verdict

**request changes**

## Findings

"contract" is `docs/contracts/m2-stage1.md`; "upgrade.rs" is `app/src-tauri/src/upgrade.rs`; "connection.rs" is `crates/atrium-client/src/connection.rs`.

1. **The new text with the pid doesn't say which process when two were looked at, or none.** (contract:955; upgrade.rs:452-481; connection.rs:414-415)
   - The line says "the path and the pid that `verify_daemon_peer` gave". For `same_daemon` and `connect`'s second check, `verify_daemon_peer` runs twice on the way to the refusal.
   - Case A: "another process answers now". The pinned process is P1 and the fresh connection is verified as P2. One implementer names P1, the process that `Upgrade` has pinned. Another names P2. `dev` names neither (`this.path()`, upgrade.rs:477). The table before round 7 said "with that process" (P2), and that is gone.
   - Case B: `connect`'s second check, where `verify_daemon_peer` itself fails this time (macOS: the binary was replaced, so step 5 fails). This run gave no path and no pid. One implementer calls it a "refusal by `connect`'s second check" and uses the first run's pid. Another leaves the text of `dev`, without a pid, because the check failed before `verify_daemon_peer` passed.
   - The row "every line of the table, word for word" (contract:1001) can't be written for either case.
   - Fix: say it in the line, for example: "the path and pid are those of the last `verify_daemon_peer` that passed for this attempt; for 'another process answers now' those of the process that answers now."

2. **The table is not the whole list of changed ends, but requirement 3 says to change nothing else.** (contract:945, 950, 1324, 1325)
   - contract:945 says that every end not named in "Unreachable or refused" stays as on `dev`, and requirement 3 says "make the changes in the table ... and nothing else about how an attempt ends".
   - Requirement 2 changes an end that the table doesn't have: on macOS a `CheckedPeer` without a pid is refused. `dev` accepts it (connection.rs:363).
   - "Replacing an older daemon" changes another: the same process after an `exec` of the same file gets no `Hello` (`is_same_process`, contract:940, 1002). `dev` compares `identity` only (upgrade.rs:457), so it sends `Hello`.
   - Case: an implementer who holds to requirement 3 and contract:945 keeps `original.identity == next.identity` or the `!cfg!(target_os = "macos")` condition.
   - Fix: add both as lines of the table, or write at contract:945 and 1325 "that neither this section, 'Replacing an older daemon' nor requirement 2 changes".

## Already on dev

- A half-closed connection counts as an ended peer when a check has failed (`closes`, upgrade.rs). A process of the user that answers `Incompatible`, closes only its sending half and fails the second check (for example, it doesn't hold the lock) is tried again for ever instead of refused. Nothing more than `Hello` reaches it. contract:948 keeps "the end of the stream" as proof.
- On Linux the parser's message of a bad first frame reaches the window (connection.rs); the contract names it.
- On macOS a program that the app starts can get the app's own connection (the handoff records it).

## Checked and fine

- Round 7's five findings are closed: the text no longer says otherwise for the unsafe socket, the failed start, the overtaken call, the wait after a signal and the ended peer on the fresh connection. The one new text for a replacement is an error like the others, so `superseded` still drops it.
- Round 6's five findings are still closed.
- The table's other lines are real changes against `dev` and sit at the right place. The three fixed words in the brackets are right. No line contradicts step 7 or the four rules.
- §2, S16 and §8 agree on 19, 20, 07b and 18; no path has two owners at once; the order works.
- §3.5 and `peer.rs` agree (`before_hello`, `after_reply`, `is_same_process`, `PeerError::Closed`, `own_daemon`). The diff since round 7 changes only a comment there.
- No contradiction found with `m1.md` §4, S10, S13 or S17. No security or approval default changes, and nothing found that gets weaker than on `dev`.
