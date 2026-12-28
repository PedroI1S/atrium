# contract-s16-macos review, round 5 (Claude Sonnet)

Reviewed by a fresh, read-only Claude Sonnet subagent, because Gemini's quota is used up: the exception to the pairing rule in D-P016.

## Verdict

**request changes**

## Findings

Paths: "contract" is `docs/contracts/m2-stage1.md`.

1. **M2S1-18 must change tests that it doesn't own.** (contract:82, 982, 1297)
   - Case: requirement 4 says that only "replacement accepted" counts, on both systems. `app/src-tauri/tests/m2s1_bridge.rs` has a fake old daemon that answers `message: "old"` (lines 328 and 376 on `dev`), and `s16_replace_through_upgrade_path` expects success on Linux. That test fails on the Linux CI.
   - Also: requirement 2 changes `CheckedPeer`, which `crates/atrium-client/tests/m2s1_client.rs` builds (lines 156, 349, 373, 405 on `dev`) in rows for both systems.
   - §2 gives M2S1-18 only "the macOS rows" of these files, although the Test has "both systems" rows.
   - Fix: in §2, give M2S1-18 these two test files on both systems (their `CheckedPeer` and replacement rows and fixtures).

2. **The kept answer of `own_install()` can't name a stable daemon.** (contract:346, 361, 896, 1298)
   - Case: S16 says that the daemon the app starts "comes from that answer". For a stable install the answer is `Stable { root }`, with no commit folder. `start_daemon_hook` can't build `<root>/<commit>/Atrium.app/Contents/MacOS/atriumd` from it.
   - One implementer calls `current_exe()` again, which breaks the rule. Another adds a host function or changes `DaemonInstall`, and §3.5 declares neither.
   - Fix: declare in §3.5 (and `peer.rs`) one call that returns the install and the sibling daemon's path from the same capture, and name its owner.

3. **Rule 4's lock can stop the whole daemon, and its fairness isn't stated.** (contract:373, 940, 1317)
   - `atriumd` has two runtime workers (`main.rs`). `making_socket` is a blocking call around each `poll_accept`. `serve` polls `accept` again on every wake of its `select!`, also when nobody is connecting.
   - Case: worker A is inside `spawning` for a slow start (a first-launch scan, a slow file system). A connection ends, so worker B runs the `serve` loop and blocks in `making_socket`. No connection, timer or terminal is served until the start returns. On `dev` only worker A would block. "A new connection waits as long as a process start takes" is therefore not what happens.
   - Also: "never longer" needs a waiting `making_socket` to stop new `spawning` calls. §3.5 doesn't say so, `std::sync::RwLock` promises no order, and no Test row fails with a lock that prefers the starting side.
   - Fix: say that neither side may block a runtime worker while it waits (for example, `accept` on its own thread, taking the lock only when a connection waits). Or accept the stall in so many words. In both cases say that a waiting `making_socket` goes before new `spawning` calls, and add a row for it.

4. **The row for round 4's finding 1 passes with the wrong order.** (contract:978; rule at step 7.2)
   - Case: an implementation looks at the socket first and reads the descriptors second. In the row, the child's reply, the use and the replacement all happen "before the app looks", so the late look still sees the bytes and the row passes. The hole is open only when they happen between the two reads, and no row puts them there.
   - Fix: the row holds `before_hello` between the descriptors and the look (a test-support hook), runs the child's reply, the use and the replacement there, and expects a refusal. The wrong order then accepts.

5. **The replacement rows don't fail if the daemon uses `verify_app_peer`.** (contract:994)
   - Case: "with a failed check" is met by a peer that isn't the app, which both functions refuse. An implementation with `verify_app_peer` alone passes every row. That was round 4's finding 3.
   - Fix: add a macOS row in which `verify_app_peer` passes and `verify_app_connection` fails (one byte sent after `Hello`, or the connection as the app's descriptor 2): "unverified client", and nothing stops.
   - The same gap: no row covers requirement 5 of M2S1-07b (`still_holds` for later messages, binary frames included, contract:1229). Add one, or name the row that already does it.

6. **Parts of rule 4 have no row that fails without them.** (contract:991-993)
   - `bind` outside `making_socket`: the first row uses the test's own socket, and the second holds `spawning` after the daemon has bound.
   - "a version query" is one of two. The other adapter can stay unwrapped, and the source test only checks that a start is on its list.
   - Fix: add "while a test holds `spawning`, a daemon being started has no socket yet", and require the query row for both adapters.

7. **Rule 3's failure has no row.** (contract:939, 989)
   - Case: `drop_inherited_sockets` or `main` logs the error and goes on. Every row passes, and `atriumd` may write into the connection. Round 4's finding 9 asked for this rule.
   - Fix: a test hook that makes the inspection or the replacement fail, and a row: `atriumd` exits with a failure and writes nothing.

8. **The window's text after a refusal is given in two ways.** (contract:932, 948)
   - "Unreachable or refused" says "with the path and the pid from steps 1 to 6". "On failure" gives "Atrium couldn't verify its daemon (<path>)". `CheckError::Refused` carries only a path, and a failure in steps 1 to 6 may have no verified pid.
   - Case: one implementer adds a pid to `CheckError` and the text. Another keeps `unverified(path)`. With the second, "the user can quit that process" names no process.
   - Fix: one rule: path always, pid when steps 1 to 6 passed, with the exact text.

9. **One key sentence can't be read with certainty.** (contract:924)
   - "One queued later names its sender, unless the verified process then uses the connection once more, and its descriptors 0, 1 and 2 weren't the connection when they were looked at." The last clause reads as part of the "unless".
   - Fix: "One queued later names its sender, unless the verified process uses the connection again after it. It can't do that through descriptor 0, 1 or 2: none of them was the connection when the app looked."

## Already on dev

- The app's own connection has the same gap between creation and close-on-exec on macOS, for programs that the app starts. The handoff says that nobody owns it (item 4 under "For the orchestrator"). It needs an issue.
- On Linux the client puts the parser's message of a bad first frame into the window's text (`connection.rs`).

## Checked and fine

- The ten findings: all are answered in the text. The gaps are in the Test and in ownership (findings 1, 2, 4 to 7). Finding 1 taken as one look after the descriptors is sound: queued bytes stay until read.
- The sum behind 14 s: 10 s of wait for a place, then the `Hello` that is already there, then at most 2 s of write, leaves 2 s. A refused holder takes at most 5 + 2 + 2 s, under 10 s.
- Process starts and sockets in `atriumd` on `dev`: `spawn_recorded` (git, `gh`, checks, both agent sessions), both version queries, `CommandNotifier`, the login shell (before `bind`), `Pty::spawn`, `bind` and `accept` are all covered. The `systemctl` query is Linux only and runs before `bind`. The socket pair in the checks runner isn't a connection. The launch-service code runs no command.
- `Pty::spawn` children mark every descriptor above 2 close-on-exec. Tokio 1.54.1's `Command::output` starts the program at the call, so `spawning` can wrap it.
- PR 64's branch adds no process start or socket outside tests, and doesn't touch `server.rs` or `upkeep.rs`.
- No deadlock found, given that neither lock call is nested.
- Declarations in §3.5 and `peer.rs` agree. Names and values quoted from `dev` are right.
- Claims that the banner, the retry on "too many clients" and `CheckError::Gone` are already on `dev` hold.
- No contradiction found with `m1.md` §4, S10, S13 or S17. No security or approval default changes, and nothing gets weaker.
