# M1-64-gate-r3-daemon-adapters: M1 gate round 3, systemd unit dirs budget and Codex array commands (Neon r3 8, 9)

Model: Claude Sonnet 5.5, Claude Code subagent on rodrigo's machine · Reviewer: GPT-6.1 Sol (Codex), read-only (cross-provider)
Go: D-233 (orchestrator under D-226) · Branch: `agent/sonnet/M1-64-gate-r3-daemon-adapters`, from `dev` · Worktree: `../atrium-wt/M1-64-gate-r3-daemon-adapters` · Merges into `dev` after a clean review (D-120)

## Read first
- `docs/agents/reviews/M1-gate-r3-neon.md`, findings **8** and **9**.
- The M1-61 handoff and reviews (`reviews/M1-61-gate-r2-daemon-adapters-round1..6.md`), which cover the `UnitPath` discovery.

## Goal
1. **Finding 8:** system `UnitPath`/`XDG_*_DIRS` entries must not break ordinary writes on a real Linux host.
   - `atrium_protected_paths` keeps the user paths and the daemon executable first.
   - Entries that the daemon's user can't write (the deepest existing ancestor isn't writable by the user, e.g. root-owned `/usr/lib/systemd/user`, `/etc/systemd/user`, `/nix/store`) are dropped at startup, because an agent running as the user can't plant a unit there.
   - What's left is bounded so that it can't exhaust the listing budget.
   - Add tests with the review's rig: a `0700` dir, a dir with 17 000 entries, and a root-owned dir simulated by an injected writability check. `Write proj/a.txt` stays Allow in FullAccess and rememberable in Home. Every M1-61 `atrium-self` case stays a HardDeny.
2. **Finding 9:** Codex array `command` payloads.
   - An empty array, or one with any non-string element, gives `ToolSubject::Unknown`.
   - Otherwise each element is POSIX single-quoted before joining.
   - Add tests.

## Owned paths
- `crates/atrium-daemon/src/lib.rs` (`atrium_protected_paths` and what it calls) and `crates/atrium-host/src/lifecycle.rs` (unit paths).
- `crates/atrium-daemon/tests/protected_service_files.rs`.
- `crates/atrium-agents/src/codex/tools.rs` and its tests.
- The handoff `docs/agents/handoffs/M1-64-gate-r3-daemon-adapters.md`.

## Rules
- `docs/agents/README.md`. Never write test data or scripts through a shell heredoc, `python3 -c` or `sh -c`: use the file tools.
- **Tests first.** Every case becomes a test that fails on the branch point, then passes.
- **Toolchain 1.99.1.** Use `CARGO_TARGET_DIR=/home/rodrigo/.t64-target-dir-x CARGO_BUILD_JOBS=8`. Never build in, or `cargo clean`, `/home/rodrigo/atrium/target`. You may run `cargo fmt --all` and `cargo check/clippy/test -p atrium-daemon -p atrium-host -p atrium-agents`.
- Commit on your branch (`M1-64: …`). Never push or merge. Finish with the handoff and a short report.
