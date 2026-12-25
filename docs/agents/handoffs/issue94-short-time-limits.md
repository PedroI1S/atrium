# issue94-short-time-limits handoff

Round 2: the six findings of the review, the guards and endless loops it lists as already on `dev`, and the two fuzz tests that failed in the first test run.

Tests only; no product code changed. **The worker ran no test** (D-123). It ran `cargo fmt --all` and `cargo check --tests` for the four crates, on macOS: clean, no warnings.

**Verified by the coordinator at `58f898d2`:** 1,528 tests pass, 0 fail, 88 are ignored; `cargo fmt` and clippy are clean. On macOS every defect below except (l) and (n) was applied, and each time the tests it names failed (the values and lines in the text are partly predicted). (l) and (n) show only on Linux and nobody has tried them. The first version of (e) was not caught; the one below is.

## What changed, test by test

### `crates/atrium-core/tests/policy.rs`
| Test | Why it failed | Now |
|---|---|---|
| `pipe_to_shell_fan_out_is_linear_and_denied` | 2 s per check. The line of 120,000 `{` spends the whole budget even in correct code, which is slow in a debug build. | Counts the work. Two lines go through the real gate with the default budget and must ask with the notice `Unread`, not `Exhausted`, and not be denied as "too large to check": 60 `echo` and 61 `sh` in one pipeline, and a word of 8,000 `{`. The old, larger lines keep their verdict checks. |
| `engine_never_panics_on_garbage` (found) | 10 s for five lines | `not_hanging` for each line; the verdict checks are the same. |
| `hard_link_to_a_key_is_caught_next_to_a_big_credential_tree` (found) | 1 s per check | `not_hanging`; the `Deny` is still required. A tree that spent the budget would ask. |

`not_hanging` is a 60 s limit for one check. The budget can't show work that nobody charges to it; only time can.

The new sizes matter. From 1,000 `echo` on, the line is over the limit of 512 commands and the lexer stops before the old defect could show, so only time caught it. By my estimate the 8,000 `{` cost 2 million units for each reading of the line, and 32 million without the cutoff. 14.7 million are available.

### `crates/atrium-core/tests/adversarial_fuzz.rs` (round 2)
`random_hostile_lines_never_panic_and_nothing_sensitive_is_allowed` and `random_spellings_of_sensitive_paths_are_always_hard_denied` had a limit for the whole test (240 s and 120 s), so 40,000 and 30,000 quick lines failed on a busy machine. Now each check of a line has 60 s, in a copy of `not_hanging` that names the line. The number of lines, the seeds and the verdict checks are the same. The limit is looked at when a check returns, so one that never returns hangs the test, as before.

### `crates/atrium-host/src/lifecycle.rs`, `unit_tests`
Common cause: one short timeout both for what is tested and for starting a script on a busy machine. Now only a timeout that is itself tested is short; the others are 60 s (`PATIENCE`). The scripts sleep 300 s, so they never end by themselves first.

| Test | Now |
|---|---|
| `a_unit_paths_command_that_outlasts_the_timeout_is_killed` | Keeps a 300 ms timeout. If the script was killed before it wrote its pid, the test tries again with twice the timeout. |
| `a_descendant_holding_stdout_does_not_hold_the_query_up` | The same, from 400 ms. The descendant writes its pid only after its parent has exited, so the pid proves that stdout was held by the descendant alone. |
| `a_lingering_descendant_is_killed_on_the_normal_path` | 60 s; waits until the descendant is gone. |
| `a_unit_paths_command_returns_its_output_or_an_error` | 60 s. Each error must be of the right kind, so a timeout no longer counts as "too long". |
| `an_empty_manager_answer_is_an_error` | 60 s. Also asks `query_user_manager`, where the check is. |
| `the_manager_endpoint_is_chosen_and_failures_with_a_manager_are_failures` (found; Linux) | 60 s, also for its two "text file busy" loops, which had no limit |

`gone` now uses `identify`. It looked in `/proc` before, so on macOS it was always true.

### `crates/atrium-host/tests/adversarial_supervise.rs`
| Test | Why it failed | Now |
|---|---|---|
| `unlinked_running_executable_is_rejected_by_kill_recorded_and_verify_app_peer` | Measured: this macOS kills a copy of `/bin/sleep` as it starts, unlinked or not. The test passed only when `terminate` was faster. | Runs a copy of the test binary, which answers a line before and after the unlink, so it is known to run. |
| `identify_handles_weird_comm_with_parens_and_spaces` (found) | The same copy of `sleep` | The same copy of the test binary |
| `identify_rejects_degenerate_pids_and_unreaped_zombies` (found) | Waited 1 s for the zombie | 60 s |
| `terminate_twice_and_fast_exiting_spawn_group_behave_safely` (found) | 200 ms for `/bin/sh -c "exit 0"` to exit | 60 s; `terminate` returns as soon as it has exited |

**Signals (round 2).** The old guards sent `SIGKILL` to a pid or group at the end of a test, also when it had been reaped and its number could belong to another process. Now:
- A child of the test is held by a guard that owns it (`KillGroupOnDrop`, `KillOnDrop`). `terminate_blocking` and `Child::kill` send nothing once the child is reaped. This covers `CopiedProgram`, the leader in `kill_recorded_setsid_grandchild_...` and the child in `linux_verify_app_peer_...`.
- The grandchildren in `kill_recorded_unverified_...` and `kill_recorded_setsid_grandchild_...` aren't children of the test. **They end by themselves**: each is a `cat` that reads a pipe the test holds open until its end. The test never signals them, so no identity check is needed.

This also removed three 30 s sleeps (the two grandchildren, and the child in `linux_verify_app_peer_...`), which a slow machine could outlast, and gave that test's "text file busy" loop a limit of 60 s.

### `crates/atrium-git/tests/m2s1_git.rs`
Cause, from reading: each git command has the product's own limit of 8 s (`COMMAND_DEADLINE`), whatever deadline the fixture has. These tests gave it several megabytes, in a debug build. `patiently` repeats a read that ended at that limit, until the fixture's 120 s are over.

| Test | Now |
|---|---|
| `s14_file_diff_cut_by_serialized_size` | `patiently`, and 24,188 lines instead of 80,000. Text that JSON writes six times as long fills most of the response; short lines then go over the limit. |
| `req3_full_context_is_capped` | `patiently`, and 79 long lines, each cut to a quarter. Only the cap on raw text is reached now. Before, the response limit cut the diff as well, so the test could have passed without the cap. |
| `s14_status_overflow`, `s14_diff_summary_omits_and_counts` (found) | `patiently` |

### `crates/atrium-daemon/tests/sessions.rs`
| Test | Why it failed, or could miss its defect | Now |
|---|---|---|
| `the_inbox_stream_follows_threads_without_following_every_token` | A fixed 200 ms after the archived thread's session died. The last of the 40 deltas could also be missed. | Waits until the session's task has dropped its adapter, which is after its last update. The holders are counted before the archiving, since the daemon may let the session go 15 s after it. Updates between the thread's removal and the end of the script are checked too. One more delta is sent than is checked. |
| `full_storage_interrupts_running_turns_and_refuses_new_ones` | The inbox was read once, and there was a fixed 100 ms between the refused delta and the closing events. | Waits for the inbox item. The refused delta is followed by 1,024 closing events (`EVENT_BUFFER`). The daemon takes at most 256 at a time, so some are always in a batch without the delta. This leaves no window, so the test no longer waits for a second `Shutdown`, which the storage watch could also send. |
| `a_snapshot_is_made_once_a_day_when_no_turn_runs` (found) | Two fixed 300 ms waits before "nothing happened" | After each wait an event is stored. A snapshot holds the lock that storing needs, so an earlier one is finished by then. The first event is not a turn, since a turn stops every snapshot, a wrong one too. |

### `crates/atrium-daemon/tests/common/mod.rs` (round 2)
`SOON` is 60 s instead of 20 s, and `start_once_free` uses it instead of 5 s. I read every use of `SOON`, `soon`, `until` and `posted` in that crate's tests:
- None expects a timeout: `soon` panics at the limit, and no test catches that. The checks that nothing comes have their own short limits (100 to 200 ms), and so has the check of a slow `Hello`.
- None waits for something that never comes in a correct daemon. A failing test takes longer to say so.
- No process that a test expects to be killed or gone ends by itself within 60 s: they are `sleep 600`.
- One daemon limit lies between 20 and 60 s: a client that doesn't read is cut off after 30 s (`WRITE_STALL`). In `flooding_unread_list_threads_...` (`adversarial_socket.rs`), a daemon without the 8 MiB limit could now pass if answering the flood took it over 30 s. Before, that was a failure at 20 s.

## Commands for the verification task
From the worktree; they work in fish and bash.

1. Format, lints, tests:
   ```
   cargo fmt --all --check
   env CARGO_TARGET_DIR=/Users/pedro/.t cargo clippy --offline -p atrium-core -p atrium-host -p atrium-git -p atrium-daemon --all-targets -- -D warnings
   env CARGO_TARGET_DIR=/Users/pedro/.t cargo test -p atrium-core --test policy --test adversarial_fuzz
   env CARGO_TARGET_DIR=/Users/pedro/.t cargo test -p atrium-host --lib --test adversarial_supervise
   env CARGO_TARGET_DIR=/Users/pedro/.t cargo test -p atrium-git --test m2s1_git
   env CARGO_TARGET_DIR=/Users/pedro/.t cargo test -p atrium-daemon
   ```
   (all of the daemon's tests, since `common` changed)
2. Repeat run under load. Build, and take each binary's path from its `Executable` line:
   ```
   env CARGO_TARGET_DIR=/Users/pedro/.t cargo test -p atrium-core --test policy --test adversarial_fuzz --no-run
   env CARGO_TARGET_DIR=/Users/pedro/.t cargo test -p atrium-host --lib --test adversarial_supervise --no-run
   env CARGO_TARGET_DIR=/Users/pedro/.t cargo test -p atrium-git --test m2s1_git --no-run
   env CARGO_TARGET_DIR=/Users/pedro/.t cargo test -p atrium-daemon --test sessions --no-run
   ```
   Then, with the number of runs, the binary and the test's name as the last three arguments (16 at a time; use about twice the number of cores):
   ```
   bash -c 'export BIN="$2" NAME="$3"; seq "$1" | xargs -P 16 -n 1 bash -c "out=\$(\"\$BIN\" --exact \"\$NAME\" 2>&1); case \$out in *\"1 passed\"*) echo pass;; *) echo \"FAIL \$0\"; echo \"\$out\";; esac" | tee "/tmp/issue94-$3.log" | grep -c "^pass$"' _ RUNS BINARY NAME
   ```
   It must print the number of runs. Failures are in `/tmp/issue94-NAME.log`. Suggested runs: 1,200 for host and daemon, 100 for `policy` and git, which are heavy, and 16 for the two fuzz tests, which take minutes each. The names are those in the tables; in the `lifecycle` binary they start with `lifecycle::unit_tests::`.

## Defect checks
Each is a temporary change to product code. Undo it with `git checkout -- crates`, and never commit it.

**core**, `src/policy/v4/`
- (a) `lex/best_effort.rs`, Scan 8: make `receiver` a `Vec`, push every receiver to it instead of assigning and breaking, and loop over it (`for (idx, is_crontab) in receiver`). Fan-out test: "too large to check".
- (b) `evaluate/dev/shell.rs`: remove `seen_pipes.push(pipe);`. Fan-out test: `Exhausted`.
- (c) `evaluate/dev/shell.rs`, the `'{'` arm: remove the `if j - i > 256 { ... }` block. Fan-out test, "braces": `Exhausted`.
- (d) (c), and also remove the `if spent(m, 1) { return out; }` in that loop. Fan-out test: the 60 s limit, on the 120,000 `{`. This shows that uncharged work is still caught.
- (e) `paths/sensitive.rs`, `build_protected_set`: the defect the test was written for (finding e of `docs/agents/reviews/M1-03-policy-round2.md`). `~/.ssh` shares a cap of 2,000 entries with the other trees and is read after the browser profiles. Three replacements; together they pass `cargo check`:
  1. `member_caps: FsCaps::with_default_limits(),` becomes `member_caps: FsCaps::new(2_000, 1_024, 16_384, 1_024, 4_096),`
  2. Step 3: remove `let ssh_linked_dirs = c.walk_ssh(home, caps, budget)?;`
  3. Just before the comment `// 6. Credential stores that ask (CR-12 + CR-17).`, add:
     ```rust
     let mut shared_caps = c.member_caps.clone();
     let ssh_linked_dirs = c.walk_ssh(home, &mut shared_caps, budget)?;
     ```

  Measured: the hard-link test fails at its last check. `cat Documents/x.txt`, an ordinary file, asks instead of `Allow`, because `~/.ssh` couldn't be listed. Both links are still denied: `push_ssh_members` reads `~/.ssh` a second time, with a cap of its own. With that walk off as well (`return Ok(())` at its start), the test fails at its first check: `cat Documents/k1` asks instead of `Deny`. With only that walk off, it passes. So two walks deny the links, and each is enough.

  The earlier (e), `meta.nlink > 2` in `walk_members_with`, changes nothing here: that walk never covers `~/.ssh`.
- For the garbage test I have no small defect to offer. It fails for a panic, an `Allow`, or a check of over 60 s.
- (z) No natural defect reaches the 60 s in the two fuzz tests, (d) included: their lines are too short. To see the limit work, add this as the first line of `analyze_line_kept` in `evaluate/dev/deny.rs`. Both tests must fail and name a line with `timeout 5` in it.
  ```rust
  if line.contains("timeout 5") { std::thread::sleep(std::time::Duration::from_secs(61)); }
  ```

**host**, `src/lifecycle.rs`
- (f) `rx.recv_timeout(remaining)` becomes `rx.recv_timeout(std::time::Duration::from_secs(3600))`: the outlasts and the holding-stdout tests fail, after 5 minutes.
- (g) In `Group::finish`, `libc::killpg` becomes `libc::kill` (the child only): the holding-stdout and the lingering tests fail.
- (h) In `Group::finish`, remove the `killpg` line: the outlasts test fails too, after 5 minutes.
- (i) Remove the `out.len() > UNIT_PATHS_MAX_OUTPUT` check, then instead the `!status.success()` check: the output test fails each time.
- (j) Remove the `is_ascii_whitespace` check in `query_user_manager`: the empty-answer test fails.

**host**, `src/supervise.rs`
- (k) `finish_termination`: `killed: false`. The unlinked and the odd-name tests fail. With `killed: true`, the fast-exit test fails.
- (l) `kill_recorded`: remove `if live != *recorded { ... }`. The unlinked test fails, on Linux only.
- (m) `platform_identify` returns a zombie as running: the zombie test fails. On macOS it must also ask with `proc_bsd_info_allowing_zombies`, because the kernel leaves zombies out otherwise.
- (n) Linux: split `/proc/<pid>/stat` at the first `)` instead of the last. The odd-name test fails.
- The guards, without a defect: in `KillGroupOnDrop::drop` (the test file), print the result of `terminate_blocking`, and run with `--nocapture`. In a passing run of the unlinked and the odd-name tests it must be the error "already reaped", so nothing was signalled.

**git**, `src/`
- (o) `patch.rs`, `fits`: remove `size + ENVELOPE <= MAX_FILE_DIFF_RESPONSE_BYTES`. `s14_file_diff_...` fails. The same if `push` calls `self.fits(item.text.len())`.
- (p) `patch.rs`, `fits`: remove `self.raw <= MAX_FILE_DIFF_BYTES`. `req3_full_context_is_capped` fails.
- (q) `patch.rs`, `push`: remove `self.omitted += 1;`. Both fail.
- (r) `runner.rs`, `Output::feed`: remove `self.overflow |= ...`. `s14_status_overflow` fails.
- (s) `changes.rs`: remove `|| result.files.len() >= MAX_DIFF_FILES`. `s14_diff_summary_...` fails.

**daemon**, `src/`
- (t) `hub.rs`, `thread_changed`: replace `let previous = self.threads.get(&id)?;` with the two lines below. The inbox-stream test fails at the archived thread, after `script.die()`. If the machine stalled for 15 s before that, it fails at the check just above it, or with "it was removed" (an unread update replaces the removal in the queue).
  ```rust
  let gone = ThreadSummary { title: String::new(), ..summary.clone() };
  let previous = self.threads.get(&id).unwrap_or(&gone);
  ```
- (u) `sessions.rs`, `shows_in_summary`: the `MessageDelta` arm returns `*kind != MessageKind::User`. The inbox-stream test fails at the deltas.
- (v) `upkeep.rs`, `watch_storage`: remove the `set_storage_full` call. The full-storage test fails after 60 s.
- (w) `sessions.rs`, `pump`: remove `if closing_only { batch.clear(); }`. The full-storage test fails in every run, at the list of kinds: it shows many `turn_completed`.
- (x) `upkeep.rs`, `snapshot_daily`: `due` is always `true`. The snapshot test fails at `count() == 1`, in its first part, before any turn has started. The wait for the first snapshot may fail instead, after 60 s, if a second one is made before the test looks.
- (y) `upkeep.rs`, `snapshot_daily`: remove the `running_turns() > 0` check. The snapshot test fails in its second part.

## Not covered, or not certain
- The numbers for the policy lines and the point where the git diff is cut are calculated. If "fan-out" or "braces" reports `Exhausted` on correct code, the line is too long: shorten it, and check (a), (b) and (c) again. Below about 5,500 `{`, (c) no longer shows.
- The three `not_hanging` tests can't see a slowdown that stays inside the budget and under 60 s. The old limits could, on a quiet machine. For the hard-link test I left it at that: its defect was a wrong answer (`Allow` in 9 ms), not a slow one, and every listing and `stat` of the tree is charged to a cap and to the budget. Only uncharged work of about 0.5 ms or more per file would have shown at 1 s.
- The hard-link test's 2,100 files are more than the old cap of 2,000, not more than today's 16,384 (`FS_MAX_ENTRIES_READ`). So replacements 2 and 3 of (e) without 1 are not caught. `round14_large_protected_trees_...` in `adversarial_gate.rs` has trees over today's caps, but no link to a key.
- `patiently` hides a git read that often needs more than 8 s. That is on purpose: these tests are about the answer. `req6_deadline...` covers the deadline.
- The snapshot test's two 300 ms waits stay. Nothing visible says that the daemon looked for a due snapshot during them, so on a stalled machine a wrong snapshot could be missed. A correct daemon can't fail.
- The parts for Linux only were not type-checked; this Mac can't. In round 2 that is `KillOnDrop` and the end of `linux_verify_app_peer_...`. The `setsid` test is type-checked here but only runs on Linux.

## Product limits that can still fail a correct program
**`STOP_PATIENCE`, 15 s** (`atrium-daemon/src/sessions.rs`): a session that was told to stop is let go after it, and a script that then sends an event panics. In `sessions.rs` this can happen in:
- `full_storage_interrupts_running_turns_and_refuses_new_ones`
- `thread_commands_reach_the_session`
- `shutdown_waits_for_turns_unless_forced`
- `resume_right_after_final_state_in_a_tight_loop`

Between the stop and the last event there are only a few commands over the socket. I didn't measure them; at some 10 ms in all, the machine would have to be over 1,000 times slower, or stall for 15 s. `the_inbox_stream_...` no longer depends on this limit.

**`COMMAND_DEADLINE`, 8 s** (`atrium-git`), for one git command:
- The four tests with `patiently` fail only if the command takes over 8 s every time for 120 s: `s14_file_diff_cut_by_serialized_size`, `req3_full_context_is_capped`, `s14_status_overflow`, `s14_diff_summary_omits_and_counts`. Git alone took at most 0.25 s on inputs of about these sizes (measured once on this Mac, outside the tests), so git alone would have to be over 30 times slower. What our debug build adds for each line isn't measured, so the real margin is smaller.
- Every other test in `m2s1_git.rs` that runs git fails if a single command takes over 8 s. Those are small commands of some 10 ms (an estimate), so several hundred times slower, or a stall of 8 s.

## Looked at and left
- `sessions.rs`: `Script::no_command` waits a fixed 150 ms before "no command came". It can't fail a correct daemon, and only the two limits of `tests/common/mod.rs` are owned.
- `adversarial_fuzz.rs`: `random_wrapped_recursive_deletes_of_home_are_hard_denied` has no time limit.
- `m2s1_git.rs`: `s14_long_line_is_cut` (small), `s5_cancel_during_hook...` and `req6_deadline...` (about the short deadline itself).
