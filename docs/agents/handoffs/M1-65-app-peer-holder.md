# M1-65: the daemon can take another process for the app

Issue [#44](https://github.com/PedroI1S/atrium/issues/44). State: fixed on macOS as contract §4, revision 3.2, says (#56). On Linux it is a stated limit (D-P014).

## What was shown before the fix (2026-12-18)

**macOS 27, the code on `dev`, the whole daemon.** Two tests in `crates/atrium-daemon/tests/m1_65_app_peer_holder.rs` failed:

1. *The child commands.* A stranger connects, says `Hello { role: App }`, leaves the connection to a child and becomes the app by `exec`. The child reads `Welcome { role: App }` and its `ListThreads` is answered.
2. *The stranger commands before its `exec`.* It sends `Hello` and the command together, then becomes the app. The command is answered. Here the token names the app before and after, so reading it again finds nothing.

The tests are deterministic: the daemon runs on the test's own thread, which waits until the app runs.

**Linux 7.0.12, the kernel's part only.** In a throwaway container, a process connected, left the socket to a child and became `sleep` by `exec`. `SO_PEERCRED` and the pidfd from `SO_PEERPIDFD` both named that process, `pidfd_send_signal(0)` succeeded and `/proc/<pid>/exe` was `sleep`, also after the child had written to the socket. Those are all the facts `verify_app_peer` uses, so the gap is there too, and no second look would find it. `on_linux_the_stranger_is_still_taken_for_the_app` shows the same with the whole daemon, in CI.

**A library put into the app (macOS).** With `DYLD_INSERT_LIBRARIES`, a library inside an app signed only by the linker, as development builds are, got `Welcome { role: App }`. The same program signed with the hardened runtime ignored the library. So this fix is worth something only where the hardened runtime is on, from M8's packaging. Linux has the same door (`LD_PRELOAD`) and no hardened runtime; that was not run.

## What changed

- `peer.rs`: `verify_app_connection` makes `verify_app_peer`'s checks and then rule 1: nothing more waits, the connection isn't the app's descriptor 0, 1 or 2, and the token is still the same. It answers a `VerifiedApp`, which keeps the token. `VerifiedApp::still_holds` is rule 2. On Linux both add nothing.
- `server.rs`: `grant` uses `verify_app_connection`. The reader asks `still_holds` after each message is read whole and before it is parsed; a failure closes the connection. A full daemon still looks with `verify_app_peer`, before `Hello`.

The wire protocol and the client don't change.

## Tests

- `atrium-daemon/tests/m1_65_app_peer_holder.rs`, macOS: the two ways above, and a connection that is the app's standard error. The last one fails when the check of the streams is taken out. The first one fails when rule 2 is taken out. Each test ends the whole process group it started.
- The same file, Linux: the limit. It fails when the limit is gone, and then the contract's text has to change too.
- `atrium-host/tests/m1_65_app_connection.rs`: the honest app over several messages; on macOS also a byte that waits, and an app that closed.
- The whole workspace on macOS: 1,749 passed, 0 failed, 154 ignored. The app with a full daemon is covered by `socket.rs`. The real window wasn't started.

## Open

- Rule 4 of §4, the app's own `main`, isn't here. Until it is, an app that is led to use an inherited connection above descriptor 2 could make the token name it again.
- A check costs one `getsockopt` for each message of the app: 0.6 µs in a debug build on an M4.
