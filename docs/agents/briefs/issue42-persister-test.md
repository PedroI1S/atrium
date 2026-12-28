# issue42-persister-test: the persister test doesn't depend on how busy the machine is

Model: Claude Sonnet 5.5 subagent · Reviewer: GPT-6.1 Sol via Codex, read-only
Issue: #42 · Go: rodrigo, 2026-12-18 · Branch: `agent/sonnet/issue42-persister-test`, from `dev` · Worktree: `../atrium-wt/issue42-persister-test`

## Goal
`shell::tests::the_persister_writes_again_after_a_quiet_period` (`app/src-tauri/src/shell.rs`) passes on a busy machine, and still fails if a second save after a quiet period is never written. Read issue #42 for the failure on CI.

## Owned paths
- the `#[cfg(test)]` tests in `app/src-tauri/src/shell.rs` (not the persister itself)
- `docs/agents/handoffs/issue42-persister-test.md`

## What to do
- Wait until the first write has happened (an event, with a generous limit such as 30 s) before saving again, instead of sleeping 150 ms. Then wait until the second write has happened, also bounded, before `shutdown`, so that the test shows that the second save is written after a quiet period, not only by `shutdown`.
- Check the sibling tests of `Persister` in the same file for the same pattern (a sleep standing for "long enough"), and fix them the same way.
- Prove it: put a defect back once (for example a persister that never writes a value saved after its first burst, until shutdown) and see the test fail; restore it.

## Rules
- Don't change the persister's code or anything outside the owned paths. If the test can't be written without such a change, stop and say why.
- Toolchain 1.99.1, `CARGO_TARGET_DIR=/home/rodrigo/.t-issue42-target-dir`, `CARGO_BUILD_JOBS=8`, `--offline`. Run `cargo fmt --all`, and clippy and the tests for `atrium-app` only, in the foreground. Run the test 20 times alone, and the `shell` tests with 6 copies at once.
- Never write files with shell heredocs, `python3 -c`, `sh -c` or `sed -i`: use your file tools.
- Commit on your branch (`#42: …`, files by name). Never push or merge.

## Done
Clippy with `-D warnings` and the `atrium-app` tests pass; a short handoff with the counts; final message at most 6 lines.
