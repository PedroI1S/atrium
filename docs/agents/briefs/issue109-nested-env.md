# issue109-nested-env: A blocked command inside a nested `env -S` is denied

Model: Claude Opus 5.6 · Reviewer: Gemini 4 Neon, read-only (Claude Sonnet when Gemini's quota is used up, D-P016)
Issue: #109 · Go: Pedro, 2026-12-25 (security-sensitive, D-013) · Branch: `agent/opus/issue109-nested-env`, from `dev` · Worktree: `../atrium-wt/issue109-nested-env`

## Goal
A line that `env` runs as a blocked command gets the same hard deny as the command itself, however the command is hidden in `-S` values. Read first: the issue with all its comments (`gh issue view 109 --json title,body,comments`; its tables list the forms, measured with the real gate), the rules for workers in `docs/agents/README.md`, D-P003 and D-P017 in `docs/agents/decisions/`, §8 of `docs/contracts/m1-policy-rev4.md`, and #48's handoff and reviews (`docs/agents/{handoffs,reviews}/issue48-policy-costs*`): that work has just changed the same functions and says why each limit is where it is.

## Owned paths
- `crates/atrium-core/src/policy/v4/evaluate/dev/{shell,mod,words,tests}.rs`
- `crates/atrium-core/src/policy/v4/evaluate/dev/deny.rs`, except `GREP_BOOL_L`, `GREP_VAL_L` and `grep_recursive` (#28 owns them)
- `crates/atrium-core/src/policy/v4/lex/best_effort.rs`, `crates/atrium-core/src/policy/v4/lex/tests.rs`
- `crates/atrium-core/tests/issue109_nested_env.rs` (new)
- `crates/atrium-core/tests/adversarial_m1_18.rs`, only `fix3_finding2_unbounded_wrappers_and_interpreters` (since #123 is on `dev`)
- `docs/agents/handoffs/issue109-nested-env.md`

## What must hold
1. **Every form in the issue and its comments is denied in every preset**, with the reason of the rule that the inner command meets: nested `-S` values, any depth and quoting (`'`, `"`, `\`), `env`'s own escapes (`\_`, `\t`, `\c`, `\#`, `\$` and the rest) and `${NAME}`, which `env` replaces itself. Where macOS and GNU `env` read a value differently, both readings count.
2. **Where the reading ends before the command is found, the answer is an Ask that can't be remembered, under Full Access too** (D-P017), never an Allow. That includes the two places in the issue's comment where a reading ends early without a trace, `${NAME}` whose value Atrium doesn't know and that could change the command, and the gap in `unknown_tok_dangerous`.
3. **No verdict gets weaker,** in any preset, for any line.
4. **Ordinary lines keep their verdict,** `env` lines above all: `env A=1 make`, `env -i PATH=/bin sh x.sh`, `env -S 'node --flag' x.js`, `#!/usr/bin/env -S` forms, `nohup env …`, `xargs env …`. List in the handoff every ordinary kind of line that you expect to ask or to be denied newly, with the preset. **An ordinary line that newly asks under Full Access is Pedro's to decide (D-013):** name it at the top of the handoff.
5. **The cost stays in proportion to the line's length** and is charged before the work. A line that is denied today must not become exhausted because the new reading uses up the budget first.
6. The fix is a general reading, not a list of the forms in the issue. The last tasks here were reopened by a neighbouring variant each time: before you finish, look for variants yourself (`-S` in a cluster such as `-iS`, `--split-string` with and without `=`, shortened long options, `-S` after `-u NAME`, `-C DIR` or `-P PATH`, `-S` inside `nohup`, `xargs`, `sudo -u`, `script -c`, `flock -c`, `eval` or `$(…)`, an empty value, a value with a newline or a comment, a value that ends in a backslash), and say in the handoff how each is read.

## Tests
- For each always-blocked rule: the command behind one, two and many nested `-S`, in every preset, next to the same command without `env`.
- Every form of the issue's tables, and the variants of point 6.
- Ordinary lines that must stay Allow or Ask as they are.
- A cost test that counts units, not time.
Each fails without its rule; say in the handoff which change to the code shows it.

You may run real `env` to see how macOS reads a value, with harmless commands only (`env -S 'echo a\_b'`), never with a blocked one. GNU's reading comes from its documentation or source: name it.

## Not here
`crates/atrium-core/src/policy/v4/tools.rs`, `crates/atrium-core/src/policy/v4/paths/**` (#122), `grep` (#28), the two quadratic forms of #98 unless your change makes them worse, and the contracts. If a contract text is wrong, write it in the handoff.

## Never
A real provider (`claude`, `codex`, `agy`), a real credential path, or code or test data in a shell heredoc or script: every change goes through the edit tools, scratch programs included. No push, no merge, no other branch.
