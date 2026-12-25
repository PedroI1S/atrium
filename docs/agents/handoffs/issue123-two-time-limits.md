# issue123-two-time-limits handoff

Tests only; no product code changed. The worker ran no test. It ran `cargo fmt --all` and `cargo check --locked --tests` for the five crates, on macOS: clean, no warnings. It did not run clippy.

## Measured by the coordinator (macOS, `b4748293`)
The three policy tests pass, 0.1 s together. What they spend of the 7 MiB that a check has before its rules:

| Test | Spent | Limit |
|---|---|---|
| `fix2_nested_env_split_string_is_linear` | 816 KiB | 3,584 KiB (6 MiB when it was measured) |
| `fix3_finding3_glob_variant_cap_performance` | 288 KiB | 3,584 KiB |
| `fix4_finding3_glob_escape_total_variant_cap_performance` | 864 KiB | 3,584 KiB |

The limit of the first stays at half of the budget and no lower, because #109 changes how nested `env -S` values are read.

The full run of core, agents, daemon, git and checks at `c89a7159`, before the rework below: 1,853 passed, 0 failed, 77 ignored.

## Rework after review round 1
All five findings were right, and all are fixed. So are the three points marked "Already on dev".

| Finding | Now |
|---|---|
| 1. `Daemons` could kill another `atriumd` | A process is recorded only if it is the daemon of the test's own home: its whole identity (pid, start time, program) is in the test's lock file, or it listens on the test's socket. A slow child that is still `env` is looked at again until it is that daemon or has ended, for up to 60 s more. If it is still neither, it is left alone. |
| 2. The time before the spawn counted as grace | The test's recorder notes the time in `intent` (before the spawn), in `confirm` (after it) and in `clear` (the processes are gone). The grace is counted from the first to the last. If the spawn took 2.5 s or more, the try shows nothing. The status is checked first. `req7_...` had the same hole with `duration_ms`, and has the same fix. The two `cancel_...` tests also use the time of `clear`. |
| 3. The hook could run before the test had the connection | It waits for it (`OnceLock::wait`, which does what the review's `Condvar` would). |
| 4. A wall clock set back looked like 0 s | No wall clock any more: the time counts from the last look (every 10 ms) at which git was still there. A step back that is smaller than the wait would have passed the review's fix. |
| 5. The writers ended themselves at the limit | They live 60 s by themselves, and the limit stays 20 s. |
| On dev: raw pids in `m2s1_checks.rs` | A pid counts only if its process is in the check's group (`Harness::still_runs`; corrected in round 2, below). |
| On dev: writers left if a test fails early | `InFolder` kills every process whose working folder is the test's own, also when the test fails. |
| On dev: holders left in `round5.rs` | Each try (`Try`) ends its holder and waits until it is gone. |

## Rework after review round 2
Only `m2s1_checks.rs` changed. The coordinator's run of checks, daemon and git at `7c774cd5`, before it: 478 passed, 0 failed, 76 ignored.

- **`Harness::still_runs`** is now what the review proposes: `identify` shows a process, and it is in the check's group. By reading `identify`: a zombie gives `Ok(None)` on both systems (on Linux, once its other threads are gone; these shells have none). A living `sh` or `sleep` of the same user gives its real group; none of them leaves the check's group. It gives an error only for one that is ending just then (Linux), or whose program file was deleted or can't be read.
- So that the check can't turn blind unnoticed, `cancel_and_shutdown_run_while_confirm_hangs` first waits until `still_runs` sees the child while it lives.
- **On dev, both fixed:** `Recorder::clear` and `dropped_runtime_terminates_child_...` (Linux) use `is_unreaped`: a process with this pid and the recorded start time, or a zombie with this pid. A zombie must still fail there, so `identify` alone isn't enough. A zombie of another program with the same pid would still be taken for the check's.
- I looked through all six files for other raw pids. There is one: `gone` in `round5.rs` looks only for `/proc/<pid>`. A reused pid there leads to another try, not to a failure or a pass.

## What changed, test by test
"Found" marks a test that the brief doesn't name by line.

### `crates/atrium-core/tests/adversarial_m1_18.rs`
| Test | Why it could fail | Now |
|---|---|---|
| The three above | 200 ms, or 150 ms for three checks, in a debug build | Counts the budget. The verdict alone can't show the cost: a check that spends everything also answers `Ask`. |

`bytes_spent` finds the cost from outside. The rules are read last, and reading a Deny rule costs the length of its id. So a first rule with a very long id leaves a second one, which denies everything, unread unless the check left that many bytes. It searches for the longest id that still fits, to within 32 KiB.

**What the budget covers:** work that the engine charges for. Time spent on uncharged work isn't seen. It is measured with the setting Home; the work before the rules should be the same in the others.

### `crates/atrium-agents/tests/gate_withdraw.rs`
| Test | Why it could fail, or miss its defect | Now |
|---|---|---|
| `claude_adapter_withdraws_cancelled_and_turn_ended_requests` | The fake gives its request up after 300 ms. An adapter that hadn't asked the gate by then, or a gate still deciding, gave no `RequestResolved`, or no ticket | A session counts only if the approval was open before the end came. Else another is started, for up to a minute. The first part waits for the fake's next words instead of `RequestResolved`. |
| `claude_adapter_withdraws_unmatched_hook_ask_when_input_changes` | 10 s, and a shutdown that gave up after 2 s without a word, just before the ledger was read | 60 s; the shutdown waits for `SessionEnded` |
| `codex_adapter_withdraws_interrupted_approval_and_question_and_saturation` | The same. In the last part, the condition for "full" wanted 5,125 records, and the adapter stops at 5,124: by my count it always waited its full 5 s | 60 s. Counts events with a normalizer of its own until the adapter can hold no more (5,120), as `codex_adapter.rs` does. |

The adapters now wait up to 60 s for a withdrawal before they go on (their own options `gate_deadline` and `withdraw_timeout`; before 20 s and 10 s), because the tests read the ledger right after the event. Temp folders are removed and the fake is killed also when a test fails.

### `crates/atrium-daemon/tests/start_refusal.rs`
Common cause: the start hook waited 1 s (0.5 s in the last test) for `atriumd` to refuse. Before it refuses, `atriumd` asks the login shell for its `PATH`, which alone may take 2 s. Then the hook returned "started", and the refusal was lost.

| Test | Now |
|---|---|
| All six | No login shell is asked (`ATRIUM_NO_PATH_EXTRAS=1`). The hook waits until the daemon ends, up to 60 s. All waits are 60 s. |
| `a_daemon_that_met_an_ending_one_is_soon_started_again` | "Soon" was 5 s. It is now counted in the client's attempts: the hook must run again before attempt 20. |

- A daemon that should refuse and doesn't is now ended: `run_atriumd` kills its child after 60 s (before, it hung for ever), and `Daemons` kills one that the hook started, but only if it is shown to be the daemon of the test's own home. One that neither takes the lock nor listens within the two minutes is not killed.
- `Daemons` is dropped before the lock is released. Before, a hook that ran at that moment could have started a real daemon that stayed.

### `crates/atrium-daemon/tests/adversarial_socket.rs`
| Test | Why it could fail | Now |
|---|---|---|
| `hello_sent_byte_by_byte_across_timeout_is_closed` | Must be closed 3 s after the deadline at the latest | The bytes are the limit: at one each 250 ms, the whole `Hello` takes several times the 5 s, and it must be closed with bytes left. The lower limit is the same. |
| The same, second part (found) | The quick `Hello` must arrive in 5 s | Sent again, for up to a minute, but only if it took the 5 s |

### `crates/atrium-git/tests/round5.rs` (Linux only)
| Test | Why it could fail, or miss its defect | Now |
|---|---|---|
| `drain::post_leader_output_drain_honors_deadline_and_cancel_while_preserving_writes` (it is in a module now) | The deadlines of 200 and 400 ms also had to cover git itself. If git was slower, the wait for its output was never reached. The limits were 1.2 s and 2 s. | The scripts write git's pid as their last act. The test waits until that process is gone, and measures from there. An answer in less than the 5 s that the product waits for the output (`OUTPUT_CLOSE_TIMEOUT`) shows that the deadline or the cancel ended the wait. If git was still there at the deadline, or the answer came later, it tries again with a longer deadline, for up to 120 s. |

### `crates/atrium-checks/tests/m2s1_checks.rs`
| Test | Why it could fail | Now |
|---|---|---|
| `timeout_allows_descendant_cleanup_after_shell_exit`, `timeout_gives_sigterm_ignoring_descendant_full_grace` | The shell and its descendant had to be ready within the check's 3 s | If not, again with 6 and then 12 s, for up to a minute |
| `cancel_allows_...`, `cancel_gives_...` | The same 3 s, though they cancel | The check's timeout is 60 s |
| Both `..._allows_descendant_cleanup_...` | The cleanup has the product's 5 s, and its last output 100 ms | Again only if the whole 5 s were used up, or only the last output is missing. A descendant killed earlier fails at once. |
| `req7_timeout_sigterm_then_sigkill` | The shell had to set its trap within 3 s | The same retry. The lower limit is now the whole grace after the timeout (was 5.9 s of 8 s, from before the spawn). |
| `shutdown_shortens_existing_stop`, `confirm_failure_skips_grace_for_sigterm_ignoring_command` | 4 s | The stop must take less than the 5 s of the full grace, which the defect always needs. A slower one is tried again, for up to a minute. |
| `detached_continuous_output_has_bounded_final_drain` (Linux) | 5 s | The run must finish within 20 s, while its writers still write (they live 60 s). A slower one is tried again. The writers are now killed only if their working folder is this test's own. |

`cancel_and_shutdown_run_while_confirm_hangs`, `natural_leader_exit_kills_remaining_group_members` and `dropped_runtime_terminates_child_and_keeps_recovery_record` (Linux) changed only in how they look at a pid.

## Commands for the verification task
From the worktree; they work in fish and bash.

1. Format, lints, tests:
   ```
   cargo fmt --all --check
   env CARGO_TARGET_DIR=/Users/pedro/.t cargo clippy --offline -p atrium-core -p atrium-agents -p atrium-daemon -p atrium-git -p atrium-checks --all-targets -- -D warnings
   env CARGO_TARGET_DIR=/Users/pedro/.t cargo test -p atrium-core --test adversarial_m1_18
   env CARGO_TARGET_DIR=/Users/pedro/.t cargo test -p atrium-agents --test gate_withdraw
   env CARGO_TARGET_DIR=/Users/pedro/.t cargo test -p atrium-daemon --test start_refusal --test adversarial_socket
   env CARGO_TARGET_DIR=/Users/pedro/.t cargo test -p atrium-git --test round5
   env CARGO_TARGET_DIR=/Users/pedro/.t cargo test -p atrium-checks --test m2s1_checks
   ```
2. Repeat run under load. Build with the five `cargo test` commands above and `--no-run` at the end; take each binary's path from its `Executable` line. The binary for the agents needs its fakes: run the plain test once before. Then, with the number of runs, the binary and the test's name as the last three arguments (16 at a time; use about twice the number of cores), **from the folder of the crate**, since some tests read their fixtures from there:
   ```
   bash -c 'export BIN="$2" NAME="$3"; seq "$1" | xargs -P 16 -n 1 bash -c "out=\$(\"\$BIN\" --exact \"\$NAME\" 2>&1); case \$out in *\"1 passed\"*) echo pass;; *) echo \"FAIL \$0\"; echo \"\$out\";; esac" | tee "/tmp/issue123-$3.log" | grep -c "^pass$"' _ RUNS BINARY NAME
   ```
   It must print the number of runs. Failures are in `/tmp/issue123-NAME.log`. Suggested runs: 200 for the policy tests, `gate_withdraw` and `start_refusal`; 50 for the others. On Linux the name in `round5` starts with `drain::`.
3. Nothing may be left afterwards: `pgrep -fl "atriumd|claude-fake|codex-fake|descendant.sh"` prints nothing of these tests. An `atriumd` of your own app can be there too.

## Defect checks
Each is a temporary change to product code. Undo it with `git checkout -- crates`, and never commit it. I applied none of them: the messages come from reading the code.

**core**, `src/policy/v4/evaluate/dev/`
- (a) `shell.rs`, `lex_depth_cached`: remove `if let Some(hit) = cache.get(&key) { return Rc::clone(hit); }`. `fix2_...` fails: "nested env -S spent too much of its budget". That it passes half of the budget is my estimate.
- (b) `deny.rs`: `const MAX_GLOB_VARIANTS: usize = usize::MAX;`. `fix3_...` and `fix4_...` fail: "worst-case glob spent too much of its budget: None" (by my estimate they would want 48 and 66 MB).
- (c) `deny.rs`, a cap for each candidate instead of one in total: `let remaining = MAX_GLOB_VARIANTS;`, and no `if *total > MAX_GLOB_VARIANTS { return false; }`, in `push_norms`; the same with `total_norm` in the loop over `raw_joined`. `fix4_...` fails the same way (estimate: 25 to 41 MB for each of the two places). `fix3_...` needs (b).

**agents**, `src/claude/adapter.rs`
- (d) `forget_native`: remove `self.queue_withdraw(ticket, permit);` from its last loop. The cancelled part fails: "a cancelled request must be withdrawn".
- (e) `clear_requests`: remove the push in the loop over `self.approvals.drain()`. The second part fails: "a request must be withdrawn when its turn ends".
- (f) `withdraw_hook_for_call`: remove `self.queue_withdraw(ticket, permit);`. The hook test fails: "unmatched hook Ask must be withdrawn immediately".

**agents**, `src/codex/adapter.rs`
- (g) `clear_requests`: remove the push for `self.approvals`. "an interrupted turn's approval must be withdrawn".
- (h) The same for `self.questions`. "an interrupted turn's question must be withdrawn".
- (i) `on_internal`, the `Gate` arm: remove `self.queue_withdraw(ticket.clone(), permit);` from the branch for a full buffer. The last part fails after 60 s: "both opened tickets must be withdrawn on saturation".

**host**, `src/lifecycle.rs`, `spawn_detached_wait`
- (j) First branch, `Ok(Some(status))`: `return Ok(pid);` instead of the error. Fails after 60 s: the 0755 and the symlink test with "client reaches ConnectionState::Failed in time", the two `held_...` tests with "sees refusal" and "sees refused start".
- (k) Second branch, `Ok(Some(_status))`: `return Ok(child.id());`. `default_paths_0755_...` fails after 60 s, as the 0755 test does in (j).

**client**, `src/connection.rs`
- (l) `is_transient_start_error`: remove the part with "another daemon is already running". Both `held_...` tests fail: "must not park client in Failed", "client must not park in Failed after raced start" or "client unexpectedly entered Failed". So does `a_daemon_that_met_...`, after 60 s: "the hook runs again".
- (m) `const START_SOONER: [u32; 0] = [];`. `a_daemon_that_met_...` fails after about 17 s: "the hook runs again soon, not at Connecting { attempt: 21 }".

**daemon**, `src/lib.rs`, `src/server.rs`
- (n) `Daemon::start`: remove `secure_dir(&paths.logs_dir)?;`. The 0755 and the symlink test fail after 60 s: "atriumd didn't refuse, it kept running". Look with `pgrep` that none is left.
- (o) `connection`: `HELLO_TIMEOUT` in the `timeout` becomes `Duration::from_secs(3600)`. The byte-by-byte test fails after about half a minute: "unexpected server bytes before Hello finished" or "daemon must close without welcoming a slow Hello". With `Duration::from_secs(1)` it fails with "closed too early".
- (p) The deadline looked at only after the whole `Hello` was read: `let began = std::time::Instant::now();` before that `timeout`, 3600 s in it, and `if began.elapsed() > HELLO_TIMEOUT { return; }` after the `let Ok(Ok(payload)) = hello else { ... };`. Fails with "closed too late: all N bytes went out".

**git** (Linux), `src/runner.rs`, the wait after the command's end
- (q) `let limit = close_at;`. The first part fails after 2 minutes: "with a deadline of 4s resolve answered Some(5...)".
- (r) `let limit = if write { close_at } else { ctx.deadline.min(close_at) };`. Only the third part fails, after 2 minutes: "commit answered Some(5...)".
- (s) Remove `_ = ctx.cancel.cancelled() => DrainEnd::Cancelled,`. The second part fails after 2 minutes: "a cancelled resolve answered Some(5...)".
- For "the commit is preserved" I name no defect. The check is the old one, and a second protection (`our_commit`) finds the commit also when the runner reports an error.

**checks**, `src/runner.rs`
- (t) `if stopping { let _ = supervise::request_stop(child); }`: remove. `req7_...` fails: "no SIGTERM came". Both `..._allows_descendant_cleanup_...` fail after a minute: "the descendant had cleaned up: false".
- (u) `if stopping && !confirm_failed` becomes `if false`. `req7_...` fails: "killed ... after its timeout". The four descendant tests fail: "descendant killed after ...". To see it at a longer timeout too, start `let mut timeout_s` in `descendant_stop` and in `req7_...` at 6 or 12.
- (v) `supervise::wait_group_exited(child)` becomes `supervise::wait_exited(child)`: the grace ends with the shell. The four descendant tests fail as in (u); `req7_...` doesn't, and shouldn't.
- (w) `let deadline = stop_deadline;` instead of the block that looks at `shutdown_deadline`. `shutdown_shortens_existing_stop` fails after a minute: "the command got its full grace".
- (x) `if stopping && !confirm_failed` becomes `if stopping`. `confirm_failure_skips_grace_...` fails in the same way.
- (y) Linux: `let drain_deadline = ... + Duration::from_secs(3600);`, `while true`, and `output.read(&mut buf)` in the loop. The detached test fails after a minute: "detached ready writers must not keep a run active". The time limit and the 65,536 bytes each protect alone, so both must go.

## Not covered, or not certain
- **Linux only:** `round5.rs`'s test and the detached test of `m2s1_checks.rs`. I type-checked both on macOS by opening their `cfg` for a moment, but they have never run. Two things to look at in CI: that git's `post-commit` hook has the `git commit` process as its parent (`$PPID`), and that `/proc/<pid>/cwd` of the writers is the test's folder.
- In the Claude test the gate has 300 ms to open the approval. On a machine where a check with its database write always takes longer, the test fails after a minute: "no approval was open when the request was given up". Only another fake could change that.
- Defects (u) and (v): the time before the spawn can't hide them any more. A runner that stands still for more than 2.5 s between the check's timeout, or the cancel, and the end of its processes still can, for that one try. The test can't see the moment of the signal.
- The tests that try again hide a defect that shows only now and then.
- `gate_withdraw.rs` no longer notices a withdrawal that takes between 10 or 20 s and 60 s.
- The byte-by-byte test no longer notices a deadline that is a few seconds late.
- A guard checks an identity and then signals, which leaves a moment in between, as in `kill_recorded` itself.

## Installed providers
No test in these files runs one. Before this change, an `atriumd` of `start_refusal.rs` that wrongly didn't refuse had the login shell's `PATH`, and could have found one. Its `PATH` is now `/usr/bin:/bin`. The adapters' tests use only the fakes, and the socket tests a scripted adapter.

## Limits left, and why
| Limit | Where | Why |
|---|---|---|
| `EVENT_WAIT`, 30 s | `m2s1_checks.rs` | It waits for events and is long. It is in `tests/support/limits.rs`, which isn't mine and which the product's unit tests share. |
| `timeout_s = 1` in `timeout_runs_while_confirm_hangs` | `m2s1_checks.rs` | The timeout is the point, and nothing has to happen before it |
| `sleep 0.2`, at least 190 ms | `m2s1_checks.rs` | A lower limit: a slow machine only takes longer |
| `sleep 30 &`, `sleep 60 &` | `m2s1_checks.rs` | They must be killed long before. Slowness could hide the defect, never invent one. |
| Lower limit of 5 s less 250 ms; 100 ms for "the 9th blocks"; polls of 5 and 10 ms | `adversarial_socket.rs` | They can't fail correct code. The 100 ms can only miss. |
| 8 s for the answer to `Hello` (`ANSWER_TIMEOUT`) | client | `held_instance_lock_connects_once_...` answers one connection only, from the same process. An answer that takes 8 s would fail it. |
| `COMMAND_DEADLINE`, 8 s | git | Every other test of `round5.rs`, for each small git command |
| 5 s after an interrupt or a shutdown; `STARTUP_TIMEOUT`, 30 s | agents | The fakes must answer within it |

I looked for no limits in files that aren't mine beyond those that these tests led me to; there I found none that the issue113 handoff doesn't list.
