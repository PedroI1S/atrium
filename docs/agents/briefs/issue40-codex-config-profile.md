# issue40-codex-config-profile: `--config profile=…` names the Codex profile

Model: GPT-6.1 Sol via Codex · Reviewer: Claude Sonnet 5.5, read-only
Issue: #40 · Go: rodrigo, 2026-12-18 · Branch: `agent/sol/issue40-codex-config-profile`, from `dev` · Worktree: `../atrium-wt/issue40-codex-config-profile`

## Goal
`cli_profile_override` in `crates/atrium-agents/src/codex/settings.rs` finds the active Codex profile whichever way the extra arguments name it. Today it reads `-p`, `--profile`, `--profile=`, `-c profile=…` and `-c=profile=…`, but not `--config profile=…` or `--config=profile=…`. Read issue #40.

## Owned paths
- `crates/atrium-agents/src/codex/settings.rs` and its tests (in the file, or a new `crates/atrium-agents/tests/issue40_codex_profile.rs`)
- `docs/agents/handoffs/issue40-codex-config-profile.md`

## What to do
- Read `--config <pair>` and `--config=<pair>` exactly as `-c <pair>` and `-c=<pair>`.
- Check the Codex CLI's own argument parsing (`codex --help`, `codex exec --help` on this machine, version 0.177) for any other spelling that sets a profile or a config pair, and handle what it accepts; say in the handoff what you checked.
- Look for other places in `crates/atrium-agents/src/codex/` that read `-c` pairs from the extra arguments (for example the sandbox or approval settings), and say in the handoff whether they have the same gap. Fix them only inside `settings.rs`; anything else is a new issue, which the orchestrator opens.
- Tests: each form names the profile; the last one on the line wins, as today; an empty value or a pair for another key names nothing; `--config` as the last word with nothing after it doesn't panic.
- Prove it: with the fix removed, the new tests fail.

## Rules
- Toolchain 1.99.1, `CARGO_TARGET_DIR=/home/rodrigo/.t-issue40-target-dir`, `CARGO_BUILD_JOBS=8`, `--offline`. Run `cargo fmt --all`, and clippy and the tests for `atrium-agents` only, in the foreground.
- Never write files with shell heredocs, `python3 -c`, `sh -c` or `sed -i`: use your file tools. No test reads the real `~/.codex`.
- Codex's sandbox can't write git metadata: don't commit (the orchestrator does). Never push or merge.

## Done
Clippy with `-D warnings` and the `atrium-agents` tests pass; a short handoff with the counts; final message at most 6 lines.
