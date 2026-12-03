# M1-54 review, round 1 (Sonnet)

Reviewer: Claude Sonnet 5.5, read-only, on `agent/opus/M1-54-gate-adapters` @ `9ceed9e5` (diff from `54a47d1d`). The orchestrator's verification on a merge with `dev` passed before this review: fmt, workspace clippy `-D warnings`, check-protocol-ts, `cargo test --workspace` 1211 passed / 0 failed (`dev`: 1193), including every named new test and `claude_golden`, `codex_golden`, `consistency`; app typecheck, vitest, build.

**Verdict: request changes** (2 major, 1 minor, 3 nits). Under D-120 all six are rework; finding 6's fix lands in the orchestrator's live-run list (see below).

## Findings

1. **[major] `codex/settings.rs`, the `inspect` loop (the `parse_toml` `None =>` arm and the `Err(_)` arm, about lines 150–190): a broken `requirements.toml` or project-layer `.codex/config.toml` doesn't fail closed.** Only `FileRole::Hooks` adds `ExternalHooks` on an unreadable or invalid file; the others are only `inspected: false`, and `coverage_for` reads only the reasons (`external_hooks()`, `normalizer.rs:135`). Case: `/etc/codex/requirements.toml` with a syntax error, or root-owned `0600`, possibly declaring `[hooks]` → Execute, Read, Mcp stay ProviderGated. **Fix:** push `ExternalHooks` on a parse failure or a non-NotFound read error for `Requirements` and for project-layer `Config` files (as the user and system `config.toml` already behave). Tests: a malformed `requirements.toml`, an unreadable one, a malformed ancestor `.codex/config.toml`, each `gated_classes_are_unknown`.

2. **[major] `codex/adapter.rs` `process_env` (about lines 193–215) and `start_session` (about 676–682): MCP `env` names can overwrite Codex's own environment, unseen by the inspector.** Values are set on the Codex child, so `HOME`, `PATH`, `CODEX_HOME`, `CODEX_*`, `LD_PRELOAD`, `DYLD_*` now change Codex itself; `build_descriptor` inspects with `config.env` only. Case: `env: [("HOME", "/srv/mcp-home")]` → Codex reads `/srv/mcp-home/.codex` while Atrium inspected the real `~/.codex`. **Fix:** refuse (`AdapterError::Unsupported`) reserved names (`PATH`, `HOME`, `CODEX_*`, `LD_*`, `DYLD_*` and the like) and names already in the inherited environment with a different value. Tests: refusals for `HOME`, `CODEX_HOME`, `PATH`, `LD_PRELOAD`.

3. **[minor] `codex/settings.rs` `linked_worktree` (about lines 250–285) fails open.** An unreadable `.git` file, no `gitdir:` line, an unreadable `commondir`, or a failed `canonicalize` all return `None`, the same as "not a linked worktree", so the main checkout's `.codex/hooks.json` is silently skipped. **Fix:** tell "plain checkout or submodule" from "looks like a worktree but can't be resolved"; in the second case record an `inspected: false` source and `ExternalHooks`. Add a test.

4. **[nit] `tests/codex_adapter.rs` `a_hooks_file_added_between_turns_is_reported_before_the_next_turn` and `hooks_change`:** "only on change" isn't fully tested: the helper matches only an `EnforcementChanged` carrying `ExternalHooks`. **Fix:** assert no `EnforcementChanged` at all in turn 1, and add a third, unchanged turn that emits none.

5. **[nit] `examples/codex-fake.rs` is outside the brief's owned paths,** and the handoff doesn't say so. Small and harmless. **Fix:** note it in the handoff (or move the audit helper into `tests/`).

6. **[nit] `mcp_servers.<id>.env_vars` rests on documentation only.** The reviewer judges the citation enough (both failure modes are safe: a rejected key fails the start loudly; an ignored key leaves the server without its credentials; neither puts a value on argv), but no live confirmation is scheduled. **Fix:** the orchestrator adds it to the live-run checklist (first MCP-with-env live run: `env_vars` accepted, value forwarded). `--dump-schema` covers the app-server protocol, not necessarily config keys.

## Checked and fine
- **M2:**
  - `hook_handlers` accepts only the documented shape, and the recorded `x3-hooks` shape is accepted. Every other shape, parse error and non-NotFound read error gives `inspected: false` + `ExternalHooks`.
  - The system seam is set in every Codex test in the crate; only the daemon's `CodexAdapter::new()` still reads the real `/etc/codex`, as the handoff notes.
  - The ancestor `.codex` reads and the user-folder dedupe are documented and tested.
  - `refresh_enforcement` runs before `turn/start`, emits only on difference, and keeps `gate_failed`.
- **M3:**
  - Only names go on argv (sorted, deduplicated); values reach only the child.
  - `McpServer`'s `Debug` redacts `args` and `env`, and errors never carry a value.
  - Invalid names and conflicts are refused before spawn.
  - `args` stay on argv, as documented on `McpServer`.
- **m2:** Home reads `settings.local.json` once; an unreadable managed folder, `.d` non-folder or entry gives `inspected: false`; a missing one is ignored; the MDM plist is always listed; tests use a temp home and skip the `0000` part as root.
- **m3:**
  - Non-recursive `0700` creation; any taken name is skipped.
  - The folder's kind, mode and owner are re-verified; `mcp.json` is `create_new` `0600`; cleanup on failure.
  - The tests cover an open `0777` folder, a symlink, a file, every name taken, and an open folder.
- **m9:** `diag_line(pre_error)` (control characters cleaned, bounded); "provider error" only with no message; no login matching; no recorded `.jsonl` changed (`startup-error.events.json` is an expected-events file matching the recording).
