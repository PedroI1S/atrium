# M2S1-07a, rework: stage C's round 3, and `dev` as it is now

Model: Claude Opus 5.6 · Reviewer: Gemini 4 Neon while `agy` has quota, else a fresh Claude Sonnet, read-only (D-P016)
Issue: #9 · PR #64 · Branch: `agent/astra/M2S1-07a-daemon-workspaces` (rodrigo's, taken over by Pedro's side: D-P020), with `dev` at `bc0fc0c6` merged · Worktree: `../atrium-wt/M2S1-07a-daemon-workspaces`

The task's brief is `M2S1-07a-daemon-workspaces.md`; its goal, owned paths and rules hold. This file is only the next round.

## Read first
`docs/agents/README.md` (rules for workers), the task's brief, `docs/agents/handoffs/M2S1-07a-daemon-workspaces.md`, `-b.md` and `-c.md`, and `docs/contracts/m2-stage1.md` §3.5, S3, S7, S8, S13 and "M2S1-07a must" in §8.

## Do, in this order
1. **It builds and is clean on the merge.** `dev` moved by almost 300 commits, the merge had no text conflict, and nobody has compiled it. Changes that matter here: #48/#55/#63 (policy and identification), #66 (a session archived before its first event), #78/#82 (start again, old socket files), #94/#113/#123 (the tests' time limits: use `dev`'s shared limits), #99/#103 (see 4), #131. Where `dev` and this branch solve the same thing, `dev`'s way stays.
2. **The six findings of `docs/agents/reviews/M2S1-07a-c-opus-r3.md`**, each with a test that fails without the fix. For finding 4, also `workspaces/config.rs:49-57`, which the review names under "Outside this stage": one shared fix. Finding 5 is fixed here, not left to another issue. The handoff names the changed order on one connection (point 5 of the review).
3. **CI's one failure**, on both systems: `worktrees::tests::an_overdue_cleanup_is_ended` (`worktrees/tests.rs:488` and `:583`; run 50641593262 at `a95d4170`). Find the cause. If the test is what is wrong, say why; a longer limit alone is no fix.
4. **Two notes from #103**, in the comments of PR #64: `stop_all` waits for the git of a dropped fingerprint, and the comment on `Recorder::confirm` is outdated. A run that is paused during its opening fingerprint goes back to the queue, so `may_start` and `fingerprint` may be called again for the same run: check that the sink's book holds then.

## Not in this round
The marks and `ProcessRecorder::start` (#68). They are being written on `agent/opus/issue68-ownership-marks`; this branch gets them in its last round. Don't build a stand-in for them, and don't touch `crates/atrium-git`, `crates/atrium-checks` or `crates/atrium-host`. `main.rs`, `server.rs`, `conn.rs` and `codec.rs` belong to other tasks.

## Rules
- Edit files with the edit tools only. Never put test data in a shell heredoc. Tests use temp folders and a fake `HOME`, never a real credential path, and never start a real `claude` or `codex`.
- No push, no merge, no rebase. Commit on this branch, in steps that can be read.
- **Builds:** `CARGO_TARGET_DIR=/Users/pedro/.t-07a CARGO_BUILD_JOBS=3`. `cargo fmt`, `cargo check` and clippy on `atrium-daemon`, and the test files you changed, one at a time. The full suites run in a verification task after you. Delete the folder when you finish.
- Stop only processes that you started.

## Done
Clippy on `atrium-daemon --all-targets` is clean, your tests pass, the handoff (`M2S1-07a-daemon-workspaces.md`) says what holds now, with one line per finding, and what you didn't check. Final message: the commits, what each item came to, and anything open.
