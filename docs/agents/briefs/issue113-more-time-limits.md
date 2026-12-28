# issue113-more-time-limits: The remaining tests with short time limits

Model: Claude Opus 5.6 · Reviewer: Gemini 4 Neon, read-only (Claude Sonnet when Gemini's quota is used up, D-P016)
Issue: #113 · Go: D-P016 (Pedro, 2026-12-24) · Branch: `agent/opus/issue113-more-time-limits`, from `dev` · Worktree: `../atrium-wt/issue113-more-time-limits`

## Goal
The tests that the issue names no longer depend on a quiet machine, and still fail for the defect they were written for. Read the issue in full, with its comments (`gh issue view 113 --json title,body,comments`), the rules for workers in `docs/agents/README.md`, and `docs/agents/handoffs/issue94-short-time-limits.md`: #94 did the same work next door, and its ways of doing it are the ones to use here.

## Owned paths
- `crates/atrium-core/tests/store.rs`, `crates/atrium-core/tests/adversarial_gate.rs`
- `crates/atrium-daemon/tests/M1-28-followups.rs`, `crates/atrium-daemon/tests/protected_service_files.rs`, `crates/atrium-daemon/tests/socket.rs`
- `crates/atrium-git/tests/round6.rs`
- `crates/atrium-host/tests/m2s1_supervise.rs`, `crates/atrium-host/tests/supervise.rs`
- `crates/atrium-agents/tests/claude_adapter.rs`, `crates/atrium-agents/tests/codex_adapter.rs`
- `docs/agents/handoffs/issue113-more-time-limits.md`

## What must hold
1. For each test in the issue's table, decide first whether the time itself is what the test is about. If not, count the work, or wait for the event itself with a long limit (at least 30 s). A longer sleep is no fix.
2. Where the time is the point (something must end at a deadline, or must not wait for something longer), the deadline under test stays short, and the limit of the test leaves room for a machine many times slower. It must stay clearly below what the defect would take: make the defect's wait longer if needed (a script that sleeps 300 s, not 10 s), so that the two can't be confused.
3. Each test still fails for its defect. For every changed test, name in the handoff the defect and the exact change to the code that makes the test fail, enough for someone else to try it. A limit that you leave as it is gets a line that says why.
4. Product code doesn't change. If a test can't be made reliable without it, stop at that test and write down what is needed.
5. Look through the same files for other tests with the same weakness and fix them too. List them in the handoff.
6. No test leaves a process or a file behind, also when it fails.

## Tests
The handoff has the exact commands for a repeat run of the changed tests under load.

## Not here
`crates/atrium-core/src/policy/**` (#48, then #98: the table's `evaluate/dev/tests.rs` moves there), the files that #94 changed, the `m2s1_*` tests of `crates/atrium-daemon` (another person's open task), and product code.

## Never
A real provider (`claude`, `codex`, `agy`), a real credential path, a signal to a process that the test didn't start, or code or test data in a shell heredoc or script: every change goes through the edit tools. No push, no merge, no other branch.
