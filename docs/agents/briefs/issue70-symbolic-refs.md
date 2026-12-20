# issue70-symbolic-refs: `atrium-git` never writes through a symbolic ref

Model: Claude Opus 5.5 (Codex, which D-R001 names for this, is out of its limit) · Reviewer: GPT-6.3 Astra (`xhigh`) or Gemini 4 Neon, read-only
Issue: #70 · Go: rodrigo, 2026-12-20 · Branch: `agent/opus/issue70-symbolic-refs`, from `dev` · Worktree: `../atrium-wt/issue70-symbolic-refs`

## Goal
Deleting a branch, making one or pushing changes exactly the ref that was named, never the one it points to. And a failed look at a ref is never taken for "it doesn't exist". Read issue #70: both defects were repeated with git 2.56.1.

## Owned paths
- `crates/atrium-git/src/**`, as far as the goal needs it
- `crates/atrium-git/tests/issue70.rs` (new), and shared test helpers if they need an addition
- `docs/agents/handoffs/issue70-symbolic-refs.md`

## Read first
- `docs/contracts/m2-stage1.md`: §3.5 (the signatures and which methods are W and automatic-safe), S3, S4 (the upstream step), S5, S6, S7, S9, S14.
- `lib.rs` (`create_branch`, `delete_branch`), `push.rs`, `repository.rs` (`optional`, `head`, `resolve*`), `outcome.rs`, and every other place that writes a ref or asks whether one exists.
- `docs/agents/README.md`, the rules for workers.

## What must hold
1. **`delete_branch`** refuses a symbolic `refs/heads/<branch>` with `Precondition` and changes nothing. It deletes with `--no-deref` and the expected tip. A ref that turns symbolic between the check and the deletion mustn't cost another branch either.
2. **The upstream step of a push** writes only `refs/remotes/<remote>/<branch>`: not through a symbolic ref, and with the value that the push saw as the expected old one. If that can't be done, the push still counts as pushed, with `upstream_set: false` (S4), and nothing else has changed.
3. **The same mistake elsewhere:** go through every command that writes or deletes a ref, `git branch` and `git worktree add` included, and through the branch a worktree is made on. Try each with a symbolic ref in a scratch repository. `HEAD` is symbolic by design and stays as it is.
4. **Absence is proved, not guessed.** `optional` takes every failure of git for "it doesn't exist". Where a wrong "no" leads to a deletion, a success or a write (`delete_branch` proving that the branch is gone, above all), an error has to stay an error. `show-ref --verify --quiet` answers 1 for a malformed or dangling ref too, so it doesn't prove absence by itself. Where a wrong "no" only leaves something out of a display, say so and leave it.
5. Messages name the ref and say what the user can do.

## Limits
- Public signatures and the contract stay as they are. If something can't be done without changing them, write it in the handoff and stop there.
- Only commands that S9 and §3.5 allow. Nothing here reads content or runs a hook.
- Must work with git 2.39 and later. Say which options you rely on and since when they exist.
- The contract of issue #68 will add marks of ownership and a step right before each process start to this crate. Don't prepare for it.

## Tests
- For each place: the symbolic case, with the other branch's tip and reflog compared before and after, and the ordinary case. Each fails without the fix: put the old code back once and say what failed.
- A ref that can't be read (a malformed loose ref, a failing git) is an error for `delete_branch`, not a success.
- Temporary folders, `HOME` and git configuration of their own; no network; no sleeps.

## Rules
- Toolchain 1.99.1; build in this worktree's own `target/` (`CARGO_TARGET_DIR=target`), `CARGO_BUILD_JOBS=6`, `--offline --locked`. Run `cargo fmt --all`, then clippy with `--all-targets -- -D warnings` and the tests for `atrium-git`, and `cargo check` for `atrium-daemon`.
- Change files only with your file tools: no shell heredocs, `python3 -c`, `sh -c` or `sed -i`. Try git commands only in folders you made with `mktemp -d`, and remove them.
- Never start a built `atriumd`. Kill only processes you started, by pid or path. Don't commit, push or merge: the orchestrator does.

## Done
Clippy and all `atrium-git` tests pass; a short handoff with what each place did before and does now, exact counts, and what isn't covered; final message at most 8 lines.
