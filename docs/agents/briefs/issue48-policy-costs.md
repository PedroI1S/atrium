# issue48-policy-costs: four costs in the policy's best-effort pass

Model: Claude Opus 5.6 · Reviewer: Gemini 4 Neon, read-only (Claude Sonnet when Gemini's quota is used up, D-P016)
Issue: #48 · Go: Pedro, 2026-12-24 · Branch: `agent/opus/issue48-policy-costs`, from `dev` · Worktree: `../atrium-wt/issue48-policy-costs`

## Goal
Four costs in the policy's best-effort pass. Read the issue in full, with its comments (`gh issue view 48 --comments`), and the rules for workers in `docs/agents/README.md`.

## Owned paths
- `crates/atrium-core/src/policy/v4/evaluate/dev/shell.rs`
- `crates/atrium-core/src/policy/v4/evaluate/dev/mod.rs`
- `crates/atrium-core/src/policy/v4/evaluate/dev/deny.rs`
- `crates/atrium-core/src/policy/v4/evaluate/dev/tests.rs`
- `docs/agents/handoffs/issue48-policy-costs.md`

## What must hold
1. `expand_unknown_env_cmd` (`dev/shell.rs`): the readings of one word share one copy of the tail. The cost of `env -Z -S…S` grows with the line's length, not with length times the number of `S`.
2. `check_command_noting_cd` (`dev/mod.rs`): the list of units is charged as it grows, before the memory is taken, as `check_on_reserve` does.
3. `raw_hit` and `raw_ssh_names` (`dev/deny.rs`): the raw text is read once for all matches of `~/.ssh/id_rsa.pub`.
4. `raw_pipe_to_shell` (same file): the same for `curl` and `wget`.
5. **No verdict changes** for any line that fits in the budget. In particular, nothing that was a hard deny becomes an Ask or an Allow, and nothing that was an Ask becomes an Allow. A line that ran out of budget before may now get its real verdict.
6. All work is charged before it is done (§8 of the policy contract, `docs/contracts/m1-policy-rev4*.md`).

## Tests
For each cost: the budget spent at two sizes grows in proportion (count the charge, not the time). For the verdicts: the same lines before and after, with the match first, last, in the middle, overlapping and repeated, next to `.pub` names that aren't keys and keys that are.

## Not here
The size of the budget, what a rule matches, and `tools.rs`. Changes to security defaults are Pedro's (D-013).

## Never
A real provider (`claude`, `codex`, `agy`), a real credential path, a signal to a process that the test didn't start, or test data in a shell heredoc. No push, no merge, no other branch.
