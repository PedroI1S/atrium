# M2S1-04-pty review, round 5

Codex Sol 6.1, independent review of 642d09f5, 2026-12-15.

**APPROVE — zero open findings.**

Reviewed `642d09f5` relative to `248ab703`, including the brief, handoff and round 7 supervisor notes, both requested prior reviews, D-248, D-256, S10/S13, and task requirements.

| Earlier finding | Resolution and evidence |
|---|---|
| **Major:** external reaping leaves signalling authority active | **Closed.** `crates/atrium-host/src/pty.rs:714` permanently records `ECHILD`; kernel-backed identity checks guard targeting. The retained `Child::kill` path is gone. Public close/drop regressions at `:3433` cover external reaping and deadline expiry. |
| **Minor:** failed reaper startup can strand zombies | **Closed.** `crates/atrium-host/src/pty.rs:916` establishes the permanent reaper before spawning shells. Startup-failure and eventual-reaping tests passed. |
| Abandoned group scans can stall runtime shutdown | **Closed.** `crates/atrium-host/src/supervise.rs:265` owns cancellation through `StopOnDrop`; scans, follow-up passes and per-process retries check it. Drop, timeout, runtime-shutdown and owned-child integration regressions passed. |

I found no remaining regression in session cleanup, recovery identity checks, reaping, bounded shutdown, descriptor inheritance, asynchronous terminal I/O, resize, exit observation or login-shell lookup. Bare-number fallback operations retain the explicitly documented child-reaping precondition.

The macOS implementation respects D-256’s minimum version and accepted hidden-fork limitation. Its zombie lookup and checked signalling match the inspected [XNU implementation](https://github.com/apple-oss-distributions/xnu/blob/xnu-10002.61.3/bsd/kern/proc_info.c) and [libproc wrapper](https://github.com/apple-oss-distributions/xnu/blob/xnu-10002.61.3/libsyscall/wrappers/libproc/libproc.c). I did not compile or execute macOS code; native CI remains with the orchestrator. D-248 contract wording and the PLAN diagram were excluded as instructed.

Checks actually run, using `CARGO_BUILD_JOBS=4` and the worktree’s `target` directory:

- `cargo fmt --all -- --check` — passed.
- `cargo clippy --locked --offline -p atrium-host --all-targets -- -D warnings` — passed.
- `cargo test --locked --offline -p atrium-host` — stopped at the previously recorded sandbox ownership assertion in `crates/atrium-host/tests/lifecycle.rs:115`: `/usr` appears owned by uid 65534 instead of uid 0.
- The same test command with only that test skipped — **152 top-level passed, 0 failed, 8 ignored, 1 filtered**. All 25 PTY and 3 M2 supervisor integration tests passed; ignored tests belong to M2S1-09.

Tracked files remained unchanged. No git writes, commits or PRs were made, and no test processes remained.

Orchestrator follow-up. CI run 49621843981 reported Ubuntu and macOS failures on ac3a7110 in PTY cases unchanged by the supervisor update. The gate remains open for corrections and another independent review.
