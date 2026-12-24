# issue66-archived-session: a session archived before its first event is closed by recovery

Model: Claude Opus 5.6 · Reviewer: Gemini 4 Neon, read-only (Claude Sonnet when Gemini's quota is used up, D-P016)
Issue: #66 · Go: Pedro, 2026-12-24 · Branch: `agent/opus/issue66-archived-session`, from `dev` · Worktree: `../atrium-wt/issue66-archived-session`

## Goal
A session archived before its first event is closed by recovery. Read the issue in full, with its comments (`gh issue view 66 --comments`), and the rules for workers in `docs/agents/README.md`.

## Owned paths
- `crates/atrium-core/src/store/reader.rs`
- `crates/atrium-core/tests/store.rs`
- `crates/atrium-daemon/src/upkeep.rs`
- `crates/atrium-daemon/tests/recovery.rs`
- `docs/agents/handoffs/issue66-archived-session.md`

## What must hold
1. After a restart, a session without events whose thread was archived is closed (`sessions.ended_ms` is set), and `RemoveWorkspace` and `RemoveRoot` no longer answer `Busy` because of it (S13: "Finished history never refuses").
2. Its cleanup follows the same rule as for listed threads: a process that recovery must end or can't verify is treated exactly as for a listed thread. A session whose process may still be alive isn't called finished.
3. Threads that aren't archived, and sessions with events, are recovered exactly as before, and none is closed twice.
4. The archived thread stays archived and gets no new entry in the inbox, unless the listed path gives one for a reason that holds here too.
5. A second restart changes nothing more.
6. The `Store` trait (`crates/atrium-core/src/lib.rs`) is a contract. Solve it without changing the trait if you can. If you can't, stop and say in the handoff what you need.

## Tests
The case of the issue, through the daemon: a session, archived before its first event, a restart, then the removal succeeds. It fails without the fix.

## Not here
`crates/atrium-daemon/src/{lib,commands,sessions,workspaces}.rs`: another person's open task (#9) changes them. If the fix needs one of them, stop and say so.

## Never
A real provider (`claude`, `codex`, `agy`), a real credential path, a signal to a process that the test didn't start, or test data in a shell heredoc. No push, no merge, no other branch.
