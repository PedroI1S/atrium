# M1-61-gate-r2-daemon-adapters: M1 gate round 2, Linux service paths, Codex settings and the demo text (Neon 9, 10; Astra 1)

Model: Claude Sonnet 5.5, Claude Code subagent on rodrigo's machine · Reviewer: GPT-6.1 Sol (Codex), read-only (cross-provider)
Go: D-229 (orchestrator under D-226) · Branch: `agent/sonnet/M1-61-gate-r2-daemon-adapters`, from `dev` · Worktree: `../atrium-wt/M1-61-gate-r2-daemon-adapters` · Merges into `dev` after a clean review (D-120)

## Read first
- `docs/agents/reviews/M1-gate-r2-neon.md`, findings **9** and **10**.
- `docs/agents/reviews/M1-gate-r2-astra.md`, finding **1**, the live demo's "Always" step.
- `docs/agents/decisions.md` D-216 (M1-56, the Linux service files).

## Goal
1. **Linux `atrium-self` paths (finding 9):** `atrium_protected_paths` gains, before the daemon executable, so the listing budget can't starve them:
   - `$XDG_CONFIG_HOME/systemd/user/service.d/`;
   - under `$XDG_DATA_HOME/systemd/user/` (default `~/.local/share/systemd/user/`): `atriumd.service`, `atriumd.service.d/` and `service.d/`;
   - under `$XDG_RUNTIME_DIR/systemd/user/`: the same three.

   Every case in the finding is HardDeny `atrium-self` under FullAccess. Extend `crates/atrium-daemon/tests/protected_service_files.rs`, and keep its ordinary-approval test green.
2. **Codex settings (finding 10):**
   - An unreadable plugin `hooks.json` (any error except NotFound) gives `ExternalHooks`.
   - A per-entry `read_dir` error fails closed, as `claude/settings.rs` does.
   - The `rules/` and `plugins/` dirs are deduplicated for Home threads (cwd = home).
   - The project layers' `rules/` and `plugins/` are inspected the same way as the user's.
3. **Demo text (Astra 1):** in `docs/demos/M1-demo.md`, the "Always" step uses `touch /tmp/atrium-live-demo-always.txt` and then repeats it. Keep the redirected command for "Allow once".

## Owned paths
- `crates/atrium-daemon/src/lib.rs` (`atrium_protected_paths` and what it calls), `crates/atrium-host/src/lifecycle.rs` (unit paths), and `crates/atrium-daemon/tests/protected_service_files.rs`.
- `crates/atrium-agents/src/codex/settings.rs` and its tests.
- `docs/demos/M1-demo.md`.
- The handoff `docs/agents/handoffs/M1-61-gate-r2-daemon-adapters.md`.

## Rules
- `docs/agents/README.md`. Never write test data or scripts through a shell heredoc, `python3 -c` or `sh -c`: use the file tools.
- **Tests first.** Every case becomes a test that fails on the branch point, then passes.
- **Toolchain 1.99.1.** Use `CARGO_TARGET_DIR=/home/rodrigo/.t61 CARGO_BUILD_JOBS=8`. You may run `cargo fmt --all` and `cargo check/clippy/test -p atrium-daemon -p atrium-host -p atrium-agents`.
- Commit on your branch (`M1-61: …`). Never push or merge. Finish with the handoff and a short report.
