# M2S1-09-client review, round 4

Reviewer: Gemini 4 Neon via agy · Commit: `6599c6d9` · Diff: `7d759ee0..HEAD` (branch: `origin/dev...HEAD`)

**Verdict: approve.** 0 open findings.

The round-3 Low finding is cleanly resolved. `wait_for_exit` now delegates to a private `wait_for_exit_with` helper with a no-op `std::future::ready(())` hook in production, `a_wait_that_saw_the_exit_leaves_a_newer_connection_alone` holds the wait strictly between observing the exit and issuing `this.reconnect(&call)` with bounded `oneshot` channels and no sleeps or held mutexes, and the unit test helper `given_up` now enforces `0o700` on its temporary folder and asserts the `"no daemon"` failure reason so the failed-start reconnect path is actually exercised.

## Findings

None.

## Round-3 finding

1. **Closed:** `wait_for_exit` (`app/src-tauri/src/upgrade.rs:508-516`) delegates to private `wait_for_exit_with` (`app/src-tauri/src/upgrade.rs:521-553`), which awaits `saw_exit` strictly after `released(&lock)? || old.gone()` succeeds (`upgrade.rs:540-541`) and before `this.reconnect(&call)` (`upgrade.rs:542`). `a_wait_that_saw_the_exit_leaves_a_newer_connection_alone` (`app/src-tauri/src/upgrade.rs:816-844`) now runs as a regular `#[tokio::test]` using two `tokio::sync::oneshot` channels (`exit_seen`/`sees_exit` and `resume`/`resumed`), `newer_failure(&client)` (`upgrade.rs:730-743`), and bounded timeouts (`LIMIT` / 200 ms quiet check).

## Summary of the five checks

1. **Hold point and mutation proof (`target/review-copy/`):**
   - Unmodified copy at `6599c6d9`: all 9 `upgrade::tests` pass.
   - Round-3 mutant (`app/src-tauri/src/upgrade.rs:542`: replacing `this.reconnect(&call);` with unconditional `call.client.reconnect();`): `a_wait_that_saw_the_exit_leaves_a_newer_connection_alone` **fails** (`panicked at app/src-tauri/src/upgrade.rs:842:9: the newer connection was replaced`).
   - Failed-start version mutant (`crates/atrium-client/src/connection.rs:239`: replacing `request(&mut control, &shared).await` with `control.recv().await`): both `a_call_whose_refusal_has_passed_neither_waits_nor_connects` and `a_wait_that_saw_the_exit_leaves_a_newer_connection_alone` **fail** (`the newer connection was replaced`), confirming `given_up` now exercises the failed-start path rather than failing early on folder permissions.
2. **Test hygiene:** `a_wait_that_saw_the_exit_leaves_a_newer_connection_alone` and its helpers (`given_up`, `call`, `newer_failure`, `old`) contain no `sleep` calls (neither `std::thread::sleep` nor `tokio::time::sleep`), never hold `self.waiting()` or any other mutex across an `.await`, and bound every wait with `tokio::time::timeout` (`LIMIT = 10s` for `wait_for`, `sees_exit`, `failed_again`, and `waiting`; `200 ms` for the negative `states.changed()` check). In `newer_failure`, `states` is subscribed before `client.reconnect()`, so watch versioning handles both separate and coalesced `Connecting -> Failed` transitions without missing the transition or leaving `Failed` unseen.
3. **Production behaviour and scope of change:** `wait_for_exit_with` is private (`fn` on `impl Upgrade`, reachable only inside `app/src-tauri/src/upgrade.rs` and its `mod tests`). Production callers go exclusively through `wait_for_exit`, which passes `std::future::ready(())` (zero-sized, resolves immediately without yielding). Nothing else outside `mod tests`, the doc comment in `app/src-tauri/tests/m2s1_bridge.rs:727-729`, and `docs/agents/handoffs/M2S1-09-client.md` changed in `7d759ee0..HEAD`.
4. **Handoff and bridge comment accuracy:**
   - `app/src-tauri/tests/m2s1_bridge.rs:727-729` accurately states that `s16_a_newer_connection_stays_when_the_wait_ends` ends on the wait's next look at the connection, while a change after the last look (once the exit has been seen) is tested by `a_wait_that_saw_the_exit_leaves_a_newer_connection_alone` in `upgrade.rs`.
   - `docs/agents/handoffs/M2S1-09-client.md` accurately describes both wait tests (line 30), corrects the round-2 mutant count to six of finding 1's seven tests including `a_reconnect_meant_for_an_earlier_refusal_is_ignored` (line 81), accurately documents the round-3 fix and mutant audit (lines 82-86), and matches the observed `atrium-app` libtest counts (81 unit, 2 `delivery_shapes`, 33 `m2s1_bridge`, 116 total).
5. **Leftovers and owned paths:** No mutation-test leftovers in tracked files or `target/`; `target/review-copy/` was removed after testing and `git status` is clean. `7d759ee0..HEAD` touches only 3 owned files (`app/src-tauri/src/upgrade.rs`, `app/src-tauri/tests/m2s1_bridge.rs`, `docs/agents/handoffs/M2S1-09-client.md`). Across `origin/dev...HEAD`, all 26 changed paths are owned paths plus the orchestrator-committed brief and round 1–3 reviews.

## What I ran and what I only read

- **Ran in worktree:**
  - `cargo fmt --all -- --check` (passed)
  - `CARGO_TARGET_DIR=target CARGO_BUILD_JOBS=8 cargo clippy --locked --offline -p atrium-app --all-targets -- -D warnings` (passed, 0 warnings)
  - `CARGO_TARGET_DIR=target CARGO_BUILD_JOBS=8 cargo test --locked --offline -p atrium-app upgrade::tests` × 5 consecutive runs (all 5 passed: 9 passed, 0 failed, 72 filtered out in `atrium_app` lib; 0/2 in `delivery_shapes`; 0/33 in `m2s1_bridge`; 0.23 s each)
  - `git status`, `git rev-parse HEAD`, `git log --oneline -n 6`, `git diff --stat 7d759ee0..HEAD`, `git diff 7d759ee0..HEAD`, `git diff --name-status origin/dev...HEAD`
- **Ran in scratch copy (`target/review-copy/`, removed afterwards):**
  - Unmodified `upgrade::tests` -> 9 passed, 0 failed.
  - Mutant replacing `this.reconnect(&call);` with `call.client.reconnect();` at `app/src-tauri/src/upgrade.rs:542` -> 8 passed, 1 failed (`a_wait_that_saw_the_exit_leaves_a_newer_connection_alone`).
  - Mutant replacing `request(&mut control, &shared).await` with `control.recv().await` at `crates/atrium-client/src/connection.rs:239` -> 7 passed, 2 failed (`a_call_whose_refusal_has_passed_neither_waits_nor_connects`, `a_wait_that_saw_the_exit_leaves_a_newer_connection_alone`).
- **Worker policy notes:** The pre-tool hook denied `env`, `exit`, and reading a truncated command-output file outside the worktree; I ran the cargo commands directly with shell variable assignments, chained the 5 test runs with `&&`, and inspected the per-file `git diff` directly without working around any restriction.
- **Only read:** `docs/agents/reviews/M2S1-09-client-round3.md`, `docs/agents/briefs/M2S1-09-client.md`, `docs/agents/handoffs/M2S1-09-client.md`, `app/src-tauri/src/upgrade.rs` (lines 470-900), `app/src-tauri/tests/m2s1_bridge.rs` (lines 690-770), `crates/atrium-client/src/connection.rs` (lines 170-310 and 620-701), `Cargo.toml`. Everything unchanged since round 3 (`atrium-client`, `atrium-host`, `m2s1_bridge` full suite, release build, frontend TypeScript/vitest suites, and macOS `#[cfg]` arms) was not re-run in this round.
