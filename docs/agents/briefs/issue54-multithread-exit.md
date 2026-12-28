# issue54-multithread-exit: identify a multithreaded child that exits at once (Linux)

Model: GPT-6.3 Astra via Codex, effort `high` (D-R001: process identity) · Reviewer: Claude Opus 5.5 or Gemini 4 Neon, read-only
Issue: #54 · Go: rodrigo, 2026-12-18, once #31 (M2S1-04) is merged · Branch: `agent/astra/issue54-multithread-exit`, from `dev` · Worktree: `../atrium-wt/issue54-multithread-exit`

## Goal
On Linux, `spawn_recorded` gives the identity of a child with several threads that exits at once, as it already does for one with a single thread. Today it sometimes fails with `ENOENT`, kills the group and reports `Unverified`. Read issue #54: it has the reproduction and the likely cause.

## Owned paths
- `crates/atrium-host/src/supervise.rs`: `identify_spawned`, its Linux helpers, and their unit tests
- `crates/atrium-host/tests/supervise.rs`: new tests only
- `docs/agents/handoffs/issue54-multithread-exit.md`

## Read first
- `docs/contracts/m1.md` and `docs/contracts/m2-stage1.md` S13, for what an identity and `Verified` promise.
- In `supervise.rs`: `spawn_recorded`, `identify_spawned`, `identify_after_vfork_exec`, `platform_identify`, `judge_exe_read`, `read_linux_exe`, `platform_zombie_timings`, and the macOS counterpart M2S1-04 added (`macos_zombie_timings_with`).
- `docs/agents/README.md`, the rules for workers.

## What must hold
- **Confirm the cause first**, with a failing test or a trace; the issue's cause was read in the code, not proven.
- The new tolerance is only for a child this process has just spawned and not reaped, whose pid can't have been reused. `identify`, `kill_recorded` and every other caller stay exactly as strict as now: there, `ENOENT` of a multithreaded process proves nothing.
- It must not turn a live child into an exiting one, for example one whose leader thread has exited while others run, or whose `exe` can't be read for another reason (permissions, `hidepid`, a changed pgid or start time). Those fail or wait as now.
- Any wait is bounded and short: it runs on the caller's thread.
- macOS's behaviour doesn't change.

## Tests
- A child that starts threads and returns from `main`, spawned many times: it never fails with the fix, and fails without it. Use a fixture that the test binary itself provides; no compiler at test time. Choose the number of runs so that the old code fails reliably, and say how often it did.
- Because that race is rare, also test the decision itself without one (a pure function, as `judge_exe_read` is): whole process exiting with threads left; only the leader gone and others alive; pid reused; group changed; another error than `ENOENT`.
- The existing identity tests stay unchanged.

## Rules
- Toolchain 1.99.1; build in this worktree's own `target/` (`CARGO_TARGET_DIR=target`) with `CARGO_BUILD_JOBS=8`, `--offline`. Run `cargo fmt --all`, and clippy and the tests for `atrium-host` only, in the foreground. At most 6 copies of a suite at once.
- Never write files with shell heredocs, `python3 -c`, `sh -c` or `sed -i`: use your file tools. Kill only processes you started, by pid or by path, never by name.
- Codex's sandbox can't write git metadata, so don't commit: the orchestrator does. Never push or merge.
- `lifecycle.rs`'s test that expects `/usr` to belong to uid 0 fails only in that sandbox.
- Tests that make folders remove them, also when they fail (#55 shows why).

## Done
Clippy with `-D warnings` and the `atrium-host` tests pass; a short handoff with the confirmed cause, exact counts and the failure rate before and after; final message at most 8 lines.
