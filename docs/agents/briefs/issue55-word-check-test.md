# issue55-word-check-test: a policy test that doesn't depend on its folder

Model: Claude Opus 5.6 · Reviewer: Gemini 4 Neon, read-only (Claude Sonnet when Gemini's quota is used up, D-P016)
Issue: #55 · Go: Pedro, 2026-12-24 · Branch: `agent/opus/issue55-word-check-test`, from `dev` · Worktree: `../atrium-wt/issue55-word-check-test`

## Goal
A policy test that doesn't depend on its folder. Read the issue in full, with its comments (`gh issue view 55 --comments`), and the rules for workers in `docs/agents/README.md`.

## Owned paths
- `crates/atrium-core/tests/m1_gate_r3_tools.rs`
- `docs/agents/handoffs/issue55-word-check-test.md`

## What must hold
1. `m2s1_06_the_word_check_keeps_its_hits_and_its_share` gives the same result whatever the length of its root folder and however many entries lie beside it. Read the issue's comments: both spend budget, and both are measured there.
2. It still proves what it is for: a search before a hard deny doesn't take the budget that the hard deny needs, in every preset it covers now. Don't drop lines, lengths or presets, and don't accept an Ask where the check owes a hard deny. Make the setting fixed, not the assertion weak.
3. If other tests in the file have the same weakness, fix them in the same way.
4. If you find that a real call can lose a hard deny near the end of the budget through a long home path or many siblings, **change nothing in the policy**: write the line, the numbers and the preset into the handoff. That is Pedro's decision (D-013).

## Tests
The handoff has the commands with which the verification task shows it: the test with a root of 40, 95 and 140 characters, and with 0 and 200 siblings.

## Not here
`crates/atrium-core/src/policy/**` (#48 owns part of it now).

## Never
A real provider (`claude`, `codex`, `agy`), a real credential path, a signal to a process that the test didn't start, or test data in a shell heredoc. No push, no merge, no other branch.
