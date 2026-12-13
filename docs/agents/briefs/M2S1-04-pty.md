# M2S1-04-pty: `atrium-host`: PTY and recorded sessions

Model: Claude Opus 5.5 subagent (the contract names Argon, or Neon on rodrigo's machine; agy is out of quota, D-235) · Reviewer: GPT-6.1 Sol via Codex, read-only
Go: D-245 (rodrigo), once the contract is frozen · Branch: `agent/opus/M2S1-04-pty`, from `dev` · Worktree: `../atrium-wt/M2S1-04-pty` · Merges into `dev` after a clean review (D-120)

## Read first
- `docs/contracts/m2-stage1.md` (frozen): §1, §2, §3.5 (host), S10 and S13, §5, and `m1.md` §10, and this task's requirements in §8. The contract is the specification. This brief adds only what the contract leaves to the orchestrator.
- `docs/agents/README.md`, the rules for workers.

## Goal
Implement every numbered requirement of **M2S1-04** in §8, and every §4 promise that your owned paths implement, each with that promise's **Test**.

## Owned paths
- `crates/atrium-host/src/pty.rs` bodies
- the new items' bodies in `crates/atrium-host/src/supervise.rs` (M1's existing items stay unchanged)
- `crates/atrium-host/tests/m2s1_{pty,supervise}.rs`
- `docs/agents/handoffs/M2S1-04-pty.md`

Anything else is another task's. If the contract has to change, append a request to `docs/agents/change-requests.md` and stop on that point.

## Notes
- The macOS code can't run on this machine. Write it, keep it compiling by inspection, and list in the handoff the exact macOS commands Pedro must run. Never report it as tested.
- `unsafe` is allowed in this crate, with a `SAFETY` comment on each block.

## Rules
- **Tests first.** Un-ignore each `M2S1-04` stub as you implement it; none may remain ignored at the end. Don't weaken or rename a stub. Add tests for the requirements that have none.
- Never write test data, files or scripts through a shell heredoc, `python3 -c`, `sh -c` or `sed -i`: use your file tools. No test touches the real home folder, real credentials or the user's configuration.
- Toolchain 1.99.1. Use `CARGO_TARGET_DIR=/home/rodrigo/.t-m2s1-04-target-dir` and `CARGO_BUILD_JOBS=4`. Never build in, or `cargo clean`, `/home/rodrigo/atrium/target`.
- You may run `cargo fmt --all` and `cargo check`, `clippy` and `test` for `atrium-host` (this replaces README rule 4 on this machine, D-211). Run them in the foreground.
- Commit on your branch (`M2S1-04: …`). Never push or merge.

## Done
- Clippy passes with `-D warnings`, the crate's full test suite passes, and no process is left running.
- The handoff says what is done, what isn't, and which promises' tests are where, with exact test counts.
- Final message: at most 8 lines.
