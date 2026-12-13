# M2S1-02-git: `atrium-git`

Model: GPT-6.1 Sol via `codex exec` · Reviewer: Claude Opus 5.5, read-only
Go: D-245 (rodrigo), once the contract is frozen · Branch: `agent/sol/M2S1-02-git`, from `dev` · Worktree: `../atrium-wt/M2S1-02-git` · Merges into `dev` after a clean review (D-120)

## Read first
- `docs/contracts/m2-stage1.md` (frozen): §1, §2, §3.2 and §3.5 (git), S3–S7, S9, S13, S14 and S18, §5, and this task's requirements in §8. The contract is the specification. This brief adds only what the contract leaves to the orchestrator.
- `docs/agents/README.md`, the rules for workers.

## Goal
Implement every numbered requirement of **M2S1-02** in §8, and every §4 promise that your owned paths implement, each with that promise's **Test**.

## Owned paths
- `crates/atrium-git/**`: bodies and tests. The declarations in `src/lib.rs` are frozen.
- `docs/agents/handoffs/M2S1-02-git.md`

Anything else is another task's. If the contract has to change, append a request to `docs/agents/change-requests.md` and stop on that point.

## Notes
- Tests build their own repositories in temporary folders, with `GIT_CONFIG_GLOBAL=/dev/null`, `GIT_CONFIG_NOSYSTEM=1` and a fixed identity. No test reads or writes the user's git configuration, or uses the network.
- The requirement names git 2.39 as well as the current git. If 2.39 isn't installed, don't download it: list in the handoff what still needs a run there.

## Rules
- **Tests first.** Un-ignore each `M2S1-02` stub as you implement it; none may remain ignored at the end. Don't weaken or rename a stub. Add tests for the requirements that have none.
- Never write test data, files or scripts through a shell heredoc, `python3 -c`, `sh -c` or `sed -i`: use your file tools. No test touches the real home folder, real credentials or the user's configuration.
- Toolchain 1.99.1. Use `CARGO_TARGET_DIR=/tmp/atrium-m2s1-02-target-dir` and `CARGO_BUILD_JOBS=4`. Never build in, or `cargo clean`, `/home/rodrigo/atrium/target`.
- You may run `cargo fmt --all` and `cargo check`, `clippy` and `test` for `atrium-git` (this replaces README rule 4 on this machine, D-211). Run them in the foreground.
- Codex's sandbox can't write git metadata or `~/.cargo`: don't commit (the orchestrator does), and use `--offline` if a command tries to download. Never push or merge.

## Done
- Clippy passes with `-D warnings`, the crate's full test suite passes, and no process is left running.
- The handoff says what is done, what isn't, and which promises' tests are where, with exact test counts.
- Final message: at most 8 lines.
