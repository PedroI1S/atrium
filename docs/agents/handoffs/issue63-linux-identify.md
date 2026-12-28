# Issue #63 · Three small gaps in identifying a child on Linux

Changed: `crates/atrium-host/src/supervise.rs` with its unit tests, and the new `crates/atrium-host/tests/leader_exited.rs`. Written on a Mac, where the writer ran no test. The verification below was run afterwards by the orchestrator, on macOS; Linux is built and tested only in CI. What was checked is at the end.

## What changed

### 1. The recorded path of a child that is already gone

- **Execute permission.** On Linux the `PATH` search skips a file that this user can't execute (`faccessat` with `X_OK` and the effective ids), and a folder with the program's name.
- **The child's own `PATH`.** `ChildPath` keeps "not mentioned", "set" and "removed" apart; before, "removed" became "not mentioned".
- **After `env_remove("PATH")`.** std 1.99.1 (`sys/process/unix/unix.rs`) doesn't use `posix_spawnp` when the command changes `PATH` and the program is a bare name. It forks, sets `environ` to the child's environment and calls `execvp`. That finds no `PATH` and takes the C library's default: `/bin:/usr/bin` in glibc, `/usr/local/bin:/bin:/usr/bin` in musl. The search does the same, also when this process has no `PATH` itself.
- **Folders that aren't absolute** are looked up from the child's folder, as `execvp` does after `chdir`. Before, it was this process's folder.
- **Terminals.** `identify_shell` with no `PATH` now means "none", because `Pty::spawn` clears the environment.

### 2. A leader without an `exe`

- `look_at_exe` (stat, `exe`, stat) asks the other threads whenever the leader's link is `ENOENT`, whatever the first stat said about threads.
- A thread's link counts only if the process still has more than one thread in the stat read afterwards. Otherwise the process is judged by its own link, so one that has just died stays "no process".
- If no thread shows a link, the process is looked at up to 10 more times (about 10 ms). Only the same start time and group are accepted.
- After that the error is `WouldBlock` ("try again"), never `ENOENT`. A pid that changed hands in between is the existing "changed while its identity was being read" error, where `ENOENT` was possible before.
- The wait of #54 for a child that was just spawned is as it was. If the child hasn't exited after it, the child is looked at again instead of failing at once. In that rare case identifying a spawned child takes up to about 60 ms, or about 110 ms if the wait for its `exec` (`VFORK_EXEC_POLL`, 50 ms) was nearly used up before.

### 3. A group of -1

- `parse_linux_proc_stat` returns `None` for exactly `-1`, once the rest of the text has parsed. Any other bad group, and a text that is cut off, is still `InvalidData`.
- **The stat is then read again** (`linux_stat_with`). A task is also removed when a thread other than the first calls `exec` and takes over the pid: that process lives, and "no process" would be wrong. The second read finds nobody (`None`) or the process that has the pid now. After 8 removed tasks in a row the answer is `WouldBlock`.

## Why nothing is less strict

- `judge_exe_read`, `can_wait_for_spawned_exit`, `spawned_exit_confirmed` and `kill_recorded` are untouched.
- **New identities** come only from point 2: an `exe` read from a thread of that process, between two stats with the same start time and group, while it still had several threads.
- **New "no process" answers** come only from point 3, and only when a second read found nobody.
- A process that ends during the extra looks is still an error, so `kill_recorded` says `Unverified`, as before.
- The path of point 1 is only recorded. Recovery compares it with the kernel's, so a wrong guess can only make it refuse.
- One case got stricter: a leader with threads that had all ended by the second stat was an identity, and is now "no process". Nothing is signalled then.

macOS: `resolve_spawn_executable` gives what it gave (`is_file`, this process's `PATH` after a removal, this process's folder). The rest is Linux code.

## Tests

| Point | Test | Runs on | Without the fix |
|---|---|---|---|
| 1 | `the_search_skips_what_this_user_cant_execute` | both | fails with `is_file` in place of `can_execute`, or without `cwd` |
| 1 | `the_search_is_in_the_childs_own_path` | both | fails if "removed" means this process's `PATH` |
| 1 | `a_child_that_is_gone_is_recorded_with_the_file_that_ran` | Linux | fails |
| 1 | `without_a_path_the_spawn_looks_in_the_default_folders` | Linux | may pass: it checks the default folders against the real C library |
| 2 | `a_leader_that_exits_after_a_late_first_thread_is_identified` | both | fails if threads are looked for only when the first stat shows several |
| 2 | `a_process_that_shows_no_exe_is_looked_at_again` | both | fails without the extra looks, with `ENOENT` at the end, or if another process's `exe` is accepted |
| 2 | `a_threads_exe_counts_only_for_the_same_process_while_it_has_threads` | both | a guard for the new code: fails without the thread check afterwards |
| 2 | `a_process_that_lives_on_in_new_threads_is_never_missing` (`tests/leader_exited.rs`) | Linux | expected to fail with `ENOENT`; it is a race, so not certain |
| 3 | `linux_stat_parser_takes_only_group_minus_one_for_a_removed_task` | both | fails |
| 3 | `a_removed_task_is_no_process_unless_another_has_its_pid` | both | fails, also if -1 is taken for "no process" without a second read |

The tests on both systems call functions that `dev` doesn't have, so "fails" means with that part of the fix taken out, not on `dev` as it is.

## Verified (macOS, commit `e419933e`)
- `cargo fmt --all --check` and `cargo clippy -p atrium-host --all-targets -- -D warnings`: clean.
- `cargo test -p atrium-host`: every test passes, but not in one run. While other builds ran (load average above 20), five `lifecycle::unit_tests` with short time limits and `unlinked_running_executable_is_rejected_by_kill_recorded_and_verify_app_peer` failed; neither those tests nor the macOS code they use changed here. On a quieter machine the unit tests passed 3 times out of 3 (53 tests) and `adversarial_supervise` 5 out of 5.
- Each part of the fix taken out by itself, one line at a time: the test for it fails, and only that one (`-1` as bad data: its two tests). That covers the six tests listed for both systems and the guard for a thread's `exe`.

## For the verification task

```sh
cargo fmt --all -- --check
env CARGO_TARGET_DIR=/Users/pedro/.t cargo clippy --locked -p atrium-host --all-targets -- -D warnings
env CARGO_TARGET_DIR=/Users/pedro/.t cargo test --locked -p atrium-host
```

On Linux, the same three, and the live tests several times, also while something else builds:

```sh
cargo test --locked -p atrium-host --lib a_child_that_is_gone_is_recorded_with_the_file_that_ran
cargo test --locked -p atrium-host --lib without_a_path_the_spawn_looks_in_the_default_folders
cargo test --locked -p atrium-host --test leader_exited
cargo test --locked -p atrium-host --test supervise leader_exited
cargo test --locked -p atrium-host --test supervise spawn_recorded_identifies_fast_multithreaded_exit
```

**Only Linux CI can show:** that the Linux code builds and passes Clippy there, the four tests marked "Linux" above, the #54 regression with the changed code around it, and that the helper program inside `a_process_that_lives_on_in_new_threads_is_never_missing` compiles. That helper starts several thousand threads a second for a moment, so its test has a file of its own: `cargo test` runs test binaries one after the other, so it isn't beside the `wait_group_exited` tests.

**Checked here:** `cargo fmt`, and `cargo check -p atrium-host --tests` on macOS. For a moment the new Linux-only code and tests were also switched on in the macOS test build, and they type-checked against macOS's std and `libc`. In the sources of `libc` 0.2.191, `faccessat` and `AT_EACCESS` are there for Linux.

## Not covered

- **`env_clear()` without a new `PATH`** through `spawn_recorded` still searches this process's `PATH`. std shows it only with the unstable `Command::get_env_clear`. No production caller does this, and it can only give a wrong guess (see above).
- **A script whose interpreter is missing**: `execvp` goes on to the next folder, the search doesn't. Same harm: a wrong guess.
- No live test for a group of -1: it needs a stat to be read in the instant a task is removed.

## Found on the way, already on `dev`

- **macOS has the first gap too**: a file that can't be executed, and this process's `PATH` after `env_remove("PATH")`. The brief says macOS stays as it is, so it does. It has the same limited harm.
- **`platform_zombie_timings` on Linux** doesn't confirm afterwards that the pid is still this process's unreaped child, as macOS does. It is number 1 of the older bugs in the review of #54, and not in #63.
- **A process name that isn't UTF-8** makes `read_linux_stat` fail with `InvalidData`, because it reads the stat as a string. It is refused, never taken for something else. `may_be_living_member` already handles any bytes.

No contract change and no other path is needed.

## Round 2

The three findings of [round 1](../reviews/issue63-linux-identify-round1.md). The production code didn't change.

1. **The live test proves what it looks at.** It keeps asking until the leader shows `Z` (at most 10 s, then it fails), and only then does its 200 looks. After them the leader must still be `Z` and the process must still have more than one thread. A leader doesn't leave `Z`, and a process without threads gets no new ones, so both held during all the looks. In both phases any answer but an identity or `WouldBlock` fails the test at once, and in the second one the executable must be the helper's.
2. **It has its own file**, `tests/leader_exited.rs`. `tests/supervise.rs` is as on `dev` again. The new file repeats a few lines of its `leader_exited` module (the temp folder, compiling the helper).
3. **The bound for a spawn** above now says about 60 ms, or about 110 ms with the wait for `exec`.

Found while doing this: the first version asked `try_wait` before it killed the helper's group. If the helper had ended early, that would have reaped it, and the kill could have gone to a group that wasn't the test's any more. The helper is now killed and reaped in one place, in that order.

Checked: `cargo fmt`, and `cargo check -p atrium-host --tests` on macOS, also with the new file switched on there for a moment. **Not run:** any test. The new file is empty on macOS, so only Linux CI builds and runs it, helper included.

**Verified (macOS):** round 2 changes no production code. Format and clippy are clean, and `tests/supervise.rs` is `dev`'s again. The new file is empty on macOS: only CI on Linux builds and runs it.
