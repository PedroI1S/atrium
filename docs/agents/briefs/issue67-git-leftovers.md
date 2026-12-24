# issue67-git-leftovers: atrium-git leaves nothing behind, and no ref name is over its cap

Model: Claude Opus 5.6 · Reviewer: Gemini 4 Neon, read-only (Claude Sonnet when Gemini's quota is used up, D-P016)
Issue: #67 · Go: Pedro, 2026-12-24 · Branch: `agent/opus/issue67-git-leftovers`, from `dev` · Worktree: `../atrium-wt/issue67-git-leftovers`

## Goal
Atrium-git leaves nothing behind, and no ref name is over its cap. Read the issue in full, with its comments (`gh issue view 67 --comments`), and the rules for workers in `docs/agents/README.md`.

## Owned paths
- `crates/atrium-git/**`
- `docs/agents/handoffs/issue67-git-leftovers.md`
- Since review round 1: `crates/atrium-host/src/inherit.rs` (new) and its `pub mod` line in `crates/atrium-host/src/lib.rs`. Not `supervise.rs`, which #63 owns.

## What must hold
1. **A process record after a cancel** (`execute_owned`, `src/runner.rs`): a cancel or a deadline while `recorder.intent` is pending returns only once the intent has settled and its record is cleared, within a limit. After the limit it returns anyway, and the detached clearing goes on as today. The cancel's own answer doesn't change.
2. **Ref names over `MAX_REF_BYTES`**: S14 of `docs/contracts/m2-stage1.md` applies to `PushSpec.dest_ref`, `CommitInfo.branch` and `UpstreamStatus.name`: an identifier over its cap is refused or left out as S14 says for that kind of field, never sent, never cut. `refs/heads/` counts for `dest_ref`. A name of exactly the cap still works.
3. **Files that nothing sweeps**: a commit's list of paths (`src/commit.rs`) is gone as soon as git has read it, or never has a name in the file system. If git can take the list on stdin, prefer that. The folder of a fingerprint (`src/snapshot.rs`) can't be removed early; use the smallest measure that this crate can take alone, and say in the handoff what a daemon killed at that moment still leaves. No sweep of folders by a name pattern in the shared temp folder: that could remove somebody else's files.

## Tests
A test for each that fails without its fix: a recorder whose `intent` is held back while the run is cancelled; names at the cap, one over, and multi-byte; the temp folder during and after a commit.

## Not here
`atrium-daemon` (another person's open task), the protocol's types and limits.

## Never
A real provider (`claude`, `codex`, `agy`), a real credential path, a signal to a process that the test didn't start, or test data in a shell heredoc. No push, no merge, no other branch.
