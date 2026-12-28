# issue68-ownership-marks: marks in `atrium-git`, and a last decision before each process

Model: GPT-6.3 Astra via Codex, effort `high` (D-R001: processes, locks, the state of git), or Claude Opus 5.5 while Codex is out of its limit · Reviewer: from another provider than the author, read-only
Issue: #68 · Go: rodrigo, 2026-12-20 · Branch: `agent/<model>/issue68-ownership-marks`, from `dev` with #71 (the contract) and #72 (#70) merged · Worktree: `../atrium-wt/issue68-ownership-marks`

## Goal
The code of the contract change #71 outside the daemon. `atrium-daemon` follows in #9, which can't merge without this.

## Owned paths
As `docs/contracts/m2-stage1.md` §2 says for #68:
- `crates/atrium-host/src/supervise.rs`: `ProcessRecorder::start` only
- `crates/atrium-git/**`: `OwnedTree`, `BranchDelete`, the marks (`mark_worktree`, `verify_worktree`, `verify_branch`), the changed signatures, the runner's use of `start`, tests
- `crates/atrium-checks/**`: the runner's use of `start`, and the recorders of its tests
- `docs/agents/handoffs/issue68-ownership-marks.md`

`atrium-daemon` on `dev` must still compile: if a recorder there needs `start`, add the smallest one and list it. The real one is #9's.

## Read first
The contract: §3.5, S3, S7, S9, S13. The review of #9 that led here: findings 1 to 5, 9 and 16 of `docs/agents/reviews/M2S1-07a-ab-astra-r3.md`, on the branch of PR #64. `docs/agents/handoffs/issue70-symbolic-refs.md`. `docs/agents/README.md`, the rules for workers.

## What must hold
1. **`start(id, cleanup, spawn)`** has no default implementation: one that always allows would hide a recorder that forgot it. In both runners nothing lies between its `true` and the spawn, and a refusal leaves no process, no row and no changed file. The result of `spawn_recorded` isn't lost if the closure ran. `cleanup` is true only for a process that undoes or verifies a write this call has begun; setting the upstream after a push is neither.
2. **A refusal before anything changed** is `Cancelled { cleaned: true }`, and no cleanup is tried. **A refusal in the middle** of a method that runs several processes: the cleanup that the method owes still runs, through `start` as well, and the answer says honestly whether it is clean.
3. **The worktree's mark** is written as a new file in one step, so that a crash never leaves half of one, and read without following links and within a limit. The folder is git's own for exactly this checkout, checked in both directions; relative paths work, and no link is followed in any part of the way. `mark_worktree` also needs the stored inode and the `index`, and leaves another mark alone. The device number is never compared. `verify_worktree` answers `None` only if nothing is at the path and nothing on the way (a link, an unreadable folder) leaves that open; `remove_worktree` then is `Ok` without git.
4. **The branch's mark** is written and removed through git, in the repository's own configuration, whatever includes or worktree configuration exist (`--local --no-includes`). It counts only if it is there exactly once. `create_branch` refuses a name with `]`. If it can't be written, `create_branch` takes back the branch it has just made, or says that it couldn't.
5. **`delete_branch`** answers `Missing` first (a symbolic or unreadable ref isn't missing), deletes nothing without an expected tip, then checks in S7's order, `NotMerged` last (merged into the branch that the main checkout has), then removes the mark, then deletes. **`remove_worktree`** compares inode and mark last, right before git starts.
6. Everything that #70 did stays: no write through a symbolic ref, absence proved.
7. Works with git 2.39 and later, and on macOS.

## Tests
Each case that S7 and S13 name, as far as these crates can show it, with barriers instead of sleeps; each fails without its check. Existing tests change only where a signature does.

## Rules
Those of `docs/agents/briefs/issue70-symbolic-refs.md`, with `atrium-host`, `atrium-git` and `atrium-checks` tested and the whole workspace checked with clippy.

## Done
Clippy and the tests of the three crates pass; a short handoff; final message at most 10 lines.

## Taken over on 2026-12-27 (D-P020)
Pedro's side continues this task. Changes to the brief above:
- **Model:** Claude Opus 5.6. **Reviewer:** Gemini 4 Neon while `agy` has quota, else a fresh Claude Sonnet (D-P016). **Branch:** `agent/opus/issue68-ownership-marks`, with `dev` at `bc0fc0c6` merged.
- **`dev` has moved on in these files** since the brief was written: #67 (git leftovers), #69 (the check runner asks at the right moments), #99/#103 (a pause takes the permission back; a cancel ends the wait for `confirm` and for a fingerprint), #113/#123 (time limits), #131 (a reaped child is recognised by pid and start time). Read `may_start`, `confirm` and the pause in `crates/atrium-checks` as they are now, and the contract's §3.5 as it is on `dev`. What these changes promise stays.
- **The daemon side is being written at the same time** on PR #64, which waits for this. Don't touch `crates/atrium-daemon` beyond the smallest `start` that lets it compile. Put into the handoff what the daemon must do with each new item: that section is the brief of its last round.
- **Builds:** `CARGO_TARGET_DIR=/Users/pedro/.t-68 CARGO_BUILD_JOBS=3`. `cargo fmt`, `cargo check` and clippy on the three crates and on `atrium-daemon`, and your own new or changed test files. The full suites run in a verification task after you.
