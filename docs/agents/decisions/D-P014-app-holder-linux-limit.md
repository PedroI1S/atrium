# D-P014: on Linux, the app check's `exec` gap stays, as a stated limit

**2026-12-18, decided by Pedro** (D-013), for issue [#44](https://github.com/PedroI1S/atrium/issues/44).

**The case.** A process of the same user can connect to the daemon, say `Hello { role: App }`, leave the connection to a child and become the real app by `exec`. The daemon then checks the app and gives App authority to a connection that the app doesn't hold. It can also send its commands with the `Hello`, before the `exec`.

- **macOS:** shown with the whole daemon. It gets a fix (`docs/contracts/m1.md` §4, "The app holds its connection").
- **Linux:** the kernel's part was shown on Linux 7.0.12. `SO_PEERCRED` and `SO_PEERPIDFD` name the process that connected, which is the app by then, also after the child wrote to the socket.

Asked whether Linux gets a fix too, Pedro chose to write the limit into the contract only, without a fix there.

**Why:** the fix on Linux would need the sender's credentials with every message. A library put into the app with `LD_PRELOAD` should give the same authority with less work, and Linux has no counterpart to the hardened runtime, which made macOS ignore such a library in a test. The `LD_PRELOAD` half wasn't run.
