# M1-45-n19-supervise-leave-group-race: fix the leave-group test races (N19)

Model: Claude Sonnet 5.5, as a Claude Code subagent on rodrigo's plan (agy and Neon usage are spent, see the 2026-11-26 session log) · Reviewer: Codex GPT-6.1 Sol `high`, read-only (D-124), or Sonnet 5.5 if Codex usage is spent
Go: needs the driver's go · Branch: `agent/sonnet/M1-45-n19-supervise-leave-group-race`, cut from `dev` · Worktree: `../atrium-wt/M1-45-n19-supervise-leave-group-race`

## The flake (N19 in `docs/agents/m1-must-fix.md`)
`crates/atrium-host/tests/supervise.rs`, `terminate_blocking_kills_a_leader_that_left_its_group`, has failed twice, once on each platform, at two different points of the same test.

**macOS (Pedro, 2026-11-25, right after the P2 merge):**
- The panic is at `supervise.rs:964`, `wait_until_left`'s `assert!(!group_exists(old_pgid))`.
- Right after the helper leader moved to its new group, `kill(-old_pgid, 0)` still found the old group.
- The suspected cause is that XNU frees the old process group after the leader's `setpgid` returns.

**Linux (rodrigo, 2026-11-26):**
- The test passed 100 of 100 quiet and 100 of 100 at load ~1.7.
- It failed 1 of 100 with the CPU oversubscribed (16 loops on 4 cores, peak load 12), at `supervise.rs:1002`:
  ```
  spawn_group: Custom { kind: Other, error: "spawned child 3467031 has pgid 3467033, expected 3467031" }
  ```
- The helper (`helper_leader_leaves_its_group`, around line 913) calls `setpgid(0, new_pgid)` as soon as it starts. Under load it does so before `spawn_group` (`src/supervise.rs:52`) has run its deliberate check that the child leads its own group (`identity.pgid == pid`), so `spawn_group` correctly refuses.

**Both are races in the test, not in production code.** `spawn_group`'s check is right: a child that isn't its own group's leader when Atrium records it must be refused.

## Goal
Make the test deterministic without weakening what it pins. The test pins that a leader which moved to another process group is still identified and killed by `terminate_blocking`, and that both groups are gone afterwards. **Don't change `src/`.** The fixes are test-side:
1. **Start the helper on a signal.** The helper waits for one byte on its stdin before calling `setpgid`. The test spawns it with `stdin(Stdio::piped())`, lets `spawn_group` return, then writes the byte. Then `spawn_group`'s check always sees the child as its own group's leader. Apply the same pattern to any other helper in this file that changes its group or exits on its own right after start. Check every caller of `leave_group_command` and every helper that calls `setpgid`/`setsid`.
2. **Wait for the old group to go, with a bound.** In `wait_until_left`, replace the single `assert!(!group_exists(old_pgid))` with a poll every 10 ms, up to 2 s, that fails with a clear message if the group still exists at the deadline. Keep the check that the helper reported a new pgid different from the old one.
3. **Leave other tests alone,** unless they share the helper.

## Tests
- The test above and every test that uses the changed helpers must still assert what they did. List each in the handoff.
- **Don't add sleeps** as synchronisation. The stdin byte and the bounded poll are the synchronisation.
- Both platforms must build. Gate anything platform-specific with `cfg`, and check `#[cfg(target_os = …)]` blocks you touch.

## Owned paths
- `crates/atrium-host/tests/supervise.rs`.
- The handoff `docs/agents/handoffs/M1-45-n19-supervise-leave-group-race.md`.

## Rules
- Follow the worker rules in `docs/agents/README.md`. Under D-123, run only `cargo fmt --all` and `cargo check -p atrium-host --tests`. No `cargo test`: the orchestrator repeats the test under load.
- Never put test data in shell heredocs. Commit in small steps. Never push, merge or switch branches.

## Definition of Done (the orchestrator's verification)
- [ ] fmt, workspace clippy, and `cargo test --workspace --no-fail-fast` clean.
- [ ] The test passes 100 of 100 on Linux with the CPU oversubscribed (16 load loops on 4 cores), and 100 of 100 quiet, with the `--exact` name confirmed to match exactly 1 test. Pedro repeats it on macOS on his shift.
- [ ] Review: approve with no findings (D-120).
