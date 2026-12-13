# M2S1-05-store: store: migration 0002 and `WorkspaceStore`

Model: Claude Sonnet 5.5 subagent · Reviewer: GPT-6.1 Sol via Codex, read-only (the contract names Neon or Argon; agy is out of quota, D-235)
Go: D-245 (rodrigo), once the contract is frozen · Branch: `agent/sonnet/M2S1-05-store`, from `dev` · Worktree: `../atrium-wt/M2S1-05-store` · Merges into `dev` after a clean review (D-120)

## Read first
- `docs/contracts/m2-stage1.md` (frozen): §1, §2, §3.6, S12, S13 and S15, §5, and this task's requirements in §8. The contract is the specification. This brief adds only what the contract leaves to the orchestrator.
- `docs/agents/README.md`, the rules for workers.

## Goal
Implement every numbered requirement of **M2S1-05** in §8, and every §4 promise that your owned paths implement, each with that promise's **Test**.

## Owned paths
- `crates/atrium-core/src/store/**`, including the migration's registration
- `crates/atrium-core/tests/m2s1_store*.rs`
- `docs/agents/handoffs/M2S1-05-store.md`

Anything else is another task's. If the contract has to change, append a request to `docs/agents/change-requests.md` and stop on that point.

## Notes
- `schema/0002_workspaces.sql` is frozen: a DDL change is a change request.
- M2S1-08 works in `src/attention/**` of the same crate at the same time. Don't touch it.

## Rules
- **Tests first.** Un-ignore each `M2S1-05` stub as you implement it; none may remain ignored at the end. Don't weaken or rename a stub. Add tests for the requirements that have none.
- Never write test data, files or scripts through a shell heredoc, `python3 -c`, `sh -c` or `sed -i`: use your file tools. No test touches the real home folder, real credentials or the user's configuration.
- Toolchain 1.99.1. Use `CARGO_TARGET_DIR=/home/rodrigo/.t-m2s1-05-target-dir` and `CARGO_BUILD_JOBS=4`. Never build in, or `cargo clean`, `/home/rodrigo/atrium/target`.
- You may run `cargo fmt --all` and `cargo check`, `clippy` and `test` for `atrium-core` (this replaces README rule 4 on this machine, D-211). Run them in the foreground.
- Commit on your branch (`M2S1-05: …`). Never push or merge.

## Done
- Clippy passes with `-D warnings`, the crate's full test suite passes, and no process is left running.
- The handoff says what is done, what isn't, and which promises' tests are where, with exact test counts.
- Final message: at most 8 lines.
