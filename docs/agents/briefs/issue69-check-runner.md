# issue69-check-runner: the check runner asks at the right moments

Model: Claude Opus 5.6 · Reviewer: Gemini 4 Neon, read-only (Claude Sonnet when Gemini's quota is used up, D-P016)
Issue: #69 · Go: Pedro, 2026-12-24 · Branch: `agent/opus/issue69-check-runner`, from `dev` · Worktree: `../atrium-wt/issue69-check-runner`

## Goal
The check runner asks at the right moments. Read the issue in full, with its comments (`gh issue view 69 --comments`), and the rules for workers in `docs/agents/README.md`.

## Owned paths
- `crates/atrium-checks/**`
- `docs/agents/handoffs/issue69-check-runner.md`

## What must hold
Only the part of the issue about `atrium-checks` (its second point, and the first bullet of its comment).
1. **Paused after `intent`:** when the runner has waited (paused) between `intent` and the spawn, it asks again before it starts the process, the same question as before the wait. If the answer is no, nothing is started and the intent's record is cleared.
2. **The timeout starts at the spawn**, not after `confirm` returns. A store that hangs in `confirm` doesn't give the check more time. The process is still ended through its recorded group, as today.
3. **No closing fingerprint for a run that started no check** (cancelled or refused before its first one): it ends at once and gives its slot back. A run that started at least one check still gets it.
4. **The worktree by path:** close the window between the daemon's last look and the spawn with a handle to the folder for the cwd, if that can be done inside this crate without `unsafe` and without a contract change. Otherwise leave it, and write in the handoff exactly what is needed and where.
5. The order of the records (`intent`, `confirm`, clear) and what recovery finds after a crash at any point stay as S13 and the contract say.

## Tests
Each point has a test that fails without its fix. Use the crate's own fakes for the recorder and the store; no sleeps that a slow CI machine can miss.

## Not here
The issue's first point (`supervise.rs`, owned by #63 now), and the second bullet of its comment (`atrium-daemon`).

## Never
A real provider (`claude`, `codex`, `agy`), a real credential path, a signal to a process that the test didn't start, or test data in a shell heredoc. No push, no merge, no other branch.
