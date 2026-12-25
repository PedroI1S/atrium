# issue94-short-time-limits: Tests with short time limits no longer depend on a quiet machine

Model: Claude Opus 5.6 · Reviewer: Gemini 4 Neon, read-only (Claude Sonnet when Gemini's quota is used up, D-P016)
Issue: #94 · Go: D-P016 (Pedro, 2026-12-24) · Branch: `agent/opus/issue94-short-time-limits`, from `dev` · Worktree: `../atrium-wt/issue94-short-time-limits`

## Goal
The tests that the issue and its comment name no longer fail on a busy machine, and still fail for the defect they were written for. Read the issue in full, with its comments (`gh issue view 94 --json title,body,comments`), and the rules for workers in `docs/agents/README.md`.

## Owned paths
- `crates/atrium-core/tests/policy.rs`
- `crates/atrium-core/tests/adversarial_fuzz.rs`: its two time limits only (added after the first test run)
- `crates/atrium-host/tests/adversarial_supervise.rs`
- `crates/atrium-host/src/lifecycle.rs`: the `unit_tests` module only
- `crates/atrium-git/tests/m2s1_git.rs`
- `crates/atrium-daemon/tests/sessions.rs`
- `crates/atrium-daemon/tests/common/mod.rs`: `SOON` and the deadline of `start_once_free` only (added after review round 1)
- `docs/agents/handoffs/issue94-short-time-limits.md`

## What must hold
1. Each named test counts the work (the budget spent) where that is possible, or waits for the event itself with a long limit (at least 30 s). A longer sleep is no fix.
2. Each one still fails for its defect. For every test, say in the handoff which change to the code makes it fail, exactly enough for someone else to try it.
3. A test about a short deadline (a query that must be killed after its limit) keeps the short deadline for the thing under test, and is patient only in its own waiting.
4. Product code doesn't change. If a test can't be made reliable without it, stop at that test and write down what is needed.
5. Look through the same files for other tests with the same weakness and fix them too. List them in the handoff.

## Tests
The handoff has the exact commands for a repeat run of the changed tests under load.

## Not here
`crates/atrium-host/src/supervise.rs` and the other tests of that crate (#69 has them), and product code.

## Never
A real provider (`claude`, `codex`, `agy`), a real credential path, a signal to a process that the test didn't start, or code or test data in a shell heredoc or script: every change goes through the edit tools. No push, no merge, no other branch.
