# issue28-grep-context: grep's `--context` read as each build reads it

Model: Claude Opus 5.6 · Reviewer: Gemini 4 Neon, read-only (Claude Sonnet when Gemini's quota is used up, D-P016)
Issue: #28 · Go: D-P016 (Pedro, 2026-12-24) · Branch: `agent/opus/issue28-grep-context`, from `dev` · Worktree: `../atrium-wt/issue28-grep-context`

## Goal
`grep --context` is read the way each `grep` build reads it: macOS takes `--context[=NUM]`, GNU `--context NUM`. Read the issue in full (`gh issue view 28 --json title,body,comments`), the rules for workers in `docs/agents/README.md`, and D-P011 (`docs/agents/decisions/`), which came after the issue was written: since then every word of a search is checked for hard denies outside Full Access.

**Narrowed while writing: only point 4 changes code.** Reading a bare `--context` as an unknown option in the main table would break point 5. After an unknown option the evaluator drops the filters it finds and doesn't run D-P011's check on the later words, so `grep -r --context 3 --include=.npmrc token ~` would go from a hard deny to Allow under Full Access. A new issue closes that gap first; the handoff has what it needs.

## Owned paths
- `crates/atrium-core/src/policy/v4/evaluate/dev/deny.rs`: `GREP_BOOL_L`, `GREP_VAL_L` and `grep_recursive` only
- `crates/atrium-core/tests/m1_gate_r3_tools.rs`
- `docs/agents/handoffs/issue28-grep-context.md`

Not changed after all: `crates/atrium-core/src/policy/tools.rs`, `dev_parity.rs` and `docs/contracts/m1-policy-rev4-tools.md`.

## What must hold
1. **`-C NUM` takes a value, in both builds,** as now.
2. **`--context=NUM` is a flag with its value attached,** as on `dev`: it already takes no next word.
3. **A bare `--context` stays as on `dev`:** an option with a value, as GNU reads it. It becomes an option Atrium doesn't know only after the new issue. Shortened spellings (`--contex`, `--cont`), with or without a value, are options Atrium doesn't know, as before. The same for the tools that share `GREP_FLAGS` (`egrep`, `fgrep`, `zgrep`, `ggrep`, `rgrep`): say in the handoff how each is read, before and after.
4. **`dev`'s best-effort pass agrees:** whether a line is a recursive search doesn't depend on a guess about the word after a bare `--context`. For example `grep -e x --context -r .` searches recursively on macOS, and on GNU `-r` is the option's value.
5. **No verdict gets weaker** in any preset, for any line. Where a line now asks and was allowed before, list it in the handoff with the preset: an ordinary `grep --context 3 foo src` is one that people write. **If it newly asks under Full Access, stop and say so in the handoff:** that default is Pedro's (D-013).
6. The main table and its generated contract file stay as on `dev`.

## Tests
`grep -e '^' --context sub/klink`, `grep -R -e '^' --context 2` (a link to a key in the working folder: still a hard deny), the `=` form, `-C`, a shortened spelling and the example of point 4, each in Home, with an Any rule and under Full Access. Each fails without its rule; say in the handoff which change to the code shows it. Also tests that keep today's hard denies on lines with `--context` (`grep -r --context 3 --include=.npmrc token ~` from a project, `grep --context 2 -dsub/klink '^' empty`), and that shortened spellings stay unknown (`grep --contex=3 foo src` asks in Home and with an Any rule; `grep --contex=3 .npmrc README.md` from home stays a hard deny under Full Access).

## Not here
The rest of `deny.rs`, `shell.rs`, `mod.rs` and `tests.rs` in `evaluate/dev/` (#98 and #109 come next), and the other tools' `--context`.

## Never
A real provider (`claude`, `codex`, `agy`), a real credential path, or code or test data in a shell heredoc or script: every change goes through the edit tools. No push, no merge, no other branch.
