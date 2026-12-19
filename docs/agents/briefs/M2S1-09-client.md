# M2S1-09-client: client, bridge and daemon identity on Linux

Model: GPT-6.3 Astra via Codex, effort `high` (D-R001: a security boundary) · Reviewer: Claude Opus 5.5, read-only
Issue: #10 · Go: rodrigo, 2026-12-18 · Branch: `agent/astra/M2S1-09-client`, from `dev` · Worktree: `../atrium-wt/M2S1-09-client` · Merges into `dev` through a pull request after a clean review and green CI (WORKFLOW.md)

## Read first
- `docs/contracts/m2-stage1.md`: §1, §2, §3.4 (wire), §3.5 (`peer.rs` items), S11, S14 and **S16 in full**, §5, and this task's requirements in §8 (M2S1-09). The contract is the specification. This brief adds only what the contract leaves to the orchestrator.
- M1's identity check, which S16 mirrors: `crates/atrium-host/src/peer.rs` (`verify_app_peer`) and `docs/contracts/m1.md` §4.
- `docs/agents/README.md`, the rules for workers.

## Goal
Implement every numbered requirement of **M2S1-09** in §8, and every §4 promise that your owned paths implement, each with that promise's **Test**: Linux rows in full; on macOS, the interim rule and its rows only.

## Owned paths
- `crates/atrium-client/**`
- `app/src-tauri/src/{lib.rs,bridge.rs,streams.rs,upgrade.rs}`, `app/src-tauri/tests/m2s1_bridge.rs`
- `crates/atrium-host/src/peer.rs`: the **bodies** of S16's new items (their declarations are frozen); `crates/atrium-host/tests/m2s1_daemon_peer.rs`
- `app/src/daemon/{client,reduce}.ts` and their tests
- `docs/agents/handoffs/M2S1-09-client.md`

Anything else is another task's. If the contract has to change, stop on that point and say so in the handoff: the orchestrator opens a `contract` issue.

## Notes
- **S16 is a security boundary.** Fail closed: anything that can't be proven to be the daemon is refused, with the message S16 gives. Pin the process before reading anything about it, as M1's `verify_app_peer` does, and never decide on a pid alone.
- **Pedro's #45** (contract issue #43) adds two macOS-only declarations to `VerifiedDaemon` in `peer.rs` and a step 7 for macOS (M2S1-18's). It may merge while you work; the orchestrator then merges `dev` into your branch. Don't implement macOS step 7: on macOS this task does only the interim rule.
- **The daemon side** of streams and terminals is M2S1-07b, not started. Test the client and the bridge against a scripted daemon, as `crates/atrium-client`'s M1 tests do; the live tests wait for 07b and are listed in the handoff.
- macOS rows can't run here: they must compile (`cargo check --target aarch64-apple-darwin` is not available here, so keep `#[cfg(target_os = "macos")]` code small and obvious) and are listed in the handoff for a run on a Mac.

## Rules
- **Tests first.** Un-ignore each `M2S1-09` stub as you implement it; none may remain ignored at the end. Don't weaken or rename a stub. Add tests for the requirements that have none.
- Never write test data, files or scripts through a shell heredoc, `python3 -c`, `sh -c` or `sed -i`: use your file tools. No test touches the real home folder, real credentials, real sockets of a running Atrium, or the user's configuration.
- Toolchain 1.99.1. Build in this worktree's own `target/` (`CARGO_TARGET_DIR=target`: Codex's sandbox can write only in the worktree and `/tmp`) with `CARGO_BUILD_JOBS=8`. Never build in, or `cargo clean`, `/home/rodrigo/atrium/target`.
- You may run `cargo fmt --all`, and `cargo check`, `clippy` and `test` for `atrium-client`, `atrium-host` and `atrium-app`, and `pnpm typecheck` / `pnpm test` in `app/`. Run them in the foreground, bounded in time; at most 6 copies of a suite at once.
- Codex's sandbox can't write git metadata: don't commit (the orchestrator does). Use `--offline`. Never push or merge.
- Before you finish, go once over your own diff for: a decision taken on something another process can change between the check and the use; a wait without a limit; a test that would pass without the code it is about (put the defect back once and see it fail).

## Done
- Clippy passes with `-D warnings`; the three crates' tests and `pnpm typecheck` / `pnpm test` pass; no process is left running.
- The handoff says what is done, what isn't (macOS rows, live tests), and which promises' tests are where, with exact counts.
- Final message: at most 10 lines.
