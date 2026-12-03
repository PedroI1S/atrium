# M1-54-gate-adapters: the adapter findings of the M1 gate

Model: Claude Opus 5.5, as a Claude Code subagent on Pedro's plan · Reviewer: Claude Sonnet 5.5, read-only (D-200; the same provider as the writer, by the driver's choice)
Go: D-200 · Dispatch: needs Pedro's go · Branch: `agent/opus/M1-54-gate-adapters`, from `dev` · Worktree: `../atrium-wt/M1-54-gate-adapters`

## Background
The M1 gate's reviews are `docs/agents/reviews/M1-gate-argon.md` (security, Neon) and `M1-gate-astra.md` (architecture, Opus); the merged list is `M1-gate-findings.md`. This task fixes M2, M3, m2, m3 and m9 from that list, all in `crates/atrium-agents`. Read each finding in its review first (Neon 6, 7, 8, 9; Opus 2.4); the line references are on `c65f6d9a`, whose code equals `dev`'s.

Also read: contract `m1.md` §3 (enforcement per session) and §5; D-044, D-189, D-190 and D-193 (the live Codex checks and what coverage they support); `docs/agents/reviews/M1-08L-live-codex.md`.

## Goal
### M2: Codex hooks inspection and refresh (Neon 6)
1. `codex/settings.rs` `inspect_hooks_file`: a `hooks.json` that parses but whose shape isn't one the inspector understands is marked inspected with no `ExternalHooks` reason, so gated classes stay ProviderGated. Fail closed like `claude/settings.rs` does: only the shape Codex documents and the recordings show (`fixtures/agents/codex/x3-hooks*`) counts as understood. Any other shape, and any read or parse error, gives `inspected: false` **and** `ExternalHooks`, so `coverage_for` downgrades the gated classes to Unknown.
2. Inspect the system-wide `/etc/codex/hooks.json` too, as the inspector already does for `/etc/codex/config.toml` and `/etc/codex/rules`. Only add other locations (such as `.codex/` folders above the cwd) if Codex's own documentation or the recordings show that it reads them; say which in the handoff.
3. `codex/adapter.rs`: re-inspect settings, rules and hooks before each new turn, as `claude/adapter.rs` does in `dispatch_next` (`refresh_enforcement`), and emit `EnforcementChanged` when the result changes.
- Tests: an array-shaped and a non-array-handler `hooks.json` both downgrade; an unreadable one downgrades; `/etc/codex/hooks.json` is read. Codex's inspector hard-codes `/etc/codex` today (`codex/settings.rs` around line 52); give it a seam for the system folder, like Claude's `SettingsInput::managed`, so tests use a temp folder and never the real `/etc`; a hooks file added between two turns emits `EnforcementChanged` before the second turn.

### M3: MCP secrets on Codex's command line (Neon 7)
- `codex/adapter.rs` `append_mcp_overrides` puts each MCP server's `args` and `env` into `-c mcp_servers.<name>.…` arguments, where `ps` can read them. `McpServer` documents that `args` and `env` can hold credentials. M1 launches no MCP servers yet, but the code path exists.
- Pass `env` values through the Codex child's own environment and give Codex only the variable names, if Codex's configuration supports naming variables to forward to an MCP server (check its config schema; the recorder can dump it, and `LIVE.md` explains how). If it doesn't, refuse to start a session whose MCP servers carry `env`, with a clear `AdapterError::Unsupported`, rather than put the values on the command line.
- `args`: keep them on the command line only if no file-based way exists, and document that in `McpServer`'s doc comment (args must not hold secrets).
- Tests: a server with `env` never puts a value in the argv the adapter builds; the variable reaches the child's environment (or the start is refused, if that's the path).

### m2: Claude settings for Home threads (Neon 8)
- `claude/settings.rs`: when the cwd is home, the walk over the cwd's ancestors skips `~/.claude/` to avoid reading `settings.json` twice, and so also skips `~/.claude/settings.local.json`. Read the local file there (once), so its hooks downgrade enforcement as they do in any other folder.
- An existing managed-settings folder or MDM file that can't be read is recorded as a `ConfigSource` with `inspected: false`, instead of being ignored. A missing one stays ignored.
- Tests: Home thread with hooks only in `~/.claude/settings.local.json` → Partial with `ExternalHooks`; an unreadable managed-settings folder → `inspected: false`. Temp home only.

### m3: Claude's temporary MCP folder (Neon 9)
- `claude/adapter.rs` `private_dir` creates the session's temp folder with `recursive(true)` in the shared temp folder, so an existing folder someone else made is accepted silently.
- Create it non-recursively with a unique name, and fail (or retry with a new name) if it exists; or put it under Atrium's runtime folder if the adapter can be given that path without a contract change. Check ownership and mode after creating it.
- Test: a pre-existing folder at the chosen path is never reused.

### m9: an expired or missing Claude login shows only "provider error" (Opus 2.4)
- `claude/normalizer.rs` `finish_session` reports `"provider error"` whenever the session failed before it started, though it keeps the provider's message (`pre_error`).
- Report the provider's own message instead (bounded in length, with the same redaction the normalizer uses elsewhere), so a login failure reads as what Claude Code said. Don't add text matching for login errors: no recording of one exists, and protocol shapes are never invented. The orchestrator records a real one during Pedro's live run (D-200 item 3).
- Tests: the existing fixtures that end before the session starts now report their recorded message; update `claude_normalizer.rs`'s assertion of `"provider error"` with the recorded text.

## Owned paths
- `crates/atrium-agents/src/claude/` and `crates/atrium-agents/src/codex/`, `crates/atrium-agents/src/lib.rs` (only `McpServer`'s doc comment, or a new `AdapterError` use), and `crates/atrium-agents/tests/`.
- `fixtures/agents/`: no hand edits to recorded `.jsonl`.
- The handoff `docs/agents/handoffs/M1-54-gate-adapters.md`.
- **Not yours:** `atrium-protocol`, `atrium-core`, the daemon, the app, the contracts. A change needed there is a change request in the handoff.

## Rules
- Follow `docs/agents/README.md`. Under D-123 run only `cargo fmt --all`, `cargo check --workspace --tests` and `cargo clippy -p atrium-agents --tests --examples -- -D warnings`. The orchestrator verifies.
- **Never run `claude` or `codex`.** Never read the real `~/.claude`, `~/.codex`, `/etc/codex` or `/Library/Application Support/ClaudeCode`. Tests use temp folders, a fake `HOME` and seams for system paths (Claude's `SettingsInput::managed`; the one you add for Codex).
- Never put test data in shell heredocs. Derive expectations from recordings and documentation, never from what the code returns.
- Both macOS and Linux must build; gate platform-only tests with `cfg`.
- Commit after each item; if you stop early, commit and write a partial handoff.

## Handoff
For each item: the cause, the fix, the commits and the tests, and for M3 which path you took and why. List the exact test names for the orchestrator to run.

## Definition of Done (the orchestrator's verification)
- [ ] fmt, workspace clippy `-D warnings`, `scripts/check-protocol-ts`, `cargo test --workspace --no-fail-fast` clean; `claude_golden`, `codex_golden` and `consistency` pass on every fixture.
- [ ] Sonnet's review: approve with no findings (D-120).
