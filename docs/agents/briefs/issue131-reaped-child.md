# issue131-reaped-child: A reaped child is recognised by more than its pid

Model: Claude Opus 5.6 · Reviewer: Gemini 4 Neon, read-only (Claude Sonnet when Gemini's quota is used up, D-P016)
Issue: #131 · Taken under D-P016 · Branch: `agent/opus/issue131-reaped-child`, from `dev` · Worktree: `../atrium-wt/issue131-reaped-child`

## Goal
Two tests of the check runner ask whether a child was reaped, and look only at its pid. They should not fail when another process has that pid by then. A third test, of the terminals, should leave no zombie when it fails. Read first: the issue, the rules for workers in `docs/agents/README.md`, and finding 1 of `docs/agents/reviews/issue123-two-time-limits-round3.md`, which shows how a first attempt became worse than what is there now and proposes a way.

## Owned paths
- `crates/atrium-checks/tests/m2s1_checks.rs`
- `crates/atrium-host/tests/m2s1_pty.rs`
- `docs/agents/handoffs/issue131-reaped-child.md`

## What must hold
1. `Recorder::clear` and `dropped_runtime_terminates_child_and_keeps_recovery_record` still fail for a child that lives, that is still exiting, or that is a zombie, on Linux and on macOS. No state that they catch on `dev` may be lost.
2. They don't fail because another process, of any user and in any state, has the same pid.
3. An error that says nothing about the child fails the test loudly; it is never read as "reaped".
4. `s10_a_living_member_is_never_missed_during_a_build` leaves no zombie of its shell when it fails, and its shell can't hang the cleanup. What it checks stays the same.
5. No product code changes, no fixed waits. If the pid case can't be made safe without losing something of point 1, keep what is on `dev` and say why in the handoff: that is an acceptable result.

## Tests
A small test of the helper itself: a living child, a zombie (a child that ended and that nobody waited for), a reaped one, and a recorded identity whose start time is another's with a pid that is alive. Each on both systems, without a race.

## Verification
Workers write, one verification task tests (D-123): `cargo fmt` and `cargo check --tests` on the two crates, and the new test of the helper, nothing else. Name in the handoff a small change to the code for each of points 1, 2 and 4 that makes a test fail.

## Never
A real provider, a real credential path, a signal to a process that the test didn't start, or code in a shell heredoc or script: every change goes through the edit tools. No push, no merge, no other branch.
