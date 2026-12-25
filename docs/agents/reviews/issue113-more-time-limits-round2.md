# issue113-more-time-limits review, round 2 (Neon)

## Verdict

**approve**

All five findings from [round 1](../../../docs/agents/reviews/issue113-more-time-limits-round1.md) and all three `Already on dev` items have been cleanly resolved, with no regressions introduced in `7ce75bd9..HEAD`.

## Findings

None.

## Already on dev

None remaining (all three items noted in round 1 were fixed in round 2: exact 5,120-event saturation waiting in `stop_works_while_events_go_unread` and `stop_at_the_edge_of_a_full_buffer_loses_nothing`, identity-checked grandchild cleanup in `r3_a_start_dropped_outside_a_runtime_after_the_leader_exited_kills_the_group`, and channel-drop termination of the `sampler` thread in `three_million_token_stream_appends_and_closes`).

## Checked and fine

- **Identity-bearing cleanup guards (`KillGroupOnFailure`, `KillOnFailure`, `KillGroupGuard::settle`, `kill_same`):**
  - [claude_adapter.rs](../../../crates/atrium-agents/tests/claude_adapter.rs#L273-L287) and [codex_adapter.rs](../../../crates/atrium-agents/tests/codex_adapter.rs#L259-L266): `KillGroupOnFailure` holds a `ProcessIdentity` and delegates to [kill_recorded](../../../crates/atrium-host/src/supervise.rs#L483-L520) on unwind, which verifies `(pid, pgid, start_time, executable)` before signalling, never panics, and is bounded by `GROUP_DRAIN_TIMEOUT` (2 s; on a `#[tokio::test]` `current_thread` runtime unwind it blocks at most 2 s while the leader zombie waits for `Proc::drop` during runtime teardown, then returns cleanly without leaving live processes). Session guards are dropped right after exit is observed; Claude's five grandchild tests keep an identity-verified grandchild guard (`sleep 600` still pins its PGID whenever `identify` matches), and Codex's `start_dropped_and_leader_exits_kill_process_group` no longer guards an already-reaped leader.
  - [m2s1_supervise.rs](../../../crates/atrium-host/tests/m2s1_supervise.rs#L25-L73) and [supervise.rs](../../../crates/atrium-host/tests/supervise.rs#L40-L119): all five sites from round 1 are fixed. `KillGroupGuard::settle` disarms immediately after `terminate`/`terminate_blocking` whenever the leader was reaped (even on `Err`), `KillOnFailure` / `kill_same` verify `(pid, start_time)` before signalling descendants (appropriately omitting `executable` because a forked shell child may `exec` into `sleep` after capture), `releaser`/`reaper` threads own and disarm their guards directly after `wait()`, and `terminate_blocking_soon` uses `kill_same(&leader)` on timeout.
- **Exact 5,120-event saturation count in both adapters:**
  - Verified against [claude/adapter.rs](../../../crates/atrium-agents/src/claude/adapter.rs#L955-L1085) and [codex/adapter.rs](../../../crates/atrium-agents/src/codex/adapter.rs#L1340-L1525). In both adapters, every event pushed to `pending` prior to saturation goes through `feed` (and therefore the test's `tap`), `events_tx` (capacity `EVENT_BUFFER = 1024`) is flushed with higher priority than `recv_out` (`flush_pending` + `biased; select!` in Codex; `biased; select!` with `events_tx.reserve()` ahead of `recv_out` in Claude), and reading pauses only once `pending.len() >= PENDING_LIMIT` (`4096`). Thus a correct adapter always reaches `events.len() == 1024` and `made >= 5120` in every saturation test, while `stop_under_back_pressure` in [codex_adapter.rs](../../../crates/atrium-agents/tests/codex_adapter.rs#L667-L678) exits cleanly at `deltas() == flood` for smaller edge floods (`BUFFERED - 8..=BUFFERED - 4`) and reliably catches defect (ak) for full-buffer floods.
- **Stub `claude` and `codex` in [M1-28-followups.rs](../../../crates/atrium-daemon/tests/M1-28-followups.rs#L172-L189):**
  - `stub_bin` is the daemon's initial `PATH` and stays first in `provider_path_with_shell`, so neither `claude` nor `codex` installed on the host can be executed in any test (even when the login shell fails, times out, or is skipped under `ATRIUM_NO_PATH_EXTRAS=1`), and `/usr/bin` was replaced with `other_bin` in both `fake_zsh` and `fake_fish`.
  - The stub `claude`'s `case ":$PATH:"` check catches missing login-shell merging, wrong ordering relative to `/opt/homebrew/bin` and `/usr/local/bin`, fish marker/newline regressions (j), and ignored `ATRIUM_NO_PATH_EXTRAS=1` (k) — matching or strengthening every check from `origin/dev`.
- **Linux-only code under `-D warnings`:** Re-read the round-2 edits in [M1-28-followups.rs](../../../crates/atrium-daemon/tests/M1-28-followups.rs#L462-L476) (time check before `assert_eq!(found, None)`, corrected comment) and `leader_exited` in [supervise.rs](../../../crates/atrium-host/tests/supervise.rs#L834-L961) (`kill_same` import, `mut group`/`mut child` moves into `reaper`, types and lints), plus unchanged Linux code in [protected_service_files.rs](../../../crates/atrium-daemon/tests/protected_service_files.rs). No type, borrow, `cfg`, or clippy issues found.
- **Scope, defects (a)–(aq), and docs:** `git diff --name-only origin/dev...HEAD` touches only the 10 owned test files, brief, handoff, and round-1 review; zero product code modified; all defects (a)–(aq) are caught; numbers and descriptions in [issue113-more-time-limits.md](../../../docs/agents/handoffs/issue113-more-time-limits.md) match the code.
