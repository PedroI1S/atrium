# issue122-unknown-option: An unknown option doesn't switch off a search's hard denies

Model: Claude Opus 5.6 · Reviewer: Gemini 4 Neon, read-only (Claude Sonnet when Gemini's quota is used up, D-P016)
Issue: #122 · Go: Pedro, 2026-12-25 (security-sensitive, D-013) · Branch: `agent/opus/issue122-unknown-option`, from `dev` · Worktree: `../atrium-wt/issue122-unknown-option`

## Goal
A search that is a hard deny stays one when the line also has an option that Atrium doesn't know. Read first: the issue (`gh issue view 122 --json title,body,comments`; its table was measured with the real gate), the rules for workers in `docs/agents/README.md`, D-P003, D-P010 and D-P011 in `docs/agents/decisions/`, §4 and §8 of `docs/contracts/m1-policy-rev4.md`, and "For a new issue" in #28's handoff (`git show origin/agent/opus/issue28-grep-context:docs/agents/handoffs/issue28-grep-context.md`).

## Owned paths
- `crates/atrium-core/src/policy/v4/tools.rs`
- `crates/atrium-core/src/policy/v4/tools/{trees,options,tests}.rs`
- `crates/atrium-core/src/policy/v4/paths/{command,recursive,p2_tests}.rs`
- `crates/atrium-core/src/policy/v4/evaluate.rs` (since review round 1: only which Unread parts stop a `cd` from being followed)
- `crates/atrium-core/tests/issue122_unknown_option.rs` (new)
- `docs/agents/handoffs/issue122-unknown-option.md`

## What must hold
1. **A line that is a hard deny without the unknown option is one with it,** in every preset where it was one, wherever the option stands (first, in the middle, last), with `=value`, with a word after it, in a cluster of short options, and more than once. For `rg`, the whole `grep` family and `git grep`.
2. **No verdict gets weaker,** in any preset, for any line.
3. **A filter found after an unknown option only adds.** It is checked beside the search without it, never instead of it: the word may really be the unknown option's value (`--exclude-from --include=x`). It must not narrow the check of the tree, and more than one filter must not turn a hard deny into Unread.
4. **D-P011's word check also runs on the words that became paths** because of an unknown option, and stays off under Full Access, as D-P011 says.
5. **An ordinary search with an unknown option and no protected path keeps its verdict:** Ask in Home, Allow under Full Access (`rg --some-new-flag foo src`). List in the handoff every ordinary kind of line that is newly denied. If one newly asks under Full Access, name it at the top of the handoff: that is Pedro's to decide (D-013).
6. Every option of the tables that Atrium knows is read as before.
7. **The cost** stays in proportion to the line and the caps, charged before the work, and an ordinary line doesn't become exhausted through it.
8. Look for the same gap elsewhere and say in the handoff what you found: other tools whose later checks are switched off by an unknown option (`find`, `fd`, `ls`, `tar`, `cp`, `rsync`, `sed`, `awk` and whatever else the tables have). Fix it here only for searches; the others go to a new issue, with measured lines.

## Tests
- Every line of the issue's table, for each tool, in Home, with a prefix rule, with an Any rule and under Full Access.
- The option in each place and form of point 1; the two readings of point 3; the ordinary lines of point 5.
- `World::verdict` in `crates/atrium-core/tests/m1_gate_r3_tools.rs` passes Full Access through `full_access_column`, which returns another preset's answer for a call that isn't read in full. **Ask the gate directly for Full Access,** or an Allow looks like an Ask.
Each fails without its rule; say in the handoff which change to the code shows it.

## Not here
The folder `crates/atrium-core/src/policy/v4/evaluate/**` and `v4/lex/**` (#109), `crates/atrium-core/src/policy/tools.rs` and `crates/atrium-core/tests/m1_gate_r3_tools.rs` (#28), how a bare `--context` is read (the rest of #28, after this), and the contracts. If a contract text is wrong, write it in the handoff.

## Never
A real provider (`claude`, `codex`, `agy`), a real credential path, or code or test data in a shell heredoc or script: every change goes through the edit tools, scratch programs included. No push, no merge, no other branch.
