# issue42-persister-test review, round 2

**Reviewer:** GPT-6.1 Sol via Codex (cross-provider), read-only · **Commit:** `ea343456`

Verdict: **request changes**

1. **Low — F1 is partially closed: helper completion is not observed.** [The helper’s thread handle is discarded](../../../app/src-tauri/src/shell.rs) (line 887), and its completion signal precedes thread exit. Adding a 500 ms scheduling pause after `done.send(())` let three quiet-period test bodies return successfully while thread counts grew **2 → 3 → 4 → 5**. Retain the handle and observe thread completion within the limit. The hanging-shutdown mutant correctly failed after **30.04 seconds**; the former unbounded test hang is fixed.

2. **Medium — F3 still assumes the producer finishes before the debounce expires.** [Increasing the debounce to 60 seconds](../../../app/src-tauri/src/shell.rs) (line 869) moves the scheduling threshold. With production code unchanged, a **60.5-second pause after `save(0)`** produced **`[0, 99]`**, failing against `[99]`. The shutdown timeout starts after the producer loop, so it does not bound this phase. Remove the timing assumption or explicitly bound the producer phase. The requested **500 ms pause passed**, and both the **write-every-value** and **write-first-value** mutants failed correctly.

**F2 is closed.** Three crash-test calls kept the thread count at **2 → 2 → 2 → 2**, allowing bounded teardown between calls. The file is read and its contents asserted before shutdown. A shutdown-only-writing mutant failed after **30 seconds**, confirming that cleanup cannot supply the write being tested.

The observation receives and file polling are bounded. The detached helper still contains an unbounded shutdown join, and the burst producer phase has no deadline.

I ran the following worktree checks with toolchain **1.99.1**, `CARGO_TARGET_DIR=target/after-outage`, and `CARGO_BUILD_JOBS=8`:

- `cargo +1.99.1 fmt --all -- --check` — passed.
- `cargo +1.99.1 clippy --offline -p atrium-app --all-targets -- -D warnings` — passed.
- `cargo +1.99.1 test --offline -p atrium-app` — **75 library + 2 integration passed; 9 ignored**.
- Each changed test **20 times** — **60/60 passed**.
- Six concurrent shell-test copies — **17/17 passed in each**.

Mutants and diagnostics ran exclusively in an isolated crate containing the copied `shell.rs` under `/tmp/issue42-review2`. The second-save-only-at-shutdown mutant also failed after **30 seconds** with `Err(Timeout)` versus `Ok(2)`.

I read the brief, round-1 review, handoff including round 2, repository instructions, complete `7f8caa0a..HEAD` diff, and persister implementation/tests. Tracked files remain unchanged; nothing was committed, pushed, or commented.
