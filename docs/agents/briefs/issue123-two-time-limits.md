# issue123-two-time-limits: Two tests and their neighbours with short time limits

Model: Claude Opus 5.6 · Reviewer: Gemini 4 Neon, read-only (Claude Sonnet when Gemini's quota is used up, D-P016)
Issue: #123 · Go: D-P016 (Pedro, 2026-12-24) · Branch: `agent/opus/issue123-two-time-limits`, from `dev` · Worktree: `../atrium-wt/issue123-two-time-limits`

## Goal
The two tests that the issue names, and the tests with the same weakness in the files below, no longer depend on a quiet machine, and still fail for the defect they were written for. Read the issue (`gh issue view 123 --json title,body,comments`), the rules for workers in `docs/agents/README.md`, and `docs/agents/handoffs/issue113-more-time-limits.md`: that work has just been merged, and its ways of doing it are the ones to use here.

## Owned paths
- `crates/atrium-core/tests/adversarial_m1_18.rs` (limits near lines 1761, 2094 and 2458)
- `crates/atrium-agents/tests/gate_withdraw.rs`
- `crates/atrium-daemon/tests/start_refusal.rs`, `crates/atrium-daemon/tests/adversarial_socket.rs`
- `crates/atrium-git/tests/round5.rs` (limits near lines 231, 265 and 300)
- `crates/atrium-checks/tests/m2s1_checks.rs`
- `docs/agents/handoffs/issue123-two-time-limits.md`

## What must hold
1. For each test, decide first whether the time itself is what the test is about. If not, count the work (for the policy tests: the budget a line spends), or wait for the event itself with a long limit (60 s). A longer sleep is no fix.
2. Where the time is the point, the deadline under test stays short, and the limit of the test leaves room for a machine many times slower. It stays clearly below what the defect would take, so that the two can't be confused.
3. Where a fake gives up a request after 300 ms (`canuse-cancel`, `canuse-result`), a session in which the adapter was too slow to ask the gate shows nothing: start another, for up to a minute, as `given_up_while_the_gate_decides` in `claude_adapter.rs` does. Don't change the fake.
4. Each test still fails for its defect. For every changed test, name in the handoff the defect and the exact change to the code that makes the test fail. If a second protection in the product hides a defect, the change must remove both. A limit that you leave as it is gets a line that says why.
5. Product code doesn't change. If a test can't be made reliable without it, stop at that test and write down what is needed. If a cost that a test measured by time can't be counted, say what the budget does and doesn't cover.
6. No test leaves a process or a file behind, also when it fails. A guard signals only a process that it can still show to be the test's own.
7. No test runs a provider that is installed on the machine. Say so if one in these files can.

## Tests
The handoff has the exact commands for a repeat run of the changed tests under load.

## Not here
`crates/atrium-core/src/**` (#109, #122, then #98), `crates/atrium-host/**` and `m2s1_pty` (#120), the `m2s1_*` tests of `crates/atrium-daemon` (another person's open task), and product code. If you see such a limit in a file that isn't yours, list it.

## Never
A real provider (`claude`, `codex`, `agy`), a real credential path, a signal to a process that the test didn't start, or code or test data in a shell heredoc or script: every change goes through the edit tools. No push, no merge, no other branch.
