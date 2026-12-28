# issue120-close-during-build: On macOS, a terminal's close is verified also during a build

Model: Claude Opus 5.6 · Reviewer: Gemini 4 Neon, read-only (Claude Sonnet when Gemini's quota is used up, D-P016)
Issue: #120 · Go: D-P016 (Pedro, 2026-12-24) · Branch: `agent/opus/issue120-close-during-build`, from `dev` · Worktree: `../atrium-wt/issue120-close-during-build`

## Goal
`Pty::close` and `kill_recorded_session` answer `Verified` on macOS while other processes start and exit all the time, without weakening what `Verified` means. Read the issue (`gh issue view 120 --json title,body,comments`), the rules for workers in `docs/agents/README.md`, S10 and S13 in `docs/contracts/m2-stage1.md`, and M2S1-04's handoff and reviews (`docs/agents/{handoffs,reviews}/M2S1-04*`), which explain how the present proof came about and which earlier ones were wrong.

## Owned paths
- `crates/atrium-host/src/pty.rs`
- `crates/atrium-host/tests/m2s1_pty.rs`
- `docs/agents/handoffs/issue120-close-during-build.md`

## What must hold
1. **`Verified` stays a proof.** It is never answered while a member of the session may be left, beyond the one limit that CR-35 states (a `fork` that outlasts every look while another thread calls `setsid` or exits). The handoff has the argument in full: which system facts it rests on, for every kind of process in a list (alive in another session, leader of another session, a zombie, exiting, gone, refused, another user's, a pid that was reused between the list and the look, the kernel, launchd), each with its source or a measurement. What you can't show counts as not known, and needs another list as now.
2. **The issue's "possible way" is only an idea: check it before you build on it.** Among others: every way a process can get another session on macOS (`setsid`, `posix_spawn` with `POSIX_SPAWN_SETSID`, `login`, launchd), what `getsid` and the kernel say for a session leader's children after the leader has gone, for zombies, and for a process in the middle of `fork`, `exec` or exit; and a look that isn't atomic (the session and the unique id are read by separate calls). XNU's source is public; name the version you read.
3. **During constant starts the answer comes in time:** with 8 threads that start short-lived processes without a pause, and with 850 processes on the machine, a close is `Verified` within `grace` + `GROUP_DRAIN_TIMEOUT`, not only most of the time. If something can't be proven quickly for a process that has already gone, say how likely it is to need another round, and why that is enough.
4. **Nobody outside the session is ever signalled**, and no public signature, timeout or answer for Linux changes.
5. A close when nothing else happens doesn't get slower.
6. The doc comments (`look_at_all`, `Seen`, `close`) say what the code does and what it still can't prove.

## Tests
- `look_at_all`'s unit tests with the fake `Processes`: each new rule, and for each the case it must not accept (a member that left with `setsid` after it started a child, a member that exited after it started one, a leader seen only after the list, a reused pid). Each fails without its rule; say in the handoff which change to the code shows it.
- `s10_close_is_verified_during_a_build` stays as strict as it is. Add a test that a member that is alive during the same constant starts is never missed.
- You may run `m2s1_pty` and `pty.rs`'s unit tests yourself, since only runs can show this: with `env CARGO_TARGET_DIR=/Users/pedro/.t-120`, `-j 4`, and no more than a minute at a time. Give the numbers before and after.

## Not here
`crates/atrium-host/src/supervise.rs` (#69 and #101), `peer.rs`, the contracts. If one of their texts is wrong, write it in the handoff.

## Never
A real provider (`claude`, `codex`, `agy`), a real credential path, a signal to a process that your test didn't start, or code or test data in a shell heredoc or script: every change goes through the edit tools, scratch programs included. No push, no merge, no other branch.
