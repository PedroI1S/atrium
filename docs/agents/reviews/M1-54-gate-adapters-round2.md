# M1-54 review, round 2 (Sonnet)

Reviewer: Claude Sonnet 5.5, read-only: the rework `9ceed9e5..HEAD`, the handoff's "Round 1 rework" section, and the whole diff from `54a47d1d` again. The orchestrator's verification on a merge with `dev` passed first: fmt, clippy, protocol, `cargo test --workspace` 1215 passed / 0 failed including every new test, app checks.

**Verdict: request changes** (1 minor, 1 nit, both in the reserved-name list). Round 1's findings 1–5 are fixed; finding 6 is in `m1-must-fix.md`'s X3 row. No other regression.

## Findings
1. **[minor] `codex/adapter.rs` `RESERVED_ENV_PREFIXES` (`"NODE_"`), the `lib.rs` doc comment and the handoff table: the `NODE_` prefix is too wide.** It refuses `NODE_ENV`, an ordinary, harmless setting for Node MCP servers. Case: `McpServer { command: "npx", env: [("NODE_ENV", "production")] }` → the session fails to start with `Unsupported`, for no security gain. **Fix:** exact names instead: `NODE_OPTIONS`, `NODE_PATH`, `NODE_EXTRA_CA_CERTS`, `NODE_TLS_REJECT_UNAUTHORIZED` (and `NODE_REPL_*` if wanted). Test: `NODE_ENV` accepted, `NODE_OPTIONS` still refused.
2. **[nit] `codex/adapter.rs` `process_env`, the reserved-name error:** no way out. For the likeliest hit (`OPENAI_API_KEY` meant for the server) add: use another variable name for the server (for example `MY_SERVER_API_KEY`) and have the server read it. Still name no value.

## Checked and fine
- **Round 1 finding 1:** every parse failure of `config.toml` / `requirements.toml`, every non-NotFound read error, and an unlistable plugins folder add `ExternalHooks`; the cases are tested.
- **Round 1 finding 3:** `Worktree::{NotLinked, Linked, Unresolved}` is correct (a `.git` folder, a submodule and a bare repo's worktree are NotLinked); Unresolved records an uninspected source and `ExternalHooks`; five layouts plus a submodule control are tested.
- **Round 1 finding 4:** no `EnforcementChanged` on turn 1, exactly one before turn 2's `TurnStarted`, none on unchanged turn 3.
- **Round 1 finding 5:** acknowledged in the handoff; accepted.
- **Reserved names:**
  - Refusing `OPENAI_*` is right, since Codex reads them itself.
  - The rest is defensible: `PATH`, `HOME`, `TMPDIR`, `CODEX_*`, `LD_*`/`DYLD_*`, the shell startup variables, proxy/TLS roots, `GIT_*`, `RUST_LOG`; case-insensitive matching is a safe over-refusal.
  - The list is a heuristic. `PYTHONSTARTUP`, `RUBYOPT`, `PERL5OPT` and `JAVA_TOOL_OPTIONS` aren't covered; that is acceptable for a first list, and `PYTHON*` would refuse ordinary `PYTHONPATH`.
- **`inherited_env` seam:** `None` reads the real environment (nothing clears it); precedence is the session's `config.env`, then inherited; `Debug` prints names only; the tests inject and never touch the process environment; the seam affects only the check.
- **Argv and secrets:** values never reach argv, errors, logs or `Debug`.
- M2 shapes, the refresh, the system seam, m2, m3, m9 and the recordings are unchanged and fine.
