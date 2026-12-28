# M2S1-09-client review, round 3

Reviewer: Gemini 4 Neon via agy · Commit: `76bda39f` · Diff: `origin/dev...HEAD` (rework: `7b6b78b3..HEAD`)

**Verdict: request changes.** 1 Low finding.

The production fix for both round-2 findings is sound: `ConnectionVersion` + `Client::reconnect_from` + `connection::request` close every stale-replacement race across `Next::Reconnect`, `stop()` (`Ok` and `Err`), pre-spawn, loop iterations, and the window between the last check and the reconnect request; no round-1 finding-2 scenario regressed; the full S16 check still runs from the beginning on whatever connects next; and the release build of `m2s1_bridge` compiles cleanly and passes. The only open issue is that the new unit test meant to guard the post-exit wait reconnect (`a_wait_that_saw_the_exit_leaves_a_newer_connection_alone`) blocks before `released(&lock)` and never exercises `this.reconnect(&call)`.

## Findings

### 1. Low: `a_wait_that_saw_the_exit_leaves_a_newer_connection_alone` never reaches the post-exit reconnect and relies on an idle-machine sleep
**Where:** `app/src-tauri/src/upgrade.rs:784-820` (and `app/src-tauri/src/upgrade.rs:523-529`, `app/src-tauri/tests/m2s1_bridge.rs:727-728`, `docs/agents/handoffs/M2S1-09-client.md:30` and `80`)

- **Concrete failing scenario:**
  1. In `wait_for_exit` (`app/src-tauri/src/upgrade.rs:522-529`), every loop iteration calls `this.superseded(&call)` at line 523 — which locks `self.waiting()` (`upgrade.rs:490`) — **before** calling `released(&lock)? || old.gone()` at line 526 and `this.reconnect(&call)` at line 527 (which also locks `self.waiting()`).
  2. In `a_wait_that_saw_the_exit_leaves_a_newer_connection_alone`, line 800 acquires `let _hold = upgrade.waiting();` **before** line 801 unlocks `held` (`held.as_file().unlock()`), then calls `std::thread::sleep(POLL * 8)` at line 802 while holding that `std::sync::Mutex` on a Tokio worker thread.
  3. Because `held` is locked until after `_hold` is held, the wait task cannot have passed `released(&lock)` before `_hold` was taken. When the wait task starts or wakes from `sleep(POLL)`, it blocks on `_hold` inside `this.superseded(&call)` at line 523. Once `client.reconnect()` moves the connection to `Failed` and `_hold` drops, `this.superseded(&call)` immediately sees `call.client.connection_now().1 != call.refusal` and returns `Ok(())` at line 524 — never calling `released(&lock)` after unlock and never reaching `this.reconnect(&call)` at line 527.
  4. **Proven in `target/review-copy/`:** mutating `app/src-tauri/src/upgrade.rs:527` from `this.reconnect(&call);` to `if this.waiting().turn == call.turn { call.client.reconnect(); }` (dropping `reconnect_from` on the wait path, re-introducing round-2 Finding 1 Path C) leaves all 9 `upgrade::tests` and all 4 `s16_a_newer_connection_stays_*` bridge tests passing. Even replacing line 527 with `panic!("wait_for_exit reached reconnect!")` and reverting `connection.rs::request()` to ignore `ConnectionVersion` still lets `a_wait_that_saw_the_exit_leaves_a_newer_connection_alone` pass. (The test failed against the round-2 code only because the round-2 loop had no `this.superseded(&call)` call at line 523.)
  5. Additionally, `std::thread::sleep(POLL * 8)` at line 802 is an idle-machine timing assumption while holding a mutex.
- **Contract / rule broken:** Task brief `docs/agents/briefs/M2S1-09-client.md` Rules ("a test that would pass without the code it is about (put the defect back once and see it fail)"), S16's refusal boundary as tested regression coverage for the post-exit wait race ("On failure: no command is sent, `Incompatible` is not acted on (nothing is killed)"), and handoff/comment accuracy (`docs/agents/handoffs/M2S1-09-client.md:30` and `app/src-tauri/tests/m2s1_bridge.rs:727-728` state that this test exercises the moment after the wait sees the exit and before it asks to connect; line 80 of the handoff also counts "five of finding 1's tests fail" without counting `a_reconnect_meant_for_an_earlier_refusal_is_ignored`, which also fails).
- **Suggested fix:**
  - Split `wait_for_exit` into `wait_for_exit` (delegating with `|| async {}`) and a private `wait_for_exit_with` helper that awaits a hook strictly **after** `released(&lock)? || old.gone()` returns `true` and **before** `this.reconnect(&call)` runs.
  - Rewrite `a_wait_that_saw_the_exit_leaves_a_newer_connection_alone` as a regular `#[tokio::test]` using two `oneshot` channels (`saw_exit` / `resume`): unlock `held`, await `saw_exit`, run `client.reconnect()` to `Failed`, send `resume`, join `waiting`, and assert `states.changed()` stays quiet (removing `multi_thread` and `std::thread::sleep(POLL * 8)`). Verified in `target/review-copy/`: passes on `76bda39f` and fails immediately on the `call.client.reconnect()` mutant at `upgrade.rs:527`.
  - Update the round-2 mutants count in `docs/agents/handoffs/M2S1-09-client.md:80` so it includes `a_reconnect_meant_for_an_earlier_refusal_is_ignored`.

---

## Round-2 findings

1. **Closed in production code (test gap in Finding 1 above):** `State::set_connection` (`crates/atrium-client/src/state.rs:507-516`) bumps `connection_changes` on every state transition; `Client::reconnect_from` + `connection::request` (`crates/atrium-client/src/connection.rs:53-64`, used at all six `control` receive sites: lines 176, 210, 239, 250, 262, 478) serialize version checking on the single connection task; and `Upgrade` checks `superseded(&call)` after `stop().await` (`app/src-tauri/src/upgrade.rs:405-407`), at the top of `wait_for_exit` (`523-525`), and on timeout (`426`). Reran the round-2 reproducer (`slow-replace-ok` and `slow-replace-leaves` against an unverified peer) in `target/review-copy/` — both now pass. Only the unit test for the post-exit wait race needs fixing (Finding 1).
2. **Closed:** `daemon_override_fixture` and `atrium_daemon_is_refused_up_front_when_the_check_is_active` (`app/src-tauri/tests/m2s1_bridge.rs:772`, `804`) are now gated with `#[cfg(debug_assertions)]`, matching `app/src-tauri/src/bridge.rs:375,385,826` and `crates/atrium-host/tests/lifecycle.rs:331`. No other test in the three crates depends on `debug_assertions` without a guard. Verified with `--release`: `m2s1_bridge` compiles with 0 warnings and lists 31 tests (the two `ATRIUM_DAEMON` tests omitted), and the new `s16_a_newer_connection_stays_*` tests pass in release mode.

---

## Summary of the six checks

1. **Finding 1 (stale replacement):**
   - **Early `Next::Reconnect` (`upgrade.rs:384-386`):** calls `self.reconnect(&call)` -> `reconnect_from(call.refusal)`. Because `control` is FIFO and `connection::run` synchronously increments `connection_changes` when transitioning `Incompatible` -> `Connecting { attempt: 1 }` before reading `control` again, any concurrent `reconnect()` or `shutdown()` ahead of it causes `request()` to discard `Control::Reconnect(Some(call.refusal))`.
   - **`stop()` with `Ok` and `Err` (`upgrade.rs:404-417`):** `if self.superseded(&call) { return Ok(()); }` runs before branching on `stopped`, preventing both stale reconnects and stale errors when superseded during `stop().await`. On `Err` -> `Next::Reconnect`, `self.reconnect(&call)` still goes through `reconnect_from(call.refusal)`. (If a concurrent `reconnect()` lands in the non-`.await` microsecond window between line 405 and line 415 on `Err` + non-`Reconnect`, line 415 can return `Err(error)` without reconnecting or starting a daemon; benign.)
   - **Before `wait_for_exit` spawns (`upgrade.rs:515-518`):** checks `wait.turn != call.turn` under `self.waiting()`. It does not check `call.refusal` before spawning, so a connection change between lines 405 and 419 (or before line 396) still spawns the task, which does no harm because line 523 immediately checks `this.superseded(&call)` and returns `Ok(())` before touching the lock or calling `reconnect`.
   - **Each pass of the loop (`upgrade.rs:522-536`):** checks `this.superseded(&call)` at the top of every pass; removing `connection.changed()` in `fc1f1b4a` means cancellation from `reconnect()`/`shutdown()` finishes on the next wakeup (≤ 25 ms before `limit`, ≤ 250 ms after `limit`), while `cancel()`/`Bridge::drop`/second `replace` still aborts immediately.
   - **Change between last check and request (`upgrade.rs:523-527`, `497-502`, `connection.rs:53-64`):** closed completely by `Client::reconnect_from(call.refusal)` checked inside `connection::run`'s `request()`.
2. **Round-1 finding-2 regressions:** none found. Dead daemon (`s16_replacing_a_daemon_that_has_exited_connects_again`, `s16_a_daemon_that_exits_while_being_asked_is_gone`), > 45 s turn (`s16_a_long_turn_outlasts_the_call_and_the_app_still_connects`), macOS protocol 2 quit (`Next::Quit` + `wait_for_exit`, read only), second `replace` (`s16_a_newer_replacement_ends_the_call_before_it`), and app closing (`s16_the_wait_for_an_old_daemon_is_cancelled`) all behave as designed. Users cannot get stuck, no wait outlives its turn, and superseded calls return `Ok(())` (except the harmless non-`.await` window noted above).
3. **Full S16 check on reconnect:** unchanged and intact (`connection.rs:274-335`, `peer.rs:880-996`, `s16_whoever_answers_after_a_dead_daemon_is_checked_from_the_beginning`).
4. **Tests:**
   - Against the round-2 logic (`7b6b78b3`) in `target/review-copy/`: `a_reconnect_meant_for_an_earlier_refusal_is_ignored`, `a_call_whose_refusal_has_passed_neither_waits_nor_connects`, `a_wait_that_saw_the_exit_leaves_a_newer_connection_alone`, and `s16_a_newer_connection_stays_when_the_old_daemon_{answers,leaves,declines}` all fail; `s16_a_newer_connection_stays_when_the_wait_ends` passes against the old `select!` (as documented) and guards the new loop's `superseded` check.
   - Against `76bda39f`: `a_wait_that_saw_the_exit_leaves_a_newer_connection_alone` has the defect in Finding 1. All other new tests have bounded waits, no idle-machine dependencies, and clean up their tasks, child processes, and temp dirs. `old_daemon_fixture`'s `release(lock)` now removes `daemon.sock` before dropping the lock, matching `InstanceLock::drop` (`crates/atrium-host/tests/lifecycle.rs:190`).
5. **Finding 2 (`ATRIUM_DAEMON` in release):** closed (details above).
6. **Leftovers, scope, and handoff:** no mutation-test leftovers (`!cfg!(target_os = "macos") && peer.pid.is_none()` intact at `connection.rs:279`); all 25 changed files vs `origin/dev` are owned paths (plus orchestrator brief and round-1/2 reviews), with no edits to `Cargo.toml`, `Cargo.lock`, or frozen declarations. Test counts in the handoff match (`atrium-app`: 81 unit, 2 shapes, 33 bridge / 31 release; `atrium-client`: 31 unit, 17 client, 12 socket; `atrium-host`: 33 unit). Handoff inaccuracies are covered under Finding 1.

---

## What I ran and what I only read

- **Ran in worktree (`cargo test --locked --offline`):**
  - `atrium-client --test m2s1_client a_reconnect_meant_for_an_earlier_refusal_is_ignored` (passed)
  - `atrium-app --lib upgrade::tests` (9 passed, including `a_call_whose_refusal_has_passed_neither_waits_nor_connects` and `a_wait_that_saw_the_exit_leaves_a_newer_connection_alone`)
  - `atrium-app --test m2s1_bridge s16_a_newer_connection_stays` (4 passed)
  - `atrium-app --test m2s1_bridge` single tests: `s16_replacing_a_daemon_that_has_exited_connects_again`, `s16_a_long_turn_outlasts_the_call_and_the_app_still_connects`, `s16_the_wait_for_an_old_daemon_is_cancelled`, `s16_a_newer_replacement_ends_the_call_before_it`, `s16_a_daemon_that_exits_while_being_asked_is_gone`, `s16_whoever_answers_after_a_dead_daemon_is_checked_from_the_beginning` (all passed)
  - `atrium-app --release --test m2s1_bridge -- --list` (31 tests, 0 warnings), `atrium_daemon` filter (0 tests), and `s16_a_newer_connection_stays` (4 passed)
  - `-- --list` counts on `atrium-client --lib` (31), `atrium-client --test socket` (12), `atrium-host --lib` (33)
- **Ran in scratch copy (`target/review-copy/`, removed afterwards):**
  - Round-2 reproducer `review_probe_old_replace_acts_on_newer_failed_connection` (`slow-replace-ok` and `slow-replace-leaves` with a real unverified peer on `daemon.sock`) against unmodified `76bda39f` -> **passed** for both.
  - Mutant replacing `this.reconnect(&call)` at `app/src-tauri/src/upgrade.rs:527` with unconditional `call.client.reconnect()` (and separately `panic!()` + reverting `connection.rs::request()` to `control.recv()`) -> `a_wait_that_saw_the_exit_leaves_a_newer_connection_alone` (and all 9 `upgrade::tests` + 4 `s16_a_newer_connection_stays_*`) **passed** (proving Finding 1); `a_reconnect_meant_for_an_earlier_refusal_is_ignored` and `a_call_whose_refusal_has_passed_neither_waits_nor_connects` **failed**.
  - Restored round-2 logic (`no superseded after stop()`, old `wait_for_exit` loop, old `request()`) -> `a_wait_that_saw_the_exit_leaves_a_newer_connection_alone` and `s16_a_newer_connection_stays_when_the_old_daemon_{answers,leaves,declines}` **failed**; `s16_a_newer_connection_stays_when_the_wait_ends` **passed**.
  - Suggested `wait_for_exit_with` fix for Finding 1 -> **passed** on `76bda39f` and **failed** immediately on the `call.client.reconnect()` mutant at line 527.
- **Worker policy notes:** `git archive` and `nl` (plus shell regex/quoted `grep`/`pgrep` invocations) were denied by the pre-tool hook; I used `cp`, plain `grep`, and `read_file` without working around any policy restriction.
- **Only read:** the rest of `origin/dev...HEAD` (unchanged since round 2: `peer.rs`, `m2s1_daemon_peer.rs`, `bridge.rs`, `lib.rs`, `streams.rs`, `socket.rs`, `delivery_shapes.rs`, `support/mod.rs`), frontend TypeScript files and vitest suites (unchanged since `f3231604`), and all `#[cfg(target_os = "macos")]` arms (no Mac build available here).

## Already on `dev` (not caused by this task)

- `app/src/ui/ConnectionBanner.tsx:48-50` (not owned by M2S1-09) renders the `"Restart it"` upgrade banner with no `"Try again"` button for every `ConnectionState::Incompatible`, including same-protocol refusals such as `"too many clients"` or `"unverified client"`. Because S16 refuses to replace a live daemon of the current protocol version, clicking `"Restart it"` on `"too many clients"` reports `"Atrium couldn't verify its daemon (…)"` until the banner distinguishes version mismatches from other `Incompatible` reasons.

The worktree is clean at `76bda39f` and `target/review-copy/` has been removed.
