# M2S1-03-checks: `atrium-checks`

Model: GPT-6.1 Sol via `codex exec` · Reviewer: Claude Sonnet 5.5, read-only
Go: D-245 (rodrigo), once the contract is frozen · Branch: `agent/sol/M2S1-03-checks`, from `dev` · Worktree: `../atrium-wt/M2S1-03-checks` · Merges into `dev` after a clean review (D-120)

## Read first
- `docs/contracts/m2-stage1.md` (frozen): §1, §2, §3.3 (checks), §3.5 (checks), §3.7, S2, S8, S12, S13 and S15, §5, and this task's requirements in §8. The contract is the specification. This brief adds only what the contract leaves to the orchestrator.
- `docs/agents/README.md`, the rules for workers.

## Goal
Implement every numbered requirement of **M2S1-03** in §8, and every §4 promise that your owned paths implement, each with that promise's **Test**.

## Owned paths
- `crates/atrium-checks/**`: bodies and tests. The declarations in `src/lib.rs` and the fixtures in `tests/fixtures/**` are frozen.
- `docs/agents/handoffs/M2S1-03-checks.md`

Anything else is another task's. If the contract has to change, append a request to `docs/agents/change-requests.md` and stop on that point.

## Notes
- Trust (S2) is enforced through `may_start` and the daemon (M2S1-07a). Here, run exactly the stored `RunConfig` and never re-read `atrium.toml`.
- Timeout and cancel tests use real child processes and must leave none behind.

## Rules
- **Tests first.** Un-ignore each `M2S1-03` stub as you implement it; none may remain ignored at the end. Don't weaken or rename a stub. Add tests for the requirements that have none.
- Never write test data, files or scripts through a shell heredoc, `python3 -c`, `sh -c` or `sed -i`: use your file tools. No test touches the real home folder, real credentials or the user's configuration.
- Toolchain 1.99.1. Use `CARGO_TARGET_DIR=/tmp/atrium-m2s1-03-target-dir` and `CARGO_BUILD_JOBS=4`. Never build in, or `cargo clean`, `/home/rodrigo/atrium/target`.
- You may run `cargo fmt --all` and `cargo check`, `clippy` and `test` for `atrium-checks` (this replaces README rule 4 on this machine, D-211). Run them in the foreground.
- Codex's sandbox can't write git metadata or `~/.cargo`: don't commit (the orchestrator does), and use `--offline` if a command tries to download. Never push or merge.

## Done
- Clippy passes with `-D warnings`, the crate's full test suite passes, and no process is left running.
- The handoff says what is done, what isn't, and which promises' tests are where, with exact test counts.
- Final message: at most 8 lines.
