# contract-s16-macos review, round 6 (Claude Sonnet)

Reviewed by a fresh, read-only Claude Sonnet subagent, because Gemini's quota is used up: the exception to the pairing rule in D-P016.

## Verdict

**request changes**

## Findings

"contract" is `docs/contracts/m2-stage1.md`.

1. **A daemon that ends right after its reply is now "refused" instead of tried again.** (contract:934-935, 951, 1309)
   - On `dev`, `connect` in `crates/atrium-client/src/connection.rs` runs the check a second time after the reply, and `CheckError::Gone` there means "try again" (`unchecked`; `Upgrade::checker` in `upgrade.rs` answers `Gone` when the peer is proven closed).
   - The new text allows "unreachable" only before `Hello`, or while the first frame isn't whole. Everything later is refused, "the lock included".
   - Case: `atriumd` gets SIGTERM just after it wrote `Welcome`. The lock is free at the second look. An implementer who follows the contract shows "Atrium couldn't verify its daemon (<path>, process <pid>)" and stops trying. One who keeps the code of `dev` reconnects. No Test row tells them apart.
   - Fix: under "Unreachable", add: after the reply has passed step 7.3 (on Linux, once it is read), a second look at the lock that proves the peer closed or exited (`CheckError::Gone`) is unreachable, as today. Add a row: the peer closes and frees the lock between its reply and that look, and the app tries again.

2. **Nobody writes the hostile versions of M2S1-07b's new macOS rows.** (contract:1005-1008, 1244, 1284, 1314)
   - The Test now has S16 macOS rows of M2S1-07b (a byte after `Hello` or descriptor 2 with `replace`; a child's binary frame).
   - M2S1-13b leaves out all of S16's macOS rows, and says that 18, 19 and 20 write their hostile versions. M2S1-18 excludes 07b's rows by name. 07b's requirement 6 only says "pass".
   - Fix: in 07b's requirement 6, "pass its S16 rows on a Mac, and write the hostile versions of the macOS ones"; name 07b in M2S1-13b's sentence.

3. **Some refusals have none of the three texts.** (contract:935, 949-952)
   - "Refused" includes another user's process. That check is the client's own (`same_user` in `connection.rs`), before `verify_daemon_peer`. It names the socket's path, and the client has no install path and no verified pid.
   - Case: one implementer keeps "Atrium couldn't verify its daemon (<socket>)". Another moves the user check behind the `PeerCheck`, or passes the install path to the client, to say "<dir>/atriumd". Both claim to follow "says exactly one of these".
   - Fix: say that a failed user check keeps the first text with the socket's path (or say which other path, and who passes it).

4. **The window's text for a replacement that isn't accepted isn't given.** (contract:944, 990)
   - "Any other answer is an error that the window shows." On `dev`, `replace_hello` turns every such answer into "Atrium couldn't verify its daemon (<socket>)".
   - Case: the old daemon answers "protocol version mismatch" (any daemon before M2S1-07b). One implementer keeps that verification text, although no check failed and it isn't one of the three texts. Another shows the daemon's message, or writes a new sentence.
   - Fix: give the exact text, for example "The older daemon didn't accept the replacement (<message>)", with the message limited to the three fixed words, and add it to the row at contract:990.

5. **Two rules of step 7 have no row, and each can fail open with every row passing.** (contract:917, 921, 923, 985)
   - "Open" descriptors: an implementation that treats any `proc_pidfdinfo` error, or an answer of another size, as "not the connection" passes all rows, and sends `Hello` without having looked.
   - A first frame that isn't a control frame or is over its limit: the row has only "a frame that can't be parsed". On `dev`, `connect` returns early for both, with "the daemon's handshake is invalid: ..." or "exceeded the handshake size limit". An implementation that leaves these two paths, without `after_reply`, passes every row.
   - Fix: add a row with a `test-support` hook that makes one descriptor's query fail with another error: `before_hello` fails and no `Hello` is sent. Add a non-control frame and an over-limit frame to the row at contract:985, each expecting the refusal text.

## Already on dev

- On macOS the app's own connection has the same gap between creation and close-on-exec for programs that the app starts (the handoff records it; it needs an issue).
- On Linux the client puts the parser's message of a bad first frame into the window's text (`connection.rs`).

## Checked and fine

- Round 5's nine findings: all closed. The gaps left by the new text of 8 are findings 3 and 4. Round 4's ten answers still hold.
- Rule 4 without a lock: every start in `atriumd` on `dev` is covered (`spawn_recorded`, both version queries, `CommandNotifier`, `Pty::spawn`; the login shell runs before `bind`; the `systemctl` query is Linux only; the other starts are tests or the app's). The `07a` and `#68` branches add none. The list is allocated in the parent, and the child makes only system calls. `inherit` passes a file, so it still works. The `pre_exec` path is the one `inherit` already takes; no caller clears the environment before a start. After `exec` no grandchild can get a connection.
- Ownership and order: §2, S16 and §8 agree on 19, 20, 07b and 18; the parts of `lib.rs` that 19 takes don't collide with what 07a's branches change; 22 tasks is right.
- §3.5 and `peer.rs` declarations agree. Names, constants and values quoted from `dev` are right.
- The sums behind 10 s and 14 s hold. The row for round 4's finding 1 now fails with the wrong order.
- No contradiction found with `m1.md` §4, S10, S13 or S17. No security or approval default changes.
