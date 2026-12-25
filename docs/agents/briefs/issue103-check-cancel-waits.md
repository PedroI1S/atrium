# issue103-check-cancel-waits: A cancel ends a check's waits at once

Model: Claude Opus 5.6 · Reviewer: Gemini 4 Neon, read-only (Claude Sonnet when Gemini's quota is used up, D-P016)
Issue: #103 · Go: D-P016 (Pedro, 2026-12-24) · Branch: `agent/opus/issue103-check-cancel-waits`, from `dev` · Worktree: `../atrium-wt/issue103-check-cancel-waits`

## Goal
A cancel or a stop of a check run ends the three waits that the issue names. Read the issue in full, with its comments (`gh issue view 103 --json title,body,comments`), and the rules for workers in `docs/agents/README.md`.

## Owned paths
- `crates/atrium-checks/src/runner.rs`
- `crates/atrium-checks/tests/**`
- `docs/agents/handoffs/issue103-check-cancel-waits.md`

## What must hold
1. **While `ProcessRecorder::confirm` is pending**, a cancel, `shutdown`, the check's timeout or a failed `updated` ends the process at once through its group, as it does after `confirm`. The record is still settled in the right order: what recovery finds after a crash at any point stays as S13 of `docs/contracts/m2-stage1.md` says, and no record is cleared while its process may live.
2. **A cancel or `shutdown` ends the wait for a `fingerprint`**, the opening and the closing one. Dropping the future must be safe: read how the daemon and the crate's tests implement `RunSink::fingerprint`, and what §3.5 says about a dropped git call. A run whose closing fingerprint was cut short has `changed_during_run: None`.
3. **`updated(Running)`** isn't sent while the runner is paused: it looks again after the opening fingerprint, and asks `may_start` again as §3.5 says.
4. The order of `RunSink`'s calls, one run per slot (S8), and the slot being free only when nothing of the run is left, stay as they are. No process and no record is left behind.

## Tests
One test for each point, with the crate's own fakes and events instead of sleeps, that fails without its fix.

## Not here
`docs/contracts/**` (#104 has the texts), `crates/atrium-daemon/**`, `crates/atrium-host/**`.

## Never
A real provider (`claude`, `codex`, `agy`), a real credential path, a signal to a process that the test didn't start, or code or test data in a shell heredoc or script: every change goes through the edit tools. No push, no merge, no other branch.
