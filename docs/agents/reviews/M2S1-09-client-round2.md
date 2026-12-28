# M2S1-09-client review, round 2

Reviewer: Gemini 4 Neon via agy · Commit: `f3231604` · Diff: `origin/dev...HEAD` (rework: `d76ca25e..HEAD`)

**Verdict: request changes.** 1 Medium and 1 Low finding.

The S16 security boundary on Linux is sound: no path skips verification, the `e388dde9` `if false` leftover is restored and now covered by a test, no wrong process can be signalled, and every daemon after a replacement/timeout/cancellation passes the full S16 check from scratch. All eleven round-1 findings are closed; the two remaining findings are a race introduced in the new replacement wait (`upgrade.rs`) that lets a stale replacement act on a newer connection, and a missing `#[cfg(debug_assertions)]` guard on the new `ATRIUM_DAEMON` integration test.

## Findings

### 1. Medium: a stale replacement or wait can call `reconnect()` on a newer connection
**Where:** `app/src-tauri/src/upgrade.rs:369-372`, `390-399`, `473-478`, and `496-518`

- **Concrete failing scenario:**
  1. The app connects to an older protocol 4 daemon and settles in `ConnectionState::Incompatible`.
  2. `Bridge::replace(StopMode::WhenIdle)` starts (`turn = 1`), records `connection` at `Incompatible` via `borrow_and_update()`, and awaits `self.stop(&old, mode).await` (an async Unix-socket `Hello { replace }` round-trip, up to 5 s per I/O step).
  3. While `stop()` is awaiting, `client.reconnect()` is called (for example via `bridge_reconnect`, which any window can invoke, or via `Bridge::client().reconnect()`). Because `client.reconnect()` does not increment `Upgrade::wait.turn`, `turn` remains `1`. The newer connection connects to an unverified peer on the socket, refuses it, and settles in `ConnectionState::Failed { "Atrium couldn't verify its daemon (…)" }` (so `connection.has_changed()` is now `Ok(true)`).
  4. The older daemon then finishes answering `Hello { replace }` (or closes the connection after releasing its lock), drops `daemon.lock`, and exits:
     - **Path A (`stop()` returns `Ok(())`):** `wait_for_exit` spawns a task whose loop checks `released(&lock)? || old.gone()` at line 502 **before** ever checking `connection.has_changed()` or polling `connection.changed()`. It immediately calls `this.reconnect(turn, &client)`.
     - **Path B (`stop()` returns `Err(_)` because the old daemon exited mid-request):** line 392 re-runs `self.next(&old)`, sees `Next::Reconnect`, and calls `self.reconnect(turn, client)` at line 394 without checking `connection.has_changed()`.
     - **Path C (later poll iteration in `wait_for_exit`):** if the connection changes while `released(&lock)` or `old.gone()` executes after a sleep wakeup, line 503 still calls `this.reconnect(turn, &client)`.
  5. **Proven in a scratch copy (`target/review-copy/`):** in both `slow-replace-ok` (Path A) and `slow-replace-leaves` (Path B), the stale replacement sends `Control::Reconnect` to the newer connection, overwriting its `ConnectionState::Failed` refusal and triggering `start_daemon` (`old.starts()` jumped from `0` to `1` and `b.connection()` left `Failed`).
- **Contract / invariant broken:** S16's refusal boundary ("On failure: no command is sent, `Incompatible` is not acted on (nothing is killed), and the window says 'Atrium couldn't verify its daemon (`<path>`)'", together with `ConnectionState::Failed` / `Incompatible` not retrying until explicitly asked), and the invariant stated in `upgrade.rs:482-484` and the handoff that any change of the connection ends the wait.
- **Suggested fix:**
  - Pass `&watch::Receiver<ConnectionState>` to `Upgrade::reconnect` and check `wait.turn == turn && !connection.has_changed().unwrap_or(true)` before calling `client.reconnect()`.
  - After `self.stop(&old, mode).await`, return `Ok(())` immediately if `self.waiting().turn != turn || connection.has_changed().unwrap_or(true)` (this also stops a superseded call from returning a stale `Err` after a newer `replace` started).
  - Check `connection.has_changed().unwrap_or(true)` before spawning `wait_for_exit` and at the top of `wait_for_exit`'s loop before `released(&lock)? || old.gone()`.
  - Add a bridge regression test covering a reconnect during `stop().await` for both `Ok` and `Err` outcomes. (Verified in `target/review-copy/`: this fix makes both `slow-replace-ok` and `slow-replace-leaves` pass.)

### 2. Low: `ATRIUM_DAEMON` integration test fails under `--release` (`not(debug_assertions)`)
**Where:** `app/src-tauri/tests/m2s1_bridge.rs:674-725`

- **Concrete failing scenario:** run `cargo test --release -p atrium-app --test m2s1_bridge atrium_daemon_is_refused_up_front_when_the_check_is_active`. Because `ATRIUM_DAEMON` in `app/src-tauri/src/bridge.rs:375` is `#[cfg(debug_assertions)]`, a release build ignores `ATRIUM_DAEMON`, resolves `sibling` next to the test binary (`target/release/deps/atriumd`, which does not exist), and returns `ErrorKind::NotFound`. `daemon_override_fixture` then panics on `assert_eq!(error.kind(), ErrorKind::InvalidInput)` on Linux (and on `started.unwrap()` on macOS).
- **Contract / invariant broken:** inconsistent with the rest of the workspace (`app/src-tauri/src/bridge.rs:826` and `crates/atrium-host/tests/lifecycle.rs:331`), which gate debug-only environment override tests with `#[cfg(debug_assertions)]` so release test builds stay green.
- **Suggested fix:** guard `daemon_override_fixture` and `atrium_daemon_is_refused_up_front_when_the_check_is_active` with `#[cfg(debug_assertions)]` (or assert the release ignore-override behavior under `#[cfg(not(debug_assertions))]`).

---

## Round-1 findings

1. **Closed:** `crates/atrium-client/src/state.rs:766-778` keeps the connection on `CommandResult::Err` (leaving `workspace_subscribed = false` and retrying on reconnect) and fails only on a non-`{}` `Ok`. `workspace_refusal_preserves_inbox_and_threads_and_retries_on_reconnect` and `malformed_workspace_success_fails_the_connection` in `m2s1_client.rs:403-475` would fail without each half of the fix.
2. **Closed** (for all round-1 dead-daemon, long-turn, and macOS-quit scenarios; see new **Finding 1** for a wait-cancellation race in the rework): `next()` in `upgrade.rs:146-177` returns `Next::Reconnect` when `gone` or `Lock::Free`, `wait_for_exit` keeps polling past 45 s and on macOS protocol 2 when the lock is held, and `what_replacing_does_in_every_state` + `s16_replacing_a_daemon_that_has_exited_connects_again` + `s16_a_long_turn_outlasts_the_call_and_the_app_still_connects` + `s16_interim_macos_sends_nothing_to_protocol_2` would fail without the fix.
3. **Closed:** `Inputs` in `crates/atrium-client/src/streams.rs:165-242` buffers bytes per stream sharing `TERMINAL_INPUT_QUEUE_BYTES` (256 KiB) per terminal, splits into `STREAM_FRAME_BYTES` (64 KiB) frames in order with round-robin fairness, and returns `CommandError::InputFull { unaccepted }` / `CommandFailure::Rejected { code: Busy, unaccepted: Some(_) }`. `terminal_paste_is_split_in_order_and_reports_the_exact_unaccepted_tail` and `bridge_reports_the_unaccepted_input_suffix` fail without byte accounting, splitting, fairness, or exact tail counts.
4. **Closed:** `check_socket` and `inspect_daemon` in `crates/atrium-host/src/peer.rs:880-996` are unit-tested by `socket_pin_outlives_the_pid_and_rejects_a_valid_substitute`; verified by mutation in `target/review-copy/` that both H1 (dropping `verify_pidfd_alive`) and H2 (replacing `SO_PEERPIDFD` with `pidfd_open(pid)`) now fail the test.
5. **Closed:** `s16_an_unverified_daemon_gets_no_hello_from_the_app`, `s16_linux_requires_a_pid_even_when_the_checker_returns_ok`, `a_failed_check_is_an_error_and_its_reason_is_logged`, and `without_an_install_no_daemon_gets_a_hello` cover A10, A17, A10+A17, and A18; verified by mutation in `target/review-copy/` that both A10+A17 and A17 alone fail.
6. **Closed:** `State::issue` tags `DetachStream` with `Drain::Stream` and `CloseTerminal` with `Drain::Terminal` (`state.rs:897-904`), drained in `connection.rs:495-505` under one 5 s `IO_TIMEOUT` without letting other streams delay them; `detach_drains_only_its_own_accepted_input` and `close_terminal_follows_accepted_input` fail without the drain.
7. **Closed:** A5 (`s16_a_live_daemon_without_its_lock_is_never_stopped`, covering both protocol 2 and 4), A3 (`another_verified_daemon_is_not_the_one_to_replace`), A12 (`webview_must_ack_to_release_its_output_budget`), and A13 (`stream_limit_counts_open_and_pending_attachments`) each exercise the guarded code path and fail if that check is removed.
8. **Closed:** `app/src/daemon/reduce.test.ts:169-221` and `app/src/daemon/client.test.ts:230-247` directly assert every behavior of T1–T7 (check-run limit, `workspace_removed` tree/terminal cleanup, exact ack counts, early-frame ack batching, `detach()`, per-worktree git-op limits, and `block_removed`).
9. **Closed** (except for the `--release` test guard in **Finding 2**): `chosen_daemon` in `bridge.rs:385-406` refuses `ATRIUM_DAEMON` with `InvalidInput` unless it canonicalizes to the sibling `atriumd`, and `is_transient_start_error` in `connection.rs:82-92` ensures a stale socket file does not mask that error; covered by `a_chosen_daemon_must_be_the_one_the_check_accepts`, `atrium_daemon_is_refused_up_front_when_the_check_is_active`, and `a_hook_that_refuses_to_start_fails_the_connection_despite_a_stale_socket`.
10. **Closed:** `unsafe_file` (`peer.rs:843-851`), `refuse` (`upgrade.rs:233-239`), and `refused` (`connection.rs:126-132`) log step, path, and reason (including uid/mode, never lock-file contents) while preserving S16's exact window text; tested by `a_failed_check_is_an_error_and_its_reason_is_logged`, `a_lock_file_that_is_missing_unreadable_or_a_link_is_refused`, and `another_verified_daemon_is_not_the_one_to_replace`.
11. **Closed** (note: once **Finding 1** is fixed, the handoff's statement that any change of the connection ends the wait will also hold unconditionally): the handoff now documents the round-1 findings, `ATRIUM_DAEMON`, the `stop_old_daemon` removal, `s16_peer_exiting_before_inspection_is_refused`'s limitation, `InputFailure`, and exact test counts (verified: 79/29/16/33/25 match).

---

## Summary of the eight checks

1. **Round-1 findings:** all 11 closed (details above).
2. **Replacing the daemon (`upgrade.rs`, `bridge.rs`):**
   - Every cell in the handoff's state table matches `next()` and `stop()` for Linux (dev/stable, protocol 2 and ≥ 3) and macOS interim (protocol 2 and ≥ 3); lock is read before `old.gone()` is queried.
   - **Wrong process signalled:** impossible. Signals exist only on Linux protocol 2 dev installs via `VerifiedDaemon::signal` (`pidfd_send_signal` on the `SO_PEERPIDFD` pin); protocol ≥ 3 uses `Hello { replace }` on a fresh connection bound to `original.identity` + `original.signal(0)`; macOS never signals.
   - **Full S16 check after replacement/timeout/cancellation:** preserved; `reconnect()` always enters `connection::connect(..., replace = None)` which runs pre-`Hello` check, `daemon_pid` check, and post-greeting check before any session starts.
   - **Waits:** at most one wait runs at a time (`self.wait` mutex + `cancel()`), `Bridge::drop` cancels it and `Client::shutdown` ends it, **but** an in-flight `replace` / newly spawned `wait_for_exit` can still call `client.reconnect()` on a newer connection after `connection` changed (**Finding 1**).
   - **User stuck:** resolved for dead daemon, > 45 s turns (`WhenIdle` returns `Ok` while polling, `Now`/`turns=0` returns `Err` with buttons restored while still polling), and macOS protocol 2 quit (auto-reconnects when lock held, reconnects on next click when lock wasn't held).
3. **S16 on Linux & leftovers:**
   - Order is uid → `SO_PEERPIDFD` → `open("/proc/<pid>/exe", O_PATH)` + `fstat` (owner/mode) → `/proc/self/fd` path & `identify(pid)` → install shape + `O_NOFOLLOW | O_DIRECTORY` folder checks → deleted/disk-inode checks → `/proc/<pid>/exe` re-check → `pidfd_send_signal(0)`, plus lock corroboration, `daemon_pid` match, and second check after greeting.
   - Confirmed `if !cfg!(target_os = "macos") && peer.pid.is_none()` is restored in `connection.rs:279`. Found no other mutation leftover, dead branch, or weakened/renamed stub across `origin/dev...HEAD` (all 11 host stubs, 5 client stubs, and 12 bridge stubs keep their exact names and are un-ignored on Linux).
4. **Terminal input:** 256 KiB per terminal shared across attachments in one `VecDeque<u8>` per stream (up to `MAX_STREAMS_PER_CONNECTION` active buffers), split into ≤ 64 KiB frames in order, round-robin between streams, 4:1 control-to-stream fairness in `write_loop`, exact `unaccepted` tail count, and `Drain::Stream` / `Drain::Terminal` before `DetachStream` / `CloseTerminal` within one 5 s `IO_TIMEOUT` without being delayed by other streams.
5. **Workspace subscription:** refused `SubscribeWorkspaces` keeps the connection and leaves `workspacesSynced: false`; a malformed `Ok` (anything other than `{}`) fails the connection; a synced empty snapshot delivers `WorkspacesSynced` (`workspacesSynced: true`), so the frontend distinguishes "not synced" from "none".
6. **Frontend:** all command names (`bridge_open_stream`, `bridge_stream_input`, `bridge_stream_ack`, `bridge_detach_stream`, `daemon_check_active`, `daemon_command`, `replace_daemon`), argument names, binary raw IPC + `x-atrium-stream` header, `Channel` frames (`ArrayBuffer`, `stream_input_dropped`, `stream_closed`), workspace deliveries, and `CommandFailure` / `InputFailure` shapes match Rust.
7. **Tests & concurrency:** no lock held across `.await`, no unbounded waits, no leaked background tasks, and no idle-machine timing assumptions in the new tests. Only gap is missing `#[cfg(debug_assertions)]` on the `ATRIUM_DAEMON` integration test (**Finding 2**).
8. **Scope & handoff:** only owned paths (plus orchestrator brief and round-1 review) changed; no `Cargo.toml`, `Cargo.lock`, or frozen-declaration edits; no contract deviations. Handoff counts and statements are accurate except for the wait-cancellation edge case in **Finding 1**.

---

## What I ran and what I only read

- **Ran in worktree (`--locked --offline`, `CARGO_TARGET_DIR=target`):**
  - `atrium-host --lib socket_pin_outlives_the_pid_and_rejects_a_valid_substitute` (passed)
  - `atrium-client --test m2s1_client s16_linux_requires_a_pid_even_when_the_checker_returns_ok` (passed)
  - `atrium-app --lib a_turn_that_has_passed_neither_waits_nor_connects` (passed)
- **Ran in scratch copy (`target/review-copy/`, removed afterwards):**
  - End-to-end reproducer `review_probe_old_replace_acts_on_newer_failed_connection` against unmodified `upgrade.rs` -> **failed** for both `slow-replace-ok` and `slow-replace-leaves` (proving **Finding 1**); then **passed** for both with the suggested fix applied in the copy.
  - Mutants **H1** (removed `verify_pidfd_alive`), **H2** (`pidfd_open(pid)` replacing `SO_PEERPIDFD`), **A10+A17** (dev fallback + disabled missing-pid guard), and **A17 alone** (`if false` in `connection.rs`) -> all **killed**.
- **Only read:** the rest of the test suites (already run green by the orchestrator), `app/src/daemon/{client,reduce}.ts` and their vitest files (T1–T7 verified by inspection), `app/src/ui/ConnectionBanner.tsx`, all `#[cfg(target_os = "macos")]` arms (no Mac build available here), and `--release` execution of `m2s1_bridge` (**Finding 2** verified by inspection against `bridge.rs:375`).

## Already on `dev` (not caused by this task)

- `app/src/ui/ConnectionBanner.tsx:48-50` (not owned by M2S1-09) renders the `"Restart it"` upgrade banner with no `"Try again"` button for every `ConnectionState::Incompatible`, including same-protocol refusals such as `"too many clients"` or `"unverified client"`. Because S16 rightly refuses to replace a live daemon of the current protocol version, clicking `"Restart it"` on `"too many clients"` now reports `"Atrium couldn't verify its daemon (…)"` until the banner distinguishes version mismatches from other `Incompatible` reasons.

The worktree is clean at `f3231604` and `target/review-copy/` has been removed.
