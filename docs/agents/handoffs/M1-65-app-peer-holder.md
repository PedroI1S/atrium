# M1-65: the daemon can take another process for the app

Issue [#44](https://github.com/PedroI1S/atrium/issues/44). State: the gap is shown, a fix is proposed, nothing is fixed yet.

## What was shown (2026-12-18)

**macOS 27, today's code, the whole daemon.** `crates/atrium-daemon/tests/m1_65_app_peer_holder.rs` has two tests, and both fail:

1. *The child commands.* A stranger connects, says `Hello { role: App }`, leaves the connection to a child and becomes the app by `exec`. The child reads `Welcome { role: App }` and its `ListThreads` is answered.
2. *The stranger commands before its `exec`.* It sends `Hello` and the command together, then becomes the app. The command is answered. Here the token names the app before and after, so reading it again finds nothing.

The tests are deterministic: the daemon runs on the test's own thread, which waits until the app runs.

**Linux 7.0.12, the kernel's part only.** In a throwaway container, a process connected, left the socket to a child and became `sleep` by `exec`. `SO_PEERCRED` and the pidfd from `SO_PEERPIDFD` both named that process, `pidfd_send_signal(0)` succeeded and `/proc/<pid>/exe` was `sleep`, also after the child had written to the socket. Those are all the facts `verify_app_peer` uses, so the gap is there too, and no second look would find it. The two tests above haven't run on Linux yet; CI will run them.

**A library put into the app (macOS).** With `DYLD_INSERT_LIBRARIES`, a library inside an app signed only by the linker, as development builds are, got `Welcome { role: App }`. The same program signed with the hardened runtime ignored the library. So this fix is worth something only where the hardened runtime is on, from M8's packaging. Linux has the same door (`LD_PRELOAD`) and no hardened runtime; that was not run.

## The proposed fix (macOS)

1. After `Hello`, the daemon verifies the app, keeps the whole audit token, and refuses if any byte already waits. The app sends nothing before `Welcome`, so this closes the second way.
2. Before it acts on any later message, the daemon reads the token again. It must equal the first. A message from a child makes the kernel name the child, so this closes the first way.
3. The connection must not be one of the app's standard streams, and the app gives up inherited sockets first in `main`. Otherwise an app that logs a line would make the token name the app again (S16's spike, cases 7c to 7f, measured there for the other direction).

The wire protocol doesn't change. A prototype of 1 and 2 made both tests pass, and `socket.rs`, `adversarial_socket.rs` and `client.rs` still passed, with the real role check and a full daemon. Point 3 wasn't built.

`Welcome` still reaches a child in the first way. It holds only versions and the daemon's pid.

## Open

- Whether Linux gets a fix or a written limit: Pedro decides (D-013).
- The contract change to `docs/contracts/m1.md` §4, in its own issue and pull request.
- Point 3's half in the app is outside the issue's owned paths.
