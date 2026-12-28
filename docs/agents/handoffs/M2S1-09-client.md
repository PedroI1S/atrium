# M2S1-09-client · issue #10

## Status

Requirements 1–5 are implemented, and the eleven findings of review round 1, the CI finding and the two findings of round 2 are closed. Every Linux suite passes. Not run: anything on a real Mac, and anything against the live daemon (below). No contract change, no new dependency, `Cargo.lock` unchanged.

GPT-6.3 Astra did round 1 and began this rework; Claude Opus 5.5 finished it. **The checkpoint `e388dde9` had a mutant left in it:** `if false` in place of the client's refusal of a check that gives no pid on Linux (`connection.rs`, S16). It is restored in `2b30cc22`, and a test fails without it.

## Findings

| # | What changed | Test that closes it |
|---|---|---|
| 1 | A refused `SubscribeWorkspaces` keeps the connection, workspaces stay unsynced, and the next connection asks again. Only an `Ok` other than `{}` breaks the protocol | `workspace_refusal_preserves_inbox_and_threads_and_retries_on_reconnect`, `malformed_workspace_success_fails_the_connection`; `reduce.test.ts`, "distinguishes an empty snapshot from an unsynced connection" |
| 2 | One decision (`upgrade.rs`, `next`), see the table below | listed there |
| 3 | 256 KiB for each terminal, counted in bytes, in one buffer for each stream (so keystrokes can't grow memory). Large input is split in order. A refusal carries `unaccepted`, the bytes at the end that weren't queued. Streams take turns | `terminal_paste_is_split_in_order_and_reports_the_exact_unaccepted_tail`, `bridge_reports_the_unaccepted_input_suffix` |
| 4 | The body of the check is a private function that takes the pidfd and the pid; `verify_daemon_peer` stays the only way in | `socket_pin_outlives_the_pid_and_rejects_a_valid_substitute` (`peer.rs`) |
| 5 | Tests only, plus a seam for `own_install()`'s failure | `s16_an_unverified_daemon_gets_no_hello_from_the_app`, `s16_linux_requires_a_pid_even_when_the_checker_returns_ok`, `without_an_install_no_daemon_gets_a_hello` |
| 6 | A stream's queued input is written before its detach, and a terminal's before its close, in one 5 s deadline. Other streams' input doesn't delay them | `detach_drains_only_its_own_accepted_input`, `close_terminal_follows_accepted_input` |
| 7 | A5, A3, A12, A13 | `s16_a_live_daemon_without_its_lock_is_never_stopped`, `another_verified_daemon_is_not_the_one_to_replace`, `webview_must_ack_to_release_its_output_budget`, `stream_limit_counts_open_and_pending_attachments` |
| 8 | T1 to T7 | `client.test.ts` and `reduce.test.ts`, 25 tests |
| 9 | With the check active, `ATRIUM_DAEMON` is refused unless it is the sibling `atriumd`, and nothing is started. A dead daemon's socket file doesn't hide that error | `atrium_daemon_is_refused_up_front_when_the_check_is_active`, `a_chosen_daemon_must_be_the_one_the_check_accepts`, `a_hook_that_refuses_to_start_fails_the_connection_despite_a_stale_socket` |
| 10 | One line on stderr with the step, the path and the reason (for a folder or file, its uid and mode). A lock file's content is never quoted | `a_failed_check_is_an_error_and_its_reason_is_logged`, `a_lock_file_that_is_missing_unreadable_or_a_link_is_refused` |
| 11 | This file | |
| CI | A frame the client must refuse may end in `BrokenPipe` or `ConnectionReset`; ordinary sends stay strict. Reproduced on Linux with a write larger than any socket buffer, which needs no `rustix` in the tests | `stream_frames_reach_the_subscriber_of_their_stream` |

## Findings of round 2

| # | What changed | Test that closes it |
|---|---|---|
| 1 | A replacement connects again only from the refusal it answers. `Client::reconnect_from` names that refusal by a version that every change of the connection replaces, and the connection task itself skips a request whose version has passed. So there is no gap between the check and the request. `upgrade.rs` also looks after `stop()` and on each pass of the wait, and a superseded call returns `Ok` | The request is answered, ends with the daemon, or fails with the daemon alive: `s16_a_newer_connection_stays_when_the_old_daemon_answers`, `…_leaves`, `…_declines`. The later wait: `s16_a_newer_connection_stays_when_the_wait_ends` (the change comes before the exit) and `a_wait_that_saw_the_exit_leaves_a_newer_connection_alone` (it comes after the exit was seen, right before the wait asks to connect; the test holds the wait there). Each part alone: `a_call_whose_refusal_has_passed_neither_waits_nor_connects`, `a_reconnect_meant_for_an_earlier_refusal_is_ignored` (client) |
| 2 | `daemon_override_fixture` and `atrium_daemon_is_refused_up_front_when_the_check_is_active` are built only with `debug_assertions`, like the code that reads `ATRIUM_DAEMON` | The release run below |

If a window reconnects while a replacement is at work and the older daemon refuses that connection too, the app stays at that newer refusal after the daemon exits. One more click on "Restart it" or "Try again" connects. That is the price of never acting on a connection the user didn't ask to replace.

## Replacing an older daemon (finding 2 of round 1)

The lock is read before the process is asked, so that a daemon that exits in between and is followed by another doesn't look like an impostor. "Gone" is `ESRCH` from the pinned pidfd on Linux. On macOS, where there is no pin, it is that no process has the pid; a process that has it proves nothing. "Reconnect" sends nothing to anybody, returns `Ok`, and the next daemon passes the whole S16 check from the beginning.

| Old process | Lock | Linux, protocol ≥ 3 | Linux, protocol 2 (dev) | Linux, protocol 2 (stable) | macOS interim, ≥ 3 | macOS interim, 2 |
|---|---|---|---|---|---|---|
| gone | free, held by its identity, held by another, unreadable | reconnect | reconnect | reconnect | reconnect | reconnect |
| alive | free | reconnect | reconnect, **no signal** | reconnect | reconnect | reconnect |
| alive | held by it | fresh verified connection, `Hello { replace }`, wait | signal through the pidfd, wait | refuse | fresh connection, `Hello { replace }`, wait | ask the user to quit it, wait |
| alive | held by another, unreadable or missing | refuse | refuse | refuse | refuse | ask the user to quit it |
| no pin with an active check | any | refuse | refuse | refuse | n/a | n/a |

- **Tests:** `what_replacing_does_in_every_state` runs the whole table for both systems on the pure function. With real processes: `s16_replacing_a_daemon_that_has_exited_connects_again` (gone; free, its own, another's), `s16_whoever_answers_after_a_dead_daemon_is_checked_from_the_beginning`, `s16_a_free_lock_signals_nobody_and_accepts_nobody`, `s16_a_live_daemon_without_its_lock_is_never_stopped` (another start time, another pid, garbage, missing; protocols 2 and 4), `s16_replace_through_upgrade_path`, `s16_protocol_2_daemon_replacement`, `s16_protocol_2_never_signals_a_stable_daemon`. Exit during the request: `s16_a_daemon_that_exits_while_being_asked_is_gone`.
- **The wait** polls the lock file that was read and the pin. The call answers after 45 s and the wait goes on: `Ok` if the daemon was asked to finish running turns, otherwise an error that says it is still running. A new replacement, any change of the connection (a reconnect, the client closing) or dropping the bridge ends it, also when the change comes before the wait begins or together with the daemon's exit: the tests of round 2's finding 1, `s16_a_long_turn_outlasts_the_call_and_the_app_still_connects`, `s16_the_wait_for_an_old_daemon_is_cancelled`, `s16_a_newer_replacement_ends_the_call_before_it`, `a_turn_that_has_passed_neither_waits_nor_connects`.
- **A limit of "free lock, alive":** if that daemon still accepts connections, the app refuses it (nobody holds the lock) and shows "couldn't verify", with "Try again". That is S16 failing closed.

## What the next reader needs to know

- M1's `stop_old_daemon` and its tests are gone, with its pid-directed signal. `s16_replacing_a_daemon_that_has_exited_connects_again` replaces `a_daemon_that_already_exited_is_reported_as_gone`.
- **`s16_peer_exiting_before_inspection_is_refused` doesn't prove the pin.** It passes because `/proc/<pid>` has gone. The pin is proven by finding 4's test, which gives the check a dead peer's pidfd or socket with the pid of a live, valid daemon. The kernel wasn't forced to reuse a pid.
- `ATRIUM_DAEMON` works only where the check is inactive (macOS on `dev`). On Linux, build the daemon next to the app.
- Until M2S1-07a, `dev`'s daemon refuses the workspace subscription. The app stays connected and `workspacesSynced` stays false.
- With umask 002, Cargo's folders are group-writable and S16 refuses the app's own daemon. The log now says so; `chmod g-w` on the folder and `atriumd` fixes it.
- `CommandFailure` in `app/src/daemon/types.ts` (not owned here) doesn't have `unaccepted`. `client.ts` exports `InputFailure` for the terminal view (M2S1-12).

## Where the promises are tested

- Requirements 1–4, §3.4: `app/src-tauri/tests/m2s1_bridge.rs`. S10, S14 and the wire: `crates/atrium-client/tests/m2s1_client.rs`, `connection.rs`. S11: `app/src/daemon/client.test.ts`; the terminal emulator and links belong to the terminal view.
- S16: `crates/atrium-host/tests/m2s1_daemon_peer.rs` and `peer.rs` (the check), `m2s1_client.rs` (the handshake), `m2s1_bridge.rs` and `upgrade.rs` (the app). The chown branch of `s16_writable_or_foreign_executable_is_refused` needs root; unprivileged, only the owner predicate is tested.

## Verification on Linux

Rust 1.99.1, `--offline --locked`. Counts are libtest's and include the fixture entry points, which do nothing on their own: two in the bridge suite, one each in `atrium-app`'s and `atrium-host`'s unit tests and in the daemon peer suite.

| Suite | Passed | Failed | Ignored or todo |
|---|---:|---:|---:|
| atrium-app (81 unit, 2 shapes, 33 bridge) | 116 | 0 | 0 |
| atrium-client (31 unit, 17 client, 12 socket) | 60 | 0 | 0 |
| atrium-host (33 unit, 58 in six suites) | 91 | 0 | 8 (M2S1-04's) |
| **Rust total** | **267** | **0** | **8** |
| `pnpm test` (at `f3231604`; the frontend hasn't changed since) | 402 | 0 | 42 |

- `cargo fmt --all -- --check`, clippy with `-D warnings` on all targets of the three crates, and `pnpm typecheck` (at `f3231604`) pass. No M2S1-09 stub is ignored on Linux.
- **Release build:** clippy with `--release --tests` is clean, and `m2s1_bridge` passes with `--release`: 31, the two `ATRIUM_DAEMON` tests aren't built. The three crates passed in release too, before the last change to `upgrade.rs` and the scripted daemon.
- Focused suites (the three crates' unit tests, bridge, client, socket, daemon peer): five rounds of six copies at once, while two other builds ran, 30 of 30 for each. An earlier set had one failure in 30 of `s16_a_daemon_that_exits_while_being_asked_is_gone`. The scripted daemon gave its lock up with the socket still listening; the real one removes the socket first (`InstanceLock::drop`), and the script now does too. With an exit slowed by 300 ms (one run each), the old script failed in `s16_a_long_turn_outlasts_the_call_and_the_app_still_connects`, which has the same race, and the new one passed.
- **Mutants of round 1**, in scratch copies. Killed: H1, H2, H9, A1, A3, A5, A10, A12, A13, A17, A18, A10+A17, T1 to T7, and 32 new ones for findings 1, 2, 3, 6, 7, 9 and 10 and the greeting's pid. Not run again in round 2.
- **Mutants of round 2.** With the old request, the old loop and no look after `stop()` put back, six of finding 1's seven tests fail: the three for the request, `a_wait_that_saw_the_exit_…`, `a_call_whose_refusal_has_passed_…` and the client's `a_reconnect_meant_for_an_earlier_refusal_is_ignored`. The seventh, `s16_a_newer_connection_stays_when_the_wait_ends`, passes with the old code too, because a change during a pause already ended that wait; it guards the ordinary case. Twelve mutants that each remove or weaken one part are killed too.
- **Review round 3** found that `a_wait_that_saw_the_exit_…` was stopped one check too early, so no test noticed an unconditional `client.reconnect()` as the wait's own request. It now fails with exactly that mutant. The same question for the other new tests:
  - The unit tests' client failed because of its folder's mode and not, as they said, because nothing may be started. The helper now checks the reason, and ignoring the version after a failed start is killed too.
  - `…_answers`, `…_leaves` and `…_when_the_wait_ends` each have two guards behind them (a look at the connection, and the version in the request). They fail when both are gone, not when one is.
  - Not tested: a stale request that arrives during a backoff or on a working connection. The same function skips it there; without it, the next attempt would only come sooner.
- **Survives:** the look at the connection when the call's 45 s run out. Without it, a call could say "still running" if a newer connection began in the last moments before the limit. It can't connect or start anything.
- **Survives: H10**, the last look at the executable. It needs an `exec` between two reads inside the check. The pin and the inode comparison before it cover an exit and a replaced file; an `exec` by the same user is within S16's stated limit. H9 (another user) is killed by giving the check another uid; no second user was used.

## Pending verification

- **On a Mac, before M2S1-18:** `env CARGO_TARGET_DIR=target cargo test -p atrium-host -p atrium-client -p atrium-app --no-fail-fast`. The interim rows are `s16_interim_macos_check_is_unsupported`, `s16_interim_macos_connects_without_a_check`, `s16_interim_macos_replaces_protocol_3_without_a_check`, `s16_interim_macos_sends_nothing_to_protocol_2` (it now also covers the app connecting after the user quits the daemon), `only_unsupported_on_interim_macos_skips_verification` and `s16_bridge_reports_whether_the_check_is_active`. New and not specific to Linux: the dead daemon, the long turn, the cancelled wait, the newer replacement, the exit while being asked, the newer connection that stays, and `atrium_daemon_is_refused_up_front_when_the_check_is_active`, which there checks that the override still starts.
- With the `cfg`s swapped in a scratch copy, `atrium-app`'s macOS arm compiled on Linux, clippy was clean, and its tests passed (78 unit; 24 bridge, 3 ignored for M2S1-18). That isn't a Mac build.
- **After M2S1-07b, against the live daemon:** workspace subscription and reconnect, terminal and check streams across windows, resync, input overflow and close, replay under a control flood, and replacement from a verified App connection only. No live webview was used here.
