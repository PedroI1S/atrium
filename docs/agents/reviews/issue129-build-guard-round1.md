# issue129-build-guard review, round 1 (Neon)

## Verdict
**approve**

## Findings
None.

## Already on dev
- [m2s1_pty.rs:1221-1233](../../../crates/atrium-host/tests/m2s1_pty.rs#L1221-L1233) (`s10_a_living_member_is_never_missed_during_a_build`): `shell` (`std::process::Child`) is only reaped at `shell.wait()` on line 1233. If `identify(sid)` (line 1226) or the `"no member"` timeout assertion (line 1229) panics before then, dropping `shell` closes its stdin so `/bin/sh` exits, but never reaps it, leaving a zombie child of the test binary until the test process exits. Fix: wrap `shell` in a small drop guard that closes stdin and calls `wait()` (or reap it on drop). This change neither introduces nor worsens it.

## Checked and fine
- **Owned paths and scope:** Worker commit `cf789456` touches only the two owned paths ([m2s1_pty.rs](../../../crates/atrium-host/tests/m2s1_pty.rs) and [issue129-build-guard.md](../../../docs/agents/handoffs/issue129-build-guard.md)); commit `7c3820a5` adds only the brief ([issue129-build-guard.md](../../../docs/agents/briefs/issue129-build-guard.md)). No product code changed.
- **`Build` guard ([m2s1_pty.rs:188-224](../../../crates/atrium-host/tests/m2s1_pty.rs#L188-L224)):**
  - Single guard serves both tests; no duplicated spawn/join logic.
  - Constructed before the `0..8` loop, so a panic while spawning a later thread unwinds `Build` and stops/joins all already-started threads.
  - `Drop::drop` sets `stop` (`Ordering::Relaxed`) and joins every handle via `drain(..)` using non-short-circuiting `panicked |= thread.join().is_err()`, so every thread finishes at most its current `Command::new("true").status()` (which synchronously reaps `true`) and no thread or `true` process is left behind.
  - `if !std::thread::panicking() { assert!(!panicked, "a thread of the build panicked"); }` fails a passing test when a builder panics, and avoids a double-panic abort when the test is already unwinding, preserving the test's own failure.
  - Pure `std` code; no platform-specific branches; builder threads do not depend on the Tokio runtime, so `Drop` cannot deadlock or hang.
- **Both tests ([m2s1_pty.rs:1161-1256](../../../crates/atrium-host/tests/m2s1_pty.rs#L1161-L1256)):** Same 8 threads, same rounds (10 in `s10_close_is_verified_during_a_build`; `"one that stays"` and `"a chain"` in `s10_a_living_member_is_never_missed_during_a_build`), same assertions and order, with `build` held alive through every round until explicit `drop(build)`.
- **Comments, brief, and handoff:** Comments match the implementation; handoff numbers (8 threads, `HOME_WAIT` = 10 s), fish commands, and temporary verification snippets (alphabetical ordering of `s10_close_is_verified_during_a_build` before `s10_close_is_verified_then_nothing_is_left` under `--test-threads=1`, `pgrep -P <me> -x true` on Linux and macOS, and the builder-panic check) are accurate.
