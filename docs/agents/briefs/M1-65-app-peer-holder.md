# M1-65: App authority only while the app holds the connection

Issue [#44](https://github.com/PedroI1S/atrium/issues/44). Worker: Opus. Reviewer: Gemini 4 Neon. Branch `agent/opus/M1-65-app-peer-holder`.

**Goal:** on macOS the daemon acts only on messages that the verified app itself sent. The contract is `docs/contracts/m1.md` §4, revision 3.2 (#56), and it merges first.

**Owned paths:**
- `crates/atrium-host/src/peer.rs`: `verify_app_peer` and M1's other items, not the S16 items;
- `crates/atrium-daemon/src/server.rs`;
- new tests in `crates/atrium-host/tests/` and `crates/atrium-daemon/tests/`.

**Requirements:**
1. Tests that fail on the old code: a stranger that says `Hello`, leaves the connection to a child and becomes the app by `exec`, and one that sends its command before the `exec`.
2. `verify_app_connection` (§4's checks and rule 1) and `VerifiedApp::still_holds` (rule 2), used for every `App` connection.
3. The honest app still connects, also when the daemon is full, where the check before `Hello` stays `verify_app_peer`.
4. Linux stays as it is (D-P014), with a test that shows the stated limit.

**Not here:** rule 4, the app's own `main`. It needs the function that #46 adds, and gets its own issue.

**Never:** a real provider, a real credential path, or a signal to a process that the test didn't start.
