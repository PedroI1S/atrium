# M1-56-linux-service-files: an ordinary write stays a rememberable ask on Linux once the service files exist

Model: Claude Opus 5.5, as a Claude Code subagent on rodrigo's machine · Reviewer: Gemini 4 Neon `high`, read-only (cross-provider)
Go: D-216 (rodrigo) · Branch: `agent/opus/M1-56-linux-service-files`, from `dev` @ `efef186` · Worktree: `../atrium-wt/M1-56-linux-service-files`

## Background
M1-53 (`docs/agents/briefs/M1-53-gate-daemon.md`, finding M1) made the daemon protect Atrium's login service files and the app (`protected_paths` in `crates/atrium-daemon/src/lib.rs`, around lines 741–900). It was merged on Pedro's Mac and never run on Linux. On Linux, `dev` fails one of its tests, every run:

```
crates/atrium-daemon/tests/protected_service_files.rs
  an_ordinary_approval_stays_rememberable_with_the_new_protected_paths
panicked at protected_service_files.rs:310:17:
no app, service files installed: ToolCheck { … subject: Command { line: "touch proj/notes.txt", cwd: None } … }:
ApprovalTicket { …, rememberable: false, unread: Some(Unread) }
```

The test expects an ordinary write in the home (`touch proj/notes.txt`, and a `Write` file tool on `~/proj/a.txt`) to ask **rememberable, fully read** (`unread: None`). It does before the service files are installed. After `install_fake_service_files` (on Linux: `~/.config/systemd/user/atriumd.service` and a **symlink** `~/.config/systemd/user/default.target.wants/atriumd.service` → the service file), the command is Unread. macOS installs a single plain file (`~/Library/LaunchAgents/dev.atrium.daemon.plist`), which is why Pedro's runs passed. The daemon's folder in this test also has more entries than `FS_MAX_ENTRIES_READ` (16,384).

The protected-path set, the gate's protected-path checks and the listing budget are the likely places; find the actual cause first (reproduce, then narrow it: plain file vs symlink, 17,000 entries vs few, `Bash` vs `Write`).

## Goal
- Find the root cause, and fix it so the contract holds on Linux: an ordinary write that touches no protected path is a rememberable, fully read ask; writes to the service files (both spellings, link and target, before and after they exist) stay HardDeny `atrium-self` (the other tests in `protected_service_files.rs` must keep passing).
- Cite the contract section that fixes each expectation (`docs/contracts/m1.md` §9, `docs/contracts/m1-policy-rev4.md` as relevant). Don't weaken a protection to make the test pass.
- Add a regression test for the cause itself (e.g. a symlinked protected file in an otherwise ordinary home), Linux-gated only if the cause is Linux-only.

## Owned paths
- `crates/atrium-daemon/` (src and tests).
- The handoff `docs/agents/handoffs/M1-56-linux-service-files.md`.
- **Not yours:** `crates/atrium-core/src/policy/**` is owned by M1-52, which is in rework right now. If the fix needs a change there, **stop**: write the exact change (file, function, diff sketch, the failing case) in your handoff under "Needs M1-52's paths" and finish; the orchestrator routes it into M1-52's next round (D-120). The contract, `atrium-protocol` and the app are not yours either.

## Rules
- Follow `docs/agents/README.md` (no test data in shell heredocs; use the file tools).
- Toolchain: `rust-toolchain.toml` pins 1.99.1. Prefix cargo with `CARGO_TARGET_DIR=/home/rodrigo/.t56 CARGO_BUILD_JOBS=8`.
- On this workspace (D-211) you may run `cargo fmt --all`, `cargo check -p atrium-daemon --tests`, `cargo clippy -p atrium-daemon --tests -- -D warnings`, `cargo test -p atrium-daemon`. Not the workspace.
- Commit on your branch (`M1-56: …`). Never push, merge or touch `dev`/`main`.
- Finish with the handoff (root cause with evidence, the fix, tests, results) and a short report.
