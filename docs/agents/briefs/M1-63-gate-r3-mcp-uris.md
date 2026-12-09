# M1-63-gate-r3-mcp-uris: M1 gate round 3, `file:` URIs and `$HOME` forms in MCP arguments (Neon r3 4)

Model: Claude Opus 5.5, Claude Code subagent on rodrigo's machine · Reviewer: Gemini 4 Neon `xhigh` via agy, read-only (cross-provider)
Go: D-233 (orchestrator under D-226) · Branch: `agent/opus/M1-63-gate-r3-mcp-uris`, from `dev` · Worktree: `../atrium-wt/M1-63-gate-r3-mcp-uris` · Merges into `dev` after a clean review (D-120)

## Read first
- `docs/agents/reviews/M1-gate-r3-neon.md`, finding **4**, including the related `$HOME/... Application Support` gap.
- `docs/agents/decisions.md` D-225 and D-232.
- The M1-60 handoff and its reviews (`reviews/M1-60-gate-r2-policy-rules-round1..8.md`), which cover the MCP tiers, the "not a path" rule and the budgets.

## Goal
1. `evaluate_mcp` runs `file_url_paths` (as `evaluate_fetch` does, after the same trimming) over every extracted string.
   - Each decoded, raw and backslash-normalized path goes into tier 0 with `ReadWrite` and into `dev::check_path_strings`.
   - An undecodable `file:` URI is `Unread(UnresolvablePath)`.
   - The review's cases are HardDeny `credential-read` or `atrium-self` in every setting, including `%20`-encoded `Application Support`.
2. `$HOME/…`, `${HOME}/…` and `~/…` values containing spaces are candidates. They are expanded, or Unread, and never skipped. The review's `$HOME/Library/Application Support/Atrium/atrium.db` case is HardDeny.
3. Every M1-60 behavior stays: tiers, caps, D-232, and no ordinary prose that starts asking.

## Owned paths
- The MCP parts of `crates/atrium-core/src/policy/v4/evaluate.rs` (`evaluate_mcp`, `mcp_*`), plus `file_url_paths` if it must be shared.
- `dev::path_like` / `check_path_strings` in `policy/v4/evaluate/dev/mod.rs`, only as far as MCP needs. M1-62 owns the rest of `dev/`.
- A new test file, `crates/atrium-core/tests/m1_gate_r3_mcp.rs`.
- The handoff `docs/agents/handoffs/M1-63-gate-r3-mcp-uris.md`.

## Rules
- `docs/agents/README.md`. Never write test data or scripts through a shell heredoc, `python3 -c` or `sh -c`: use the file tools.
- **Tests first.** Every case becomes a row that fails on the branch point, then passes.
- **Toolchain 1.99.1.** Use your own target dir of at least 28 characters (`CARGO_TARGET_DIR=/home/rodrigo/.t63-target-dir-x`) with `CARGO_BUILD_JOBS=8`. Never build in, or `cargo clean`, `/home/rodrigo/atrium/target`. The 4 budget tests must pass there.
- You may run `cargo fmt --all` and `cargo check/clippy/test -p atrium-core`.
- Commit on your branch (`M1-63: …`). Never push or merge. Finish with the handoff and a short report.
