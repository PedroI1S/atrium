# issue53-codex-profiles: Codex profiles live in <name>.config.toml

Model: Claude Opus 5.6 · Reviewer: Gemini 4 Neon, read-only (Claude Sonnet when Gemini's quota is used up, D-P016)
Issue: #53 · Go: Pedro, 2026-12-24 · Branch: `agent/opus/issue53-codex-profiles`, from `dev` · Worktree: `../atrium-wt/issue53-codex-profiles`

## Goal
Codex profiles live in <name>.config.toml. Read the issue in full, with its comments (`gh issue view 53 --comments`), and the rules for workers in `docs/agents/README.md`.

## Owned paths
- `crates/atrium-agents/src/codex/settings.rs`
- `docs/agents/handoffs/issue53-codex-profiles.md`
- Since review round 1: one `rustix` line in `crates/atrium-agents/Cargo.toml`, and what `cargo` makes of it in `Cargo.lock`.

## What must hold
1. For a profile named with `-p`/`--profile`, Atrium reads `$CODEX_HOME/<name>.config.toml` as a layer on top of the user's config, as Codex 0.177 does, and reports its settings and that file as their source.
2. Only a plain file name is accepted, as `profile_sets_summary` does it: no separators, no `..`, nothing absolute, not empty. Reuse that check, don't write a second one. A missing file, an unreadable one, one that is too large or isn't TOML is handled as the crate handles the base config, and never stops the session.
3. **Older Codex versions:** a `[profiles.<name>]` table is still read when `<name>.config.toml` doesn't exist. When both exist, the file wins. If the code already knows the Codex version at that point, use it instead, and say so.
4. `cli_profile_override` keeps reading the config-pair forms (`-c profile=…`, `--config profile=…`): Codex 0.177 refuses them at startup, older ones don't, and reading them does no harm. Add a comment that says so.
5. What Atrium reports never claims less access than Codex will have: if the layers can't be read, the report says "unknown" as it does today for the base config.

## Tests
Tests with a throwaway `CODEX_HOME`, never the real one: file only, table only, both, neither, a hostile name, a broken file, and the precedence of `-c` pairs over the layer.

## Not here
Starting Codex. Never run `codex`.

## Never
A real provider (`claude`, `codex`, `agy`), a real credential path, a signal to a process that the test didn't start, or test data in a shell heredoc. No push, no merge, no other branch.
