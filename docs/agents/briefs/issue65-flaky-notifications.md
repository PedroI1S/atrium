# issue65-flaky-notifications: the notification tests wait for the notification

Model: Claude Opus 5.6 · Reviewer: Gemini 4 Neon, read-only (Claude Sonnet when Gemini's quota is used up, D-P016)
Issue: #65 · Go: Pedro, 2026-12-24 · Branch: `agent/opus/issue65-flaky-notifications`, from `dev` · Worktree: `../atrium-wt/issue65-flaky-notifications`

## Goal
The notification tests wait for the notification. Read the issue in full, with its comments (`gh issue view 65 --comments`), and the rules for workers in `docs/agents/README.md`.

## Owned paths
- `crates/atrium-daemon/tests/requests_notifications.rs`
- `crates/atrium-daemon/tests/sessions.rs` and `crates/atrium-daemon/tests/common/mod.rs` (added after the first round: the same early reads)
- `docs/agents/handoffs/issue65-flaky-notifications.md`

## What must hold
1. `notify_switches_gate_each_reason_and_persist_across_restart` waits, with a limit, until the expected number of notifications is there, instead of reading `rig.notes()` right after the thread's update.
2. A check that a notification is **not** posted looks only after something that comes later in the same order (for example a later notification that is expected), never after a fixed sleep.
3. Every other test in the file that reads `rig.notes()` right after an update gets the same.
4. The tests still fail if the daemon posts one too many, one too few, or one with another reason.

## Tests
The handoff has the command for a repeat run under load (the issue saw 1 to 5 failures in 1,200).

## Not here
`crates/atrium-daemon/src/**` (another person's open task).

## Never
A real provider (`claude`, `codex`, `agy`), a real credential path, a signal to a process that the test didn't start, or test data in a shell heredoc. No push, no merge, no other branch.
