# issue94-short-time-limits handoff

Tests only; no product code changed. **The worker ran no test** (D-123). It ran `cargo fmt --all` and `cargo check --tests` for the four crates, on macOS: clean, no warnings. What a defect does below is predicted from reading the code, unless it says "measured".

## What changed, test by test

### `crates/atrium-core/tests/policy.rs`
| Test | Why it failed | Now |
|---|---|---|
| `pipe_to_shell_fan_out_is_linear_and_denied` | 2 s per check. The line of 120,000 `{` spends the whole budget even in correct code, which is slow in a debug build. | Counts the work. Two lines go through the real gate with the default budget and must ask with the notice `Unread`, not `Exhausted`, and not be denied as "too large to check": 60 `echo` and 61 `sh` in one pipeline, and a word of 8,000 `{`. The old, larger lines keep their verdict checks. |
| `engine_never_panics_on_garbage` (found) | 10 s for five lines | `not_hanging` for each line; the verdict checks are the same. |
| `hard_link_to_a_key_is_caught_next_to_a_big_credential_tree` (found) | 1 s per check | `not_hanging`; the `Deny` is still required. A tree that spent the budget would ask. |

`not_hanging` is a 60 s limit for one check. The budget can't show work that nobody charges to it; only time can.

The new sizes matter. From 1,000 `echo` on, the line is over the limit of 512 commands and the lexer stops before the old defect could show, so only time caught it. By my estimate the 8,000 `{` cost 2 million units for each reading of the line, and 32 million without the cutoff. 14.7 million are available.

### `crates/atrium-host/src/lifecycle.rs`, `unit_tests`
Common cause: one short timeout both for what is tested and for starting a script on a busy machine. Now only a timeout that is itself tested is short; the others are 60 s (`PATIENCE`). The scripts sleep 300 s, so they never end by themselves first.

| Test | Now |
|---|---|
| `a_unit_paths_command_that_outlasts_the_timeout_is_killed` | Keeps a 300 ms timeout. If the script was killed before it wrote its pid, the test tries again with twice the timeout. |
| `a_descendant_holding_stdout_does_not_hold_the_query_up` | The same, from 400 ms. The descendant writes its pid only after its parent has exited, so the pid proves that stdout was held by the descendant alone. |
| `a_lingering_descendant_is_killed_on_the_normal_path` | 60 s; waits until the descendant is gone. |
| `a_unit_paths_command_returns_its_output_or_an_error` | 60 s. Each error must be of the right kind, so a timeout no longer counts as "too long". |
| `an_empty_manager_answer_is_an_error` | 60 s. Also asks `query_user_manager`, where the check is. |
| `the_manager_endpoint_is_chosen_and_failures_with_a_manager_are_failures` (found; Linux) | 60 s |

`gone` now uses `identify`. It looked in `/proc` before, so on macOS it was always true.

### `crates/atrium-host/tests/adversarial_supervise.rs`
| Test | Why it failed | Now |
|---|---|---|
| `unlinked_running_executable_is_rejected_by_kill_recorded_and_verify_app_peer` | Measured: this macOS kills a copy of `/bin/sleep` as it starts, unlinked or not. The test passed only when `terminate` was faster. | Runs a copy of the test binary, which answers a line before and after the unlink, so it is known to run. |
| `identify_handles_weird_comm_with_parens_and_spaces` (found) | The same copy of `sleep` | The same copy of the test binary |
| `identify_rejects_degenerate_pids_and_unreaped_zombies` (found) | Waited 1 s for the zombie | 60 s |
| `terminate_twice_and_fast_exiting_spawn_group_behave_safely` (found) | 200 ms for `true` to exit | 60 s; `terminate` returns as soon as it has exited |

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
| `the_inbox_stream_follows_threads_without_following_every_token` | A fixed 200 ms after the archived thread's session died. The last of the 40 deltas could also be missed. | Waits until the session's task has dropped its adapter, which is after its last update. One more delta is sent than is checked. |
| `full_storage_interrupts_running_turns_and_refuses_new_ones` | The inbox was read once, and there was a fixed 100 ms between the refused delta and the closing events. | Waits for the inbox item, and for the second `Shutdown`, which is sent when the delta was refused. |
| `a_snapshot_is_made_once_a_day_when_no_turn_runs` (found) | Two fixed 300 ms waits before "nothing happened" | After each wait an event is stored. A snapshot holds the lock that storing needs, so an earlier one is finished by then. |

Waits here use the shared limit `SOON`, 20 s, in `tests/common/mod.rs`. The brief asks for 30 s, but that file isn't owned.

## Commands for the verification task
From the worktree; they work in fish and bash.

1. Format, lints, tests:
   ```
   cargo fmt --all --check
   env CARGO_TARGET_DIR=/Users/pedro/.t cargo clippy --offline -p atrium-core -p atrium-host -p atrium-git -p atrium-daemon --all-targets -- -D warnings
   env CARGO_TARGET_DIR=/Users/pedro/.t cargo test -p atrium-core --test policy
   env CARGO_TARGET_DIR=/Users/pedro/.t cargo test -p atrium-host --lib --test adversarial_supervise
   env CARGO_TARGET_DIR=/Users/pedro/.t cargo test -p atrium-git --test m2s1_git
   env CARGO_TARGET_DIR=/Users/pedro/.t cargo test -p atrium-daemon --test sessions
   ```
2. Repeat run under load. Build, and take each binary's path from its `Executable` line:
   ```
   env CARGO_TARGET_DIR=/Users/pedro/.t cargo test -p atrium-core --test policy --no-run
   env CARGO_TARGET_DIR=/Users/pedro/.t cargo test -p atrium-host --lib --test adversarial_supervise --no-run
   env CARGO_TARGET_DIR=/Users/pedro/.t cargo test -p atrium-git --test m2s1_git --no-run
   env CARGO_TARGET_DIR=/Users/pedro/.t cargo test -p atrium-daemon --test sessions --no-run
   ```
   Then, with the number of runs, the binary and the test's name as the last three arguments (16 at a time; use about twice the number of cores):
   ```
   bash -c 'export BIN="$2" NAME="$3"; seq "$1" | xargs -P 16 -n 1 bash -c "out=\$(\"\$BIN\" --exact \"\$NAME\" 2>&1); case \$out in *\"1 passed\"*) echo pass;; *) echo \"FAIL \$0\"; echo \"\$out\";; esac" | tee "/tmp/issue94-$3.log" | grep -c "^pass$"' _ RUNS BINARY NAME
   ```
   It must print the number of runs. Failures are in `/tmp/issue94-NAME.log`. Suggested runs: 1,200 for host and daemon, 100 for core and git, which are heavy. The names are those in the tables; in the `lifecycle` binary they start with `lifecycle::unit_tests::`.

## Defect checks
Each is a temporary change to product code. Undo it with `git checkout -- crates`, and never commit it.

**core**, `src/policy/v4/`
- (a) `lex/best_effort.rs`, Scan 8: make `receiver` a `Vec`, push every receiver to it instead of assigning and breaking, and loop over it (`for (idx, is_crontab) in receiver`). Fan-out test: "too large to check".
- (b) `evaluate/dev/shell.rs`: remove `seen_pipes.push(pipe);`. Fan-out test: `Exhausted`.
- (c) `evaluate/dev/shell.rs`, the `'{'` arm: remove the `if j - i > 256 { ... }` block. Fan-out test, "braces": `Exhausted`.
- (d) (c), and also remove the `if spent(m, 1) { return out; }` in that loop. Fan-out test: the 60 s limit, on the 120,000 `{`. This shows that uncharged work is still caught.
- (e) `paths/sensitive.rs`: `meta.nlink > 1` becomes `meta.nlink > 2` where the members of a store are collected. Hard-link test: asks instead of `Deny`.
- For the garbage test I have no small defect to offer. It fails for a panic, an `Allow`, or a check of over 60 s.

**host**, `src/lifecycle.rs`
- (f) `rx.recv_timeout(remaining)` becomes `rx.recv_timeout(std::time::Duration::from_secs(3600))`: the outlasts and the holding-stdout tests fail, after 5 minutes.
- (g) In `Group::finish`, `libc::killpg` becomes `libc::kill` (the child only): the holding-stdout and the lingering tests fail.
- (h) In `Group::finish`, remove the `killpg` line: the outlasts test fails too, after 5 minutes.
- (i) Remove the `out.len() > UNIT_PATHS_MAX_OUTPUT` check, then instead the `!status.success()` check: the output test fails each time.
- (j) Remove the `is_ascii_whitespace` check in `query_user_manager`: the empty-answer test fails.

**host**, `src/supervise.rs`
- (k) `finish_termination`: `killed: false`. The unlinked and the odd-name tests fail. With `killed: true`, the fast-exit test fails.
- (l) `kill_recorded`: remove `if live != *recorded { ... }`. The unlinked test fails, on Linux only.
- (m) `platform_identify` returns a zombie as running: the zombie test fails.
- (n) Linux: split `/proc/<pid>/stat` at the first `)` instead of the last. The odd-name test fails.

**git**, `src/`
- (o) `patch.rs`, `fits`: remove `size + ENVELOPE <= MAX_FILE_DIFF_RESPONSE_BYTES`. `s14_file_diff_...` fails. The same if `push` calls `self.fits(item.text.len())`.
- (p) `patch.rs`, `fits`: remove `self.raw <= MAX_FILE_DIFF_BYTES`. `req3_full_context_is_capped` fails.
- (q) `patch.rs`, `push`: remove `self.omitted += 1;`. Both fail.
- (r) `runner.rs`, `Output::feed`: remove `self.overflow |= ...`. `s14_status_overflow` fails.
- (s) `changes.rs`: remove `|| result.files.len() >= MAX_DIFF_FILES`. `s14_diff_summary_...` fails.

**daemon**, `src/`
- (t) `hub.rs`, `thread_changed`: replace `let previous = self.threads.get(&id)?;` with the two lines below. The inbox-stream test fails at the archived thread.
  ```rust
  let gone = ThreadSummary { title: String::new(), ..summary.clone() };
  let previous = self.threads.get(&id).unwrap_or(&gone);
  ```
- (u) `sessions.rs`, `shows_in_summary`: the `MessageDelta` arm returns `*kind != MessageKind::User`. The inbox-stream test fails at the deltas.
- (v) `upkeep.rs`, `watch_storage`: remove the `set_storage_full` call. The full-storage test fails after 20 s.
- (w) `sessions.rs`, `pump`: where `closing_only` clears the batch, don't clear it. The full-storage test fails.
- (x) `upkeep.rs`, `snapshot_daily`: `due` is always `true`. The snapshot test fails in its first part.
- (y) `upkeep.rs`, `snapshot_daily`: remove the `running_turns() > 0` check. The snapshot test fails in its second part.

## Not covered, or not certain
- The numbers for the policy lines and the point where the git diff is cut are calculated. If "fan-out" or "braces" reports `Exhausted` on correct code, the line is too long: shorten it, and check (a), (b) and (c) again. Below about 5,500 `{`, (c) no longer shows.
- The three `not_hanging` tests can't see a slowdown that stays inside the budget and under 60 s. The old limits could, on a quiet machine.
- `patiently` hides a git read that often needs more than 8 s. That is on purpose: these tests are about the answer. `req6_deadline...` covers the deadline.
- If the storage watch (every 2 s) sends the second `Shutdown` first, the full-storage check after it is weaker. It can't fail a correct daemon.
- The parts for Linux only were not type-checked; this Mac can't.

## Looked at and left
- `sessions.rs`: `Script::no_command` waits a fixed 150 ms before "no command came". It can't fail a correct daemon, and it is in `tests/common/mod.rs`, not owned.
- `adversarial_supervise.rs`: `kill_recorded_unverified_...` (its grandchild lives 30 s), and the Linux tests with `setsid` and `verify_app_peer`.
- `m2s1_git.rs`: `s14_long_line_is_cut` (small), `s5_cancel_during_hook...` and `req6_deadline...` (about the short deadline itself).
