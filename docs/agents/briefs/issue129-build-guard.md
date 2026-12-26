# issue129-build-guard: The build of a test ends with the test

Model: Claude Opus 5.6 · Reviewer: Gemini 4 Neon, read-only (Claude Sonnet when Gemini's quota is used up, D-P016)
Issue: #129 · Taken under D-P016 · Branch: `agent/opus/issue129-build-guard`, from `dev` · Worktree: `../atrium-wt/issue129-build-guard`

## Goal
The eight threads of `s10_close_is_verified_during_a_build` end when the test ends, also when it fails. Read first: the issue, the rules for workers in `docs/agents/README.md`, and the test below it, `s10_a_living_member_is_never_missed_during_a_build`, whose guard `Build` does this already.

## Owned paths
- `crates/atrium-host/tests/m2s1_pty.rs`
- `docs/agents/handoffs/issue129-build-guard.md`

## What must hold
1. When either test ends, by success or by panic, its threads stop starting processes, and no thread or `true` process is left running for longer than the one it is waiting for.
2. Both tests check exactly what they check now: the same number of threads and rounds, the same assertions, the build running during every one of them.
3. One guard serves both tests; nothing is written twice.
4. If a thread of the build panics, the test still fails, and a test that already fails still reports its own failure, not a second panic.
5. No product code changes.

## Verification
Workers write, one verification task tests (D-123). `cargo fmt` and `cargo check --tests -p atrium-host` only. Name in the handoff a small change to the test that makes it fail in its middle, so that the verification can see that no thread stays.

## Never
A real provider, a real credential path, or code in a shell heredoc or script: every change goes through the edit tools. No push, no merge, no other branch.
