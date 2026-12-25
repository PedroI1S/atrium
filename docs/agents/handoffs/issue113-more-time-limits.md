# issue113-more-time-limits handoff

Tests only; no product code changed. The worker ran no test (D-123). It ran `cargo fmt --all` and `cargo check --locked --tests` for the five crates (in round 2 for the four it changed: core, daemon, host, agents), on macOS: clean, no warnings.

## Verified by the coordinator (macOS, `fd4d1064`)
- fmt and clippy are clean for the five crates, and every test in these files passes. The full run had 1,896 tests pass and 2 fail, both time limits in files that this task doesn't own (#123). Alone, each passes 5 of 5 times.
- **Every defect below that shows on macOS was applied alone, and each named test failed** with the expected message, (y) in 20 of 20 runs. Not applied: (i), (l), (q) and (r), which show only on Linux.
- (ah) as first written was not caught: a second protection covers for it. The list now has the whole defect, and all four tests fail for it.
- After the full run and after the defects, `pgrep` found none of the processes that step 3 names.

## Round 2: the review's findings
| Finding | What was done |
|---|---|
| 1, adapter guards | Right. A guard now holds the process's full identity and signals through `kill_recorded`, so only while that same process runs. The session's guard is dropped as soon as the session has ended. The one in Codex's `start_dropped_...` is gone. In the Claude tests a second guard holds the grandchild's identity (it lives 600 s); the three "start dropped" tests have it too. |
| 2, saturation | Right. Both saturation tests, `stop_works_while_events_go_unread` and `stop_at_the_edge_...` count events exactly, with a normalizer that sees the adapter's inputs, and wait for 5,120. The edge test, whose smaller floods don't fill the buffers, else waits until the whole flood was read. |
| 3, installed providers | Right, except that the last case can be prevented without changing the product (see below). |
| 4, host guards | Right, all five places. After `terminate`, a guard is now disarmed as soon as the leader is reaped, also if `terminate` then fails; same for the other guards of this kind in both files. Descendants have a guard of their own, which signals only a process with the recorded pid and start time. The review also asked for the executable; that is left out because it changes when a shell's child becomes `sleep`, and a later process can't have the earlier start time. |
| 5, busy script | Right. The time is checked first; the comment is corrected. |
| Already on dev | All three fixed. The 3 million test's sampler ends when the test does. |

**Finding 3 in full.** `stub-bin`, the only folder in the daemon's `PATH` at the start, holds a stub `codex` and a stub `claude`. The daemon keeps that folder first, so it never gets to an installed one, whether the login shell was too slow, failed, or wasn't asked. A plain stub would have hidden what the shell's `PATH` adds, so the stub `claude` reports it: its version is 9.8.7 if the shell's folder is on the `PATH` that the daemon gave it (before `/opt/homebrew/bin` and `/usr/local/bin`), else 0.0.1. So no mark, no skip, and nothing is left over. What changed in meaning: the tests now show that the folder is on the providers' `PATH`, not that a `claude` inside it is started; the second half is the system's own lookup.

Common cause, unless a table says otherwise: a limit of a few seconds that also had to cover starting processes on a busy machine. Such limits are now 60 s (`SOON`). Where a deadline is itself tested, it stays short and only the test's own limit grew. "Found" marks a test that the issue doesn't name.

## What changed, test by test

### `crates/atrium-core/tests/store.rs`
| Test | Why it could fail | Now |
|---|---|---|
| `three_million_token_stream_appends_and_closes` | `open_items` had to answer in 200 ms | Counts the work. While `open_items` is asked, the table `events` is renamed, so reading any of the history fails. Asked with the message still open and again after closing. |

### `crates/atrium-core/tests/adversarial_gate.rs`
| Test | Why it could fail | Now |
|---|---|---|
| `hostile_paths_do_not_break_the_gate` | 20 s for 19 lines in a debug build. A gate that hangs hung the test. | No line may end with the notice `Exhausted` (the whole budget spent). The long path has 3,000 parts instead of 2,000, so that quadratic work spends the budget. Each answer has 60 s, on a thread of its own. |

### `crates/atrium-daemon/tests/M1-28-followups.rs`
Descendants are now a `cat` that reads a pipe the test holds, so they end with the test. Shells that must outlast a limit sleep 300 s.

| Test | Now |
|---|---|
| `discover_login_shell_path_handles_noise_failures_and_timeouts` | 60 s for the noisy and the failing shell. The failing one prints a good `PATH` before `exit 1`, so only its exit code can refuse it. The hanging one keeps its 120 ms. |
| `discover_login_shell_path_kills_process_group_descendants_on_timeout` | 300 ms, doubled until the descendant wrote its pid; then waits until it is gone |
| `discover_login_shell_path_cleans_up_background_descendant_retaining_stdout` | The call may take 300 s and must return in under 60 s |
| `discover_login_shell_path_handles_etxtbsy_within_timeout` (found; Linux part) | 60 s for the first case. The case that stays busy has 200 ms, doubled until it tried twice, and must end within a minute more. |
| `atriumd_merges_login_shell_path_and_skips_under_no_path_extras`, `atriumd_discovers_fish_login_shell_path_and_never_fails_on_bad_shell` (found) | The daemon gives the shell 2 s and `--version` 5 s. A daemon that didn't get the wanted version is replaced by another, for up to a minute. Only stub providers can run (round 2, finding 3). The first test also checks that the shell didn't run under `ATRIUM_NO_PATH_EXTRAS`. |

### `crates/atrium-daemon/tests/protected_service_files.rs` (Linux only)
| Test | Now |
|---|---|
| `a_slow_unit_paths_command_does_not_hold_the_daemon_up` | The command sleeps 300 s and keeps its 300 ms timeout; the start may take 120 s (was 5 s). The command must really have timed out. |
| `an_oversized_manager_answer_fails_closed` (found) | 60 s, and again while the script is "text file busy". Before, a timeout or a busy script passed as "too long". |
| `the_manager_endpoint_is_chosen_and_a_failing_present_manager_is_a_gap` (found) | 60 s; its "text file busy" loop has a limit |

### `crates/atrium-daemon/tests/socket.rs`
| Test | Why it could fail, or miss its defect | Now |
|---|---|---|
| `past_the_refusal_bound_a_connection_is_closed_at_once_and_the_waiters_still_get_in` | All of it must happen while two apps wait for a place (6 s) | A failure within `HELLO_TIMEOUT` (5 s) is the daemon's and fails at once. After a later one the test starts over, for up to a minute. |
| `a_silent_connection_is_closed_at_the_hello_deadline` (found) | Upper limit of 10 s | 60 s; the lower limit is the same |
| `connections_are_limited` (found) | Silent connections give their place back after 5 s | Starts over if filling the places took that long |
| `replay_then_live_delivers_every_event_once_and_in_order` (found) | 60 s for 28,000 events together | A limit for each message only |
| `nothing_of_a_replaced_subscription_follows_the_new_answer` (found) | The first replay might not have started after 200 ms: the test then showed nothing | Waits for its first event |
| `a_reader_that_stops_lags_alone` (found) | The daemon closes a reader that takes nothing for 30 s (`WRITE_STALL`); 12 MiB went out before the test read | 3 MiB, and the stalled reader is asked first |

### `crates/atrium-git/tests/round6.rs`
| Test | Now |
|---|---|
| `relative_path_filter_covers_both_scopes_real_index_deadline_and_cancel`, its last two parts | The filter never ends by itself. An answer before the product's own limit of 8 s (`COMMAND_DEADLINE`), and in less than the 5 s the product waits for a stopped command (`GIT_STOP_GRACE`), shows that the deadline or the cancel was honored. A later answer shows nothing, so it tries again, for up to 120 s. The deadline starts at 250 ms and doubles until the filter was seen running. |

### `crates/atrium-host/tests/m2s1_supervise.rs`
| Test | Now |
|---|---|
| `wait_group_exited_timeout_cancels_cleanly_without_stalling_runtime` | `shutdown_timeout(60 s)` instead of dropping the runtime. The descendant sleeps 600 s, so with the defect it fails after 60 s. |
| `s13_leader_exiting_with_children_is_terminated` (found) | 60 s. Guards kill the group or the children if the test fails; before, two `sleep 600` stayed. |
| `cancel_token_is_shared_by_clones` (found) | 60 s |

### `crates/atrium-host/tests/supervise.rs`
| Test | Now |
|---|---|
| `terminate_kills_a_leader_that_left_its_group`, `terminate_blocking_kills_a_leader_that_left_its_group` | 60 s. The leader lives 300 s by itself. The blocking call runs on a thread of its own, so that it can't hang the test. |
| `terminate_kills_a_leader_ignoring_sigterm_after_the_grace`, `terminate_blocking_kills_a_leader_ignoring_sigterm_after_the_grace` (found) | Upper limit 60 s; the lower limit, the 300 ms grace, is the same |
| `leader_exiting_early_still_has_descendants_killed` (found) | Waits for the leader's exit instead of 30 ms |
| `kill_recorded_returns_verified_when_gone_leader_group_drains_within_timeout` (found) | Tries again if `Unverified` came only after the product's 2 s |
| `kill_recorded_returns_unverified_and_leaves_member_alive_when_drain_times_out` (found) | Upper limit 62 s instead of 5 s; the lower limit is the same |
| `terminate_handles_macos_mid_exit_eperm`, `terminate_blocking_handles_macos_mid_exit_eperm` (found) | The product waits 50 ms for a leader that is exiting. If it took longer, the test takes another leader. |
| `fast_exiting_process_records_identity_and_terminates_cleanly`, `terminate_blocking_after_spawning_runtime_dropped_...`, `kill_recorded_treats_unreaped_zombie_...`, the helpers of the zombie tests, and on Linux `leader_exited::*` and the long shell chain (found) | 1 to 10 s became 60 s; 300 s for the chain of 400 shells |

Guards that kill a group by its number are disarmed once the leader is reaped (in the gone-leader tests: once the last member is). `kill_recorded_kills_matching_live_orphan_group` and the Linux `leader_exited` test look at what is left right after `kill_recorded`, then end it by identity, then assert.

### `crates/atrium-agents/tests/claude_adapter.rs`
| Test | Now |
|---|---|
| `saturation_unread_events_still_obey_interrupt_and_shutdown` | Counts the events that the adapter made, until it can hold no more (was: a 1.5 s sleep). 60 s for the interrupt to arrive and 65 s for the shutdown; the grandchild lives 600 s. |
| `an_interrupt_the_child_ignores_ends_the_session` | At least `SHUTDOWN_GRACE` (new) and at most 60 s |
| `gate_failures_deny` | No limit but the 60 s for the answer: a gate that hangs is never answered without the deadline |
| `shutdown_kills_the_whole_process_group` | 65 s |
| The four `f1_...` tests (found) | The fake withdraws its request after 300 ms. If the adapter was too slow to ask the gate by then, another session is started. The answer file is looked at after the shutdown, when the fake has read all it was sent. |
| `f5_thousands_of_records_during_shutdown_do_not_drop_the_closing_events` (found) | The fake must write over 4,000 records before the adapter kills it after 5 s. If it couldn't, the test starts over. |
| All others (found) | The shared helpers wait 60 s instead of 5 to 30 s |

### `crates/atrium-agents/tests/codex_adapter.rs`
| Test | Why it could fail, or miss its defect | Now |
|---|---|---|
| `saturation_unread_events_still_obey_interrupt_and_shutdown` | 5 to 7 s. It also waited only for the event channel, not for the backlog behind it. | Waits until both are full, by counting events. 60 s for the interrupt, 35 s for the shutdown: the fake's grandchild ends by itself after 60 s. |
| `stop_works_while_events_go_unread`, `stop_at_the_edge_of_a_full_buffer_loses_nothing` (found) | Went on up to 6 events before the buffers were full | Same count, or the whole flood read |
| `an_interrupt_the_child_ignores_ends_the_session` | 7 s | As for Claude |
| `start_dropped_and_leader_exits_kill_process_group` (found) | The start timed out after 400 ms, perhaps before the grandchild's pid was written | The start may take 60 s; the leader's own exit ends it. 30 s for the grandchild's end. |
| `question_and_queue_limit_round_trip`, second part (found) | The first turn ended after 200 ms, which freed a place in the queue | The first turn never ends |
| `saturation_declines_approvals_questions_and_reports_dropped_events` (found) | After 5 s it went on whether the buffers were full or not | Counts the events with a normalizer of its own and must reach the exact number the adapter can hold |
| All others (found) | | The shared helpers wait 60 s instead of 5 to 15 s |

By my count the old condition of the last test but one was never true (it wanted 5,125 records and the adapter stops at 5,124), so it always waited its full 5 s.

In both adapter files the temp folders are now also removed when a test fails, and the tests with a child that ignores everything, or (Claude) a grandchild that lives long, kill the group if they fail and it is still theirs.

## Commands for the verification task
From the worktree; they work in fish and bash.

1. Format, lints, tests:
   ```
   cargo fmt --all --check
   env CARGO_TARGET_DIR=/Users/pedro/.t cargo clippy --offline -p atrium-core -p atrium-host -p atrium-git -p atrium-daemon -p atrium-agents --all-targets -- -D warnings
   env CARGO_TARGET_DIR=/Users/pedro/.t cargo test -p atrium-core --test store --test adversarial_gate
   env CARGO_TARGET_DIR=/Users/pedro/.t cargo test -p atrium-daemon --test M1-28-followups --test protected_service_files --test socket
   env CARGO_TARGET_DIR=/Users/pedro/.t cargo test -p atrium-git --test round6
   env CARGO_TARGET_DIR=/Users/pedro/.t cargo test -p atrium-host --test m2s1_supervise --test supervise
   env CARGO_TARGET_DIR=/Users/pedro/.t cargo test -p atrium-agents --test claude_adapter --test codex_adapter
   ```
2. Repeat run under load. Build with the five `cargo test` commands above and `--no-run` at the end; take each binary's path from its `Executable` line. Then, with the number of runs, the binary and the test's name as the last three arguments (16 at a time; use about twice the number of cores):
   ```
   bash -c 'export BIN="$2" NAME="$3"; seq "$1" | xargs -P 16 -n 1 bash -c "out=\$(\"\$BIN\" --exact \"\$NAME\" 2>&1); case \$out in *\"1 passed\"*) echo pass;; *) echo \"FAIL \$0\"; echo \"\$out\";; esac" | tee "/tmp/issue113-$3.log" | grep -c "^pass$"' _ RUNS BINARY NAME
   ```
   It must print the number of runs. Failures are in `/tmp/issue113-NAME.log`. Suggested runs: 200 for host, agents and `M1-28-followups`; 50 for `socket`, `round6` and `adversarial_gate`; 16 for `replay_then_live_...`; 3 for `three_million_...` (over half a minute each when the machine is quiet).
3. Nothing may be left afterwards: `pgrep -fl "sleep 300|sleep 600|claude-fake|codex-fake"` prints nothing.

## Defect checks
Each is a temporary change to product code. Undo it with `git checkout -- crates`, and never commit it.

**core**, `src/`
- (a) `store/writer.rs`, `open_items`: add `hashers.clear();` after `let Writer { conn, hashers, .. } = self;`. The 3 million test fails at the first `open_items` ("no such table: events").
- (b) Same function: the query for `items.tool_calls` becomes `SELECT json_extract(payload, '$.event.call_id') FROM events WHERE thread_id = ?1 AND incarnation = ?2 AND kind = 'tool_call_started' ORDER BY event_id`. Fails the same way.
- (c) `policy/v4/paths/resolve.rs`, `resolve_literal_inner`: after `push_charged(&mut missing_tail, seg, budget)?;` remove the `if existing_stack.len() + missing_tail.len() > PROCESS_PATH_DEPTH { continue; }`. The hostile-paths test fails with "spent the whole budget" for `cat d/d/...`.
- (d) `policy/gate.rs`, `check` of `SessionGate`: `std::thread::sleep(std::time::Duration::from_secs(61));` as the first line of the `async move` block. Fails with "no answer from the gate". Only to see the limit work.

**daemon**, `src/lib.rs`, `src/main.rs`
- (e) `discover_login_shell_path_with_spawn_hook`, branch `if !stdout_eof`: remove `if remaining.is_zero() { return None; }`. The noise-and-timeouts and the descendants-on-timeout tests fail, after 5 minutes.
- (f) Same function: remove `if !status.success() { return None; }`. The noise test fails at the failing shell.
- (g) `kill_group_and_reap`: remove the `kill_process_group(pgid, KILL)` line. Both descendant tests fail after 60 s.
- (h) Same function as (e): remove the whole `if leader_exited { ... break; }` at the start of the `!stdout_eof` branch. The background-descendant test fails, after 5 minutes.
- (i) Linux: `spawn_login_shell` passes `deadline + Duration::from_secs(3600)` to `spawn_login_shell_with_retry`. The busy-script test fails after a minute: "the retries went on for ...".
- (j) `login_shell_path_command`, fish: `"string join : -- $PATH"` (no markers). The fish test fails after a minute: "the last daemon found Some("0.0.1")".
- (k) `main.rs`, `extend_provider_path`: remove the check of `NO_PATH_EXTRAS_ENV`. The merge test fails in its second part: 9.8.7 instead of 0.0.1. Neither (j) nor (k) runs an installed provider.
- (l) Linux, near line 1176, the `Ok(Err(error))` arm: `unit_discovery_failed = false;` instead of `= !matches!(...)`. The slow and the oversized tests fail at the missing gap.

**daemon**, `src/server.rs`
- (m) `serve`: `Err(_) => drop(stream)` becomes the line below. The refusal-bound test fails after about a minute ("closed late").
  ```rust
  Err(_) => { connections.spawn(async move { tokio::time::sleep(APP_PLACE_WAIT).await; drop(stream) }); }
  ```
- (n) The same place, with `connections.spawn(async move { refuse(inner, stream, "too many clients").await })` and a clone of `inner`. The test fails at once: the third got an answer.
- (o) `connection`: `HELLO_TIMEOUT` in the `timeout` becomes `Duration::from_secs(3600)`, then `Duration::from_secs(1)`. The silent-connection test fails after 60 s, then at the lower limit.
- (p) `Semaphore::new(MAX_CONNECTIONS + 1)`. `connections_are_limited` fails.
- For `replay_then_live_...`, `nothing_of_a_replaced_...` and `a_reader_that_stops_...` the checks themselves are as before, so I name no defect for them.

**host**, `src/lifecycle.rs` (both show only on Linux)
- (q) `rx.recv_timeout(remaining)` becomes `rx.recv_timeout(Duration::from_secs(3600))`. The slow-command test fails after 5 minutes.
- (r) Remove the `out.len() > UNIT_PATHS_MAX_OUTPUT` check. The oversized test fails.

**host**, `src/supervise.rs`
- (s) Remove `kill_leader_while_unreaped(&mut child.child)?;` in `terminate`, then in `terminate_blocking`. The matching left-its-group test fails after 60 s.
- (t) In the same two functions pass `Duration::ZERO` instead of `grace`. The matching ignoring-sigterm test fails at the lower limit.
- (u) In the same two functions skip the group kill if `exited_in_grace` (use `false` for `macos_zombie_eperm`). `s13_...` and `leader_exiting_early_...` fail for `terminate`.
- (v) `wait_until_dead`: a look that never ends. Replace the loop with the lines below. The runtime-teardown test fails after 60 s.
  ```rust
  let look = move || -> io::Result<()> {
      loop {
          if let GroupLook::Dead = look(&LookStop::default())? {
              return Ok(());
          }
          std::thread::sleep(Duration::from_millis(5));
      }
  };
  tokio::task::spawn_blocking(look).await.map_err(io::Error::other)?
  ```
- (w) `CancelToken::cancel`: `self.0.send_if_modified(|c| { *c = true; false });`. The cancel-token test fails after 60 s.
- (x) `kill_recorded`, the `Ok(None)` arm: remove `wait_for_group_drain_sync(...)`. The drains-within-timeout test fails. With 3600 s as its limit instead, the drain-times-out test fails after 62 s.
- (y) macOS: `kill_group_while_unreaped` and its blocking twin use `peek_exited(pid)?` instead of the 50 ms poll. The mid-exit tests fail, but only in the runs that hit the moment (M1-07c measured 2 of 5 to 18 of 25), so repeat them.

**git**, `src/runner.rs`, `execute_owned`
- (z) `ctx.deadline = ctx.deadline.min(Instant::now() + limit);` becomes `ctx.deadline = Instant::now() + limit;`. Every answer takes 8 s; the deadline part fails after 2 minutes.
- (aa) In `monitor`, remove the `ctx.cancel.cancelled()` line of its `select!`. The cancel part fails after 2 minutes.
- (ab) In `monitor`, remove the `sleep_until(ctx.deadline...)` line. The deadline part fails after 2 minutes ("never answered").
- (ac) In `monitor`, `request_stop(child).is_ok()` becomes `true`. Nobody tells the filter to stop, every answer takes the 5 s grace, and the deadline part fails after 2 minutes.

**agents**, `src/claude/adapter.rs`
- (ad) `run`: first thing in the loop, add `while let Some(ev) = self.pending.pop_front() { let _ = self.events_tx.send(ev).await; }`. The saturation test fails after 60 s with "never full: N of 5120 events made".
- (ae) `on_command`, `Interrupt`: remove `self.interrupt_deadline = Some(...)`: the ignored-interrupt test fails after 60 s. With `Some(TokioInstant::now())` it fails at the lower limit.
- (af) `finish`: `self.stop_process(Duration::from_secs(3600))`. `shutdown_kills_the_whole_process_group` fails after 65 s.
- (ag) `spawn_gate`: `timeout(Duration::from_secs(3600), res_rx)`. `gate_failures_deny` fails after 60 s.
- (ah) `on_internal`, `Internal::Gate`: `if true` instead of `if self.live.contains(&reply.key())`, and also remove `self.gates.abort_all();` from `clear_requests` and the `task.abort()` from `forget_native`. The four `f1_...` tests fail. With only the first change they pass: the gate's task is already aborted, so no late answer arrives.
- (ai) `finish`: move `self.finishing = true;` above `let code = self.stop_process(grace).await;`. The `f5_...` test fails at the closing events.

**agents**, `src/codex/adapter.rs`
- (aj) `run`: the same line as (ad). The saturation test fails after 60 s with "never full"; so do `saturation_declines_...` and the two full-buffer `stop_...` tests ("the flood never got there").
- (ak) `run`: `cmd = recv_cmd(&mut self.cmd_rx), if !paused_stdout`. The saturation test fails after 60 s: `interrupted` never came. `stop_works_while_events_go_unread` fails after 60 s too: no `stdin turn/interrupt`. Before round 2 both could miss it.
- (al) `on_command`: `SessionCommand::Shutdown => {}`. The saturation test fails 35 s after the shutdown (and most other tests fail too).
- (am) `on_command`, `Interrupt`: as (ae). The ignored-interrupt test fails.
- (an) `stop_process`: after `let mut child = p.child.take()?;` add `std::mem::forget(child); return None;` (it warns about unreachable code). `start_dropped_...` fails after 30 s: "grandchild must be dead".
- (ao) `src/codex/normalizer.rs`, `command`: `if false` instead of `if busy && self.waiting >= MAX_QUEUED_MESSAGES`. `question_and_queue_limit_...` fails after 60 s.
- (ap) `enqueue_events`: `_ => {}` instead of `_ => { self.dropped_events += 1; }`. `saturation_declines_...` fails at "expected dropped".
- (aq) The defect that test was written for, in two places. In `on_internal`, make both checks for a full buffer false (`&& false` in the `Gate` arm, `if false` in the `Question` arm). In `enqueue_events`, let the arms for `ApprovalRequested` and `QuestionAsked` only do `self.dropped_events += 1;`. The test fails after 60 s: no decline came. With only one of the two, the other still declines.

## Not covered, or not certain
- **Linux only, not type-checked** (this Mac can't): the busy-script part of `M1-28-followups.rs`, the three tests of `protected_service_files.rs`, and in `supervise.rs` the module `leader_exited`. Read again by eye. CI on Linux is the first to compile them.
- The hostile-paths test passes with 3,000 parts (coordinator's run), so correct code stays under the budget. With (c) the test fails, as calculated.
- The tests that wait for full buffers need the adapter to make exactly 5,120 events (1,024 + 4,096) before it stops reading. For Codex the coordinator's run of `saturation_declines_...` showed it. For Claude the coordinator's run of `fd4d1064` did. If one fails with "never full", the message has the numbers.
- "Within `SHUTDOWN_GRACE`" for the interrupt and the shutdown in the saturation tests is no longer measured. They catch an adapter that never obeys, not one that needs, say, 10 s.
- The tests that try again hide a defect that shows only now and then. Each says in a comment when it does.
- **An installed provider did run before round 2**, if there was one: `codex --version` on every run of the two `atriumd_...` tests, and `claude --version` when the login shell was too slow. The Mac used here has `/opt/homebrew/bin/claude`. From round 2 on, only the stubs can run, as long as the daemon keeps its inherited `PATH` first (`provider_path_with_shell`). A defect in that order could reach an installed one.
- The guards check an identity and then signal, which leaves a moment in between, as in `kill_recorded` itself.
- A defect that neither kills nor waits for a shell can leave its `sleep 300` for up to 5 minutes, such as (e) to (g). In the Codex tests the grandchild ends after 60 s in any case.

## Product limits that can still fail a correct program
No test can move these, and none needs product code changed to be reliable on a machine some 50 times slower (an estimate from normal times of 10 to 100 ms).

| Limit | Where | Who meets it |
|---|---|---|
| `GROUP_DRAIN_TIMEOUT`, 2 s | host | After a kill, the system must reap the orphans within it: `s13_...`, `leader_exiting_early_...` and the other tests with descendants |
| `COMMAND_DEADLINE`, 8 s | git | Every other test of `round6.rs`, for each small git command |
| `HELLO_TIMEOUT`, 5 s | daemon | Any `socket.rs` test that stalls between connecting and its `Hello` |
| `VERSION_TIMEOUT`, 5 s (Claude) and 3 s (Codex) | agents | The tests that check the version in the descriptor, such as `enforcement_inspects_user_dir_and_untested_version` |
| `STARTUP_TIMEOUT`, 30 s | agents | Every session start |
| 5 s after an interrupt or a shutdown | agents | The fake must answer within it, or it is killed: the `stop_...` tests and `a_held_stop_is_dropped_at_shutdown` |

## Looked at and left
- `supervise.rs`: the waits of 100 to 500 ms before "still running", and the 80 ms grace. They can't fail correct code.
- `codex_adapter.rs`: the two waits of 6 s must be longer than the 5 s grace, since that is what they test. The 250 ms start timeout of `startup-hang` is itself tested, and the test needs nothing from the fake before it. The 60 ms checks of the wait helpers can only miss.
- `claude_adapter.rs`: the 500 ms after a late gate answer can only miss.
- `socket.rs`: `the_app_gets_the_first_place_...` waits for the event itself.
- `adversarial_gate.rs`, `store.rs`: no other test has a time limit that a busy machine could pass.
