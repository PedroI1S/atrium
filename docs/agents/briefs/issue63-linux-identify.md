# issue63-linux-identify: three small gaps in identifying a child on Linux

Model: Claude Opus 5.6 · Reviewer: Gemini 4 Neon, read-only (Claude Sonnet when Gemini's quota is used up, D-P016)
Issue: #63 · Go: Pedro, 2026-12-24 · Branch: `agent/opus/issue63-linux-identify`, from `dev` · Worktree: `../atrium-wt/issue63-linux-identify`

## Goal
Three small gaps in identifying a child on Linux. Read the issue in full, with its comments (`gh issue view 63 --comments`), and the rules for workers in `docs/agents/README.md`.

## Owned paths
- `crates/atrium-host/src/supervise.rs` and its unit tests
- tests in `crates/atrium-host/tests/` that belong to `supervise.rs`
- `docs/agents/handoffs/issue63-linux-identify.md`

## What must hold
1. `resolve_spawn_executable` skips a `PATH` entry that this user can't execute, as the kernel's `execvp` search does, and looks at the child's own `PATH`. After `env_remove("PATH")` it does what the spawn itself does in that case (check std's behaviour, and say it in a comment), never something else.
2. A leader that exits just after its first thread started is identified through a living thread, or the answer is a passing "try again" within a bound. `ENOENT` is never the final answer for a process that lives.
3. A process group of `-1` in `/proc/<pid>/stat` means "no process" (a task that is being removed), not `InvalidData`. Any other malformed group is still `InvalidData`.
4. **`identify` and `kill_recorded` don't become less strict**: no case that was refused as another process, or as unverified, is accepted now. When in doubt, refuse.
5. macOS behaves as before.

## Tests
Each has a test that fails without its fix, or a reason in the handoff why it can't do harm. This Mac can't build for Linux: put parsing and search logic into functions that both systems compile and test, and mark what only CI can show.

## Not here
Issue #69's first point (an identity that survives `exec`): it is the next task on this file.

## Never
A real provider (`claude`, `codex`, `agy`), a real credential path, a signal to a process that the test didn't start, or test data in a shell heredoc. No push, no merge, no other branch.
