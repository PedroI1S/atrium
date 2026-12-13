# M2S1-04 handoff: PTY and recorded sessions in `atrium-host`

Worker: Claude Opus 5.5 · Branch `agent/opus/M2S1-04-pty` (from `dev` @ `aec228f`, with `agent/orchestrator/M2S1-host-primitives` @ `7ead5c6` merged) · Status: **done on Linux; the macOS code is type-checked but has never run**

## Done

| Requirement | Where |
|---|---|
| 1. `Pty` and `kill_recorded_session` to S10 and S13, Linux and macOS | `crates/atrium-host/src/pty.rs`; three small `pub(crate)` wrappers and a constant in `supervise.rs`'s M2 section (M1's items are unchanged) |
| 2. No fd above 2 reaches the shell | `DescriptorList` in `pty.rs`: every descriptor above 2 is marked close-on-exec in the child |
| 3. The boundary is documented | `pty.rs`, module documentation, "The boundary" |

`CancelToken`, `wait_exited`, `request_stop` and `wait_group_exited` are the orchestrator's and untouched. The terminal code doesn't use the last three: they work on a process group, and a terminal needs its whole session.

## Tests (Linux, 2026-12-13)

`cargo test -p atrium-host`: **89 passed, 0 failed, 8 ignored** (the 8 are M2S1-09's). By target: unit tests 27, `adversarial_supervise` 9, `lifecycle` 5, `m2s1_pty` 18, `m2s1_supervise` 2, `peer` 3, `supervise` 25. Clippy passes with `-D warnings`. `m2s1_pty` also passed 150 of 150 repeated runs, six at a time, and left no process.

No `M2S1-04` stub is ignored any more. Of these tests, 5 unit tests in `pty.rs`, 18 in `m2s1_pty` and 2 in `m2s1_supervise` are this task's.

| Promise | Test |
|---|---|
| S10: foreground, background and stopped jobs and a pipeline, on close | `m2s1_pty::s10_close_kills_jobs_and_pipeline`, `s10_close_hangs_up_before_killing` |
| S10: the same on natural exit | `s10_natural_exit_kills_remaining_jobs`, `s10_natural_exit_of_a_lone_shell_is_verified_at_once` |
| S10, S13: recovery after a daemon kill | `s10_kill_recorded_session_after_daemon_kill`, `s13_recorded_session_*` (2) |
| S10: a non-reading shell | `s10_non_reading_shell_doesnt_block_output`, `s10_close_of_a_shell_stuck_on_output` |
| S10: the `setsid` boundary; `Verified` only once empty | `s10_setsid_leaves_the_session_and_verified_means_empty` |
| S13: a leader that exits while children remain | `m2s1_supervise::s13_leader_exiting_with_children_is_terminated` |
| Requirement 2 | `req2_no_fd_above_2_leaks_into_the_shell` (checked to fail without the protection), `a_terminal_doesnt_leak_into_other_processes` |

S10's "a stream from a non-App role is refused" and the input queue are the daemon's (M2S1-07b).

## Not done, or not tested

- **macOS has not run.** With a throwaway toolchain in the session's scratch folder, `cargo clippy --target aarch64-apple-darwin --all-targets -- -D warnings` passes for this crate. That proves types only. Pedro must run:

  ```
  cargo clippy -p atrium-host --all-targets -- -D warnings
  cargo test -p atrium-host --lib
  cargo test -p atrium-host --test m2s1_pty
  cargo test -p atrium-host --test m2s1_supervise
  ```

  What to watch there:
  - `s10_close_of_a_shell_stuck_on_output`: from XNU's source as I remember it, not checked, a session leader's exit waits for its terminal's output to be read. `close` discards the output while it kills (`discard_output`).
  - `s10_non_reading_shell_doesnt_block_output`: kqueue on a terminal's master side.
  - `req2_…` and `s10_resize`: the descriptor list and `TIOCSCTTY`.
- `sudo` in a terminal (a member that can't be signalled) and `/proc` mounted with `hidepid`: by design both give `Unverified`; neither has a test, because they need root.
- The tests ran with bash as `/bin/sh`. dash and zsh aren't installed here.

## For M2S1-07b

- **`PtySpec.env` is the whole environment.** Nothing is inherited. Leave out `ATRIUM_*` and set `TERM`.
- `Pty::spawn` must run inside a Tokio runtime with I/O enabled (otherwise an error).
- **The reader's end of file isn't the shell's exit:** a background job keeps the terminal open. See CR-30.
- Keep draining the reader during `close`. `close` takes up to `grace` + 2 s, runs to the end even if its future is dropped, and can be called again after an `Unverified`.
- `kill_recorded_session` blocks for up to 2 s: use `spawn_blocking`.
- Dropping a `Pty` without a close kills its session in the background and reports nothing.

## Gotchas

- **`exec` in a shell makes recovery `Unverified`.** The recorded identity includes the executable, as in `kill_recorded`. A user whose profile runs `exec fish` has a shell that no longer matches after a daemon crash, so nothing is killed and the worktree is blocked. A normal `close` isn't affected. This follows the contract's rule ("`kill_recorded`'s rules"); changing it is a contract decision.
- On Linux a killed process that its parent hasn't reaped still counts as a member, as in M1's groups. In a container whose process 1 doesn't reap, a close can be `Unverified`.
- Needs Linux 5.11 (`close_range` with `CLOEXEC`); App authority already needs 6.5.

## Problem found in the shared primitives (not edited)

**`wait_group_exited` fails on Linux because of unrelated processes.** `platform_group_has_living_member` reads every process on the machine with `read_linux_stat`, and one unreadable entry fails the whole call:
1. **A process with a name that isn't UTF-8**, anywhere: `Err(InvalidData, "stream did not contain valid UTF-8")`, every time while it runs. Reproduced.
2. **A process being reaped during the read** shows `pgrp` -1, which the `u32` parser rejects. I saw 17 such entries in 15,216 scans under heavy process churn, so this would be rare and intermittent.

`pty.rs` has the same scan for sessions and handles both (`parse_member`: bytes and a signed session). M2S1-03's timeout path depends on this function.

`CancelToken`, `wait_exited` and `request_stop`: no problem found on reading.

## Change requests

- **CR-30:** the daemon can't see a terminal's shell exit or its code, nor look up the login shell from the passwd entry. Blocks part of M2S1-07b.
- **CR-31:** `portable-pty` isn't used, though contract §2 and PLAN name it. The reasons are in the request. The dependency is still in `Cargo.toml`, which is a contract file.
