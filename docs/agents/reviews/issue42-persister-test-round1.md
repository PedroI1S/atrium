# issue42-persister-test review, round 1

Verdict: **request changes**

1. **Medium — shutdown remains unbounded.** The main test’s [shutdown call](/home/rodrigo/atrium-wt/issue42-persister-test/app/src-tauri/src/shell.rs:892) reaches an unrestricted `JoinHandle::join()`. A scratch mutant that writes both values but parks after channel disconnection passed both observation waits, then hung at shutdown. An external watchdog killed it. The 30-second receives do not bound the whole test.

2. **Low — the crash-survival test leaks its worker thread.** [Forgetting the persister](/home/rodrigo/atrium-wt/issue42-persister-test/app/src-tauri/src/shell.rs:932) preserves its sender, leaving the worker blocked on `receiver.recv()` until process exit. Calling the unchanged test three times within one diagnostic test increased the process’s thread count from **2 to 5**. This predates the patch but remains in the changed test. Assert the persisted contents before cleanup, then reclaim the worker. File cleanup is owned by `TempDir`; I found no corresponding persistent-file leak.

3. **Medium — the unchanged burst test still assumes saves happen quickly.** Its [200 ms debounce](/home/rodrigo/atrium-wt/issue42-persister-test/app/src-tauri/src/shell.rs:866) assumes the producer finishes its loop before a quiet period occurs. Simulating a 500 ms scheduling pause after `save(0)`, with production code unchanged, produced **`[0, 99]`**, failing the expected `[99]`. There are no remaining fixed sleeps standing for write completion—the remaining 5 ms sleep polls an observable event—but this sibling still has a scheduling-dependent assertion.

The main test now correctly observes the first write before saving again and observes the second write before shutdown. The requested **second-save-only-at-shutdown mutant failed after 30 seconds with `Err(Timeout)` versus `Ok(2)`**. It tolerates scheduling delays within its generous timeout; “however busy” cannot literally include unbounded starvation.

The crash-survival sibling correctly waits for the atomic file replacement. It **passed the second-save mutant**, since it saves only once. A separate mutant deferring **all writes until shutdown** made it fail after 30 seconds with a missing file. Its polling wait is bounded.

The diff contains only the owned test module and handoff; production persister code is unchanged. The handoff’s change descriptions, passing counts, and main-test mutant result were reproduced. Its “gotchas: None” omits the findings above.

I ran, with toolchain **1.99.1**, `CARGO_TARGET_DIR=target`, and `CARGO_BUILD_JOBS=8`:

- `cargo +1.99.1 clippy --offline -p atrium-app --all-targets -- -D warnings` — passed.
- `cargo +1.99.1 test --offline -p atrium-app` — **75 library + 2 integration tests passed; 9 ignored**.
- `cargo +1.99.1 fmt --all -- --check` — passed.
- Main test **20 times** — all passed; **6 concurrent shell-test copies**, **17/17 each**.
- The mutation and diagnostic experiments described above, exclusively in `/tmp/issue42-review-1rei5L`.

I read the brief, handoff, repository instructions, complete `bb7efdc1..HEAD` diff, and persister implementation/tests. Tracked files remain unchanged; nothing was committed, pushed, or commented.