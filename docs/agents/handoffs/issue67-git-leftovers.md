# issue67-git-leftovers handoff

The three points of the brief are done, and so are the findings of review round 1 (see "Round 2"). No contract and no existing public signature changed; `atrium_host::inherit::inherit` is new. The writer ran no test; "Verified" below is the orchestrator's, for both rounds.

## What changed

**1. A process record after a cancel** (`execute_owned`, `src/runner.rs`)
- A cancel or a deadline while `recorder.intent` is pending now waits until the intent has settled and its record is cleared, for at most 2 seconds (`RECORD_CLEAR_TIMEOUT`). The limit covers both steps.
- After the limit it returns, and the detached task goes on as before. The answers are the same: `Cancelled { cleaned: true }` and `Deadline`.
- So a `Deadline` answer can come up to 2 seconds after the deadline, if the recorder is that slow. Stopping a running git already takes up to 5 seconds past it.

**2. Ref names over `MAX_REF_BYTES`** (counted in bytes of the name, as `semantic` does)

| Field | Over the cap |
|---|---|
| `PushSpec.dest_ref` (`src/push.rs`) | `push_spec` answers `Invalid`, and so does `push`, which makes the spec again. The longest branch that can be pushed has 244 bytes |
| `CommitInfo.branch` (`src/lib.rs`) | left out: `None` |
| `UpstreamStatus.name` (`src/changes.rs`) | the whole `upstream` is left out: `None` |

The two outputs are optional fields of an answer that is useful without them, so they are left out and the rest is sent. S14 also asks for a count, but these types have no field for one.

**3. Files that nothing sweeps**
- **A commit's list of paths** (`src/commit.rs`) is now a file without a name, which git inherits read-only and opens as `/dev/fd/<n>`. The kernel drops it when the last process closes it, however that process ends.
  - Stdin isn't possible: S5 fixes `-F -`, so the message takes it. The command keeps S5's shape, `--pathspec-from-file=<private file>`.
  - The new `Input` in `runner.rs` carries stdin and this file. That is why `run_write` and `execute` have other arguments in `merge.rs`, `worktree.rs`, `pr.rs` and `lib.rs`.
  - Only git's own process gets the file, and Atrium closes its copy when the spawn returns (see "Round 2").
- **The folder of a fingerprint** (`src/snapshot.rs`; diffs, status and the rename check of a commit use the same one) stays, as git opens its files by path. Two small measures:
  - it is named `atrium-git-<random>` instead of `.tmp<random>`, so that a person can tell whose it is. Nothing sweeps by that name;
  - the thread that copies the index now holds the folder. Before, a cancel or a deadline during the copy removed the folder while a file could still be made in it; the removal then failed and the folder stayed.

**What a daemon killed during a fingerprint still leaves:** one folder per running fingerprint, diff, status or rename check, in the temp folder, with mode 0700. In it: a copy of the index (the names of all tracked files) and git objects with the content of the changed files. Until the system empties the temp folder, nothing removes it. A full fix needs a folder that the daemon owns and empties at start, passed to `Git::new`: a contract change, and `atrium-daemon`.

## Round 2 (`docs/agents/reviews/issue67-git-leftovers-round1.md`)

**Finding 1, branch names of 245 to 255 bytes: correct, fixed.** `branch_tip` (`src/repository.rs`) resolves `refs/heads/<branch>` for a name that `check_branch` has passed, without a cap on the prefix. `create_branch`, `delete_branch`, `add_worktree` and `merge_spec` (both branches) use it. `push` keeps the cap on `dest_ref`, so a branch of 245 to 255 bytes can be made, used, merged and deleted, but not pushed.

**Finding 2, the inherited list of paths: correct, fixed.** Round 1's handoff understated it. The descriptor could be written, and it was inheritable in the whole daemon until `spawn_recorded` returned, which on Linux can poll for up to 50 ms. Any agent, check or other git started meanwhile got it, could change the list before git read it, and could hold it for its whole life.
- **Only the child:** `atrium_host::inherit::inherit(&mut command, file)` takes close-on-exec off between `fork` and `execve`, in the child's own table. In the daemon it is never off. The command owns the file, and `spawn_recorded` drops the command when it returns.
- **Read-only:** `nameless` (`src/commit.rs`) makes the named file, opens it a second time for reading, removes the name, and only then writes through the first handle, which it drops. If the name can't be removed, the commit fails before anything is written.
- **Hooks still inherit it from git,** which passes on every descriptor that isn't close-on-exec, and so does what a hook starts. It is read-only and holds only this commit's own paths. "Read-only" is the descriptor: on Linux a process of the same user can open the file again for writing through `/proc/self/fd/<n>`. By the time a hook runs, git has read the list.

**What `pre_exec` changes about the start of a commit's git:** std can't use `posix_spawn` with it, so it forks, sets up the child and calls `execvp`. Only a command with a file is affected, which is `git commit`. I know this from std's documentation and from the notes in `process.rs` and `supervise.rs`; std's source isn't installed here.
- **When `spawn` returns:** only after `execve` has succeeded, as std waits on a pipe that closes with it.
- **`identify_spawned` on Linux:** the kernel sets the new executable before it closes the close-on-exec descriptors. So `/proc/<pid>/exe` is git's at the first look, and the poll for the daemon's own path (`identify_after_vfork_exec`), which `posix_spawn` makes necessary, ends at once.
- **On macOS:** `identify` reads a process that has already become git. No poll there, before or now.
- **The process group** is set before the closure runs, so the check `pgid == pid` holds.
- **Errors:** a failed `fcntl` or `execve` comes back with its `errno`, and std has reaped the child by then. `cleanup_after_spawn_error` treats it as before: `Verified`, except for `ENOMEM` and `ENOSPC`.
- **#63's `supervise.rs`** (read on its branch) has the same `spawn_recorded` order and the same poll. Its new search for the program assumes the child's `PATH`, which is what `execvp` uses here. Nothing to change there.
- **Cost:** a `fork` copies the daemon's page tables, once per commit.

**"Already on dev", the cancel in the same moment: fixed.** `clear_unstarted` (`src/runner.rs`) is now the only way both cancel paths clear a record, with the same limit of 2 seconds.

| New test | Without its fix |
|---|---|
| `a_branch_up_to_the_cap_can_be_made_used_merged_and_deleted` (`tests/issue67.rs`; 244, 245, 255 and 256 bytes, one-byte and three-byte characters) | fails at 245 |
| `inherit::tests::only_the_commands_own_child_has_the_file` (`atrium-host`; the child waits before its `execve` while another thread starts a process) | fails if close-on-exec is taken off in the daemon |
| `commit::tests::a_nameless_file_is_read_only` | fails with a descriptor that can be written |
| `runner::tests::a_cancel_as_the_intent_settles_waits_only_for_the_limit_too` (32 calls, as `select!` picks at random) | fails, but for a negligible chance, after 40 seconds |

## Tests (round 1)

`tests/issue67.rs` is new. In `runner.rs`, two tests replace `interrupted_intent_finishes_then_clears_without_spawn`, which accepted a record cleared after the answer.

| Test | Expected with the old code |
|---|---|
| `runner::tests::an_interrupted_intent_is_cleared_before_the_answer` (cancel, deadline) | fails |
| `runner::tests::an_intent_that_does_not_settle_holds_the_answer_only_for_a_limit` | fails, as the old code doesn't wait |
| `commit_info_leaves_out_a_branch_over_the_cap` | fails |
| `status_leaves_out_an_upstream_over_the_cap` | fails |
| `a_push_to_a_ref_over_the_cap_is_refused` | fails |
| `a_commit_has_no_file_in_the_temp_folder` (at git's start, during a hook, and after) | fails |
| `a_fingerprint_removes_its_folder` (after a cancel and after a success) | fails only on the folder's name; the removal worked before |

The three name tests use names of exactly the cap and one byte more, of one-byte and of three-byte characters.

## Verified (macOS, commit `d73770fd`)
- `cargo fmt --all --check` and `cargo clippy -p atrium-git --all-targets -- -D warnings`: clean.
- `cargo test -p atrium-git`: every test passes, but not in one run. While other builds ran (load average above 20), `s14_file_diff_cut_by_serialized_size` and `req3_full_context_is_capped` ran past their own deadline (`Timeout`). Alone they passed 3 times out of 3, and the whole file `m2s1_git` (40 tests) also 3 out of 3. The file and the code of that deadline are the same as on `dev`.
- With `dev`'s `src/`: all five tests of `tests/issue67.rs` fail. With `drop(clearing)`: the two new tests in `runner.rs` fail.
- Linux: only in CI.

**Round 2, commit `76c2116a`:**
- Format and clippy are clean. `atrium-git` and `atrium-host`: every test passes, but not in one run. `req3_full_context_is_capped` and `a_unit_paths_command_that_outlasts_the_timeout_is_killed` failed while other builds ran (#94), and both files passed 3 times out of 3 alone.
- Each of the four new tests fails with the small edit named below for it.

## For the verification task

```
cd ../atrium-wt/issue67-git-leftovers
cargo fmt --all --check
env CARGO_TARGET_DIR=/Users/pedro/.t-67 cargo clippy -p atrium-git -p atrium-host --all-targets --locked -- -D warnings
env CARGO_TARGET_DIR=/Users/pedro/.t-67 cargo test -p atrium-host --lib --locked inherit
env CARGO_TARGET_DIR=/Users/pedro/.t-67 cargo test -p atrium-git --locked
env CARGO_TARGET_DIR=/Users/pedro/.t-67 cargo check -p atrium-daemon --locked
```

To see the tests of round 2 fail without their fixes, in a copy of the worktree, one at a time:
- `src/repository.rs` of `atrium-git`: in `branch_tip`, call `self.resolve_at(…)` instead of `self.commit_of(…)`. `cargo test -p atrium-git --test issue67 a_branch_up_to` should fail at 245 bytes.
- `src/runner.rs`: replace `self.clear_unstarted(std::future::ready(Some(id))).await` with `self.recorder.clear(id).await`. `cargo test -p atrium-git --lib a_cancel_as` should fail after 40 seconds.
- `src/commit.rs`: in `nameless`, open the reader with `std::fs::OpenOptions::new().read(true).write(true).open(&path)?`. `cargo test -p atrium-git --lib a_nameless` should fail.
- `src/inherit.rs` of `atrium-host`: make the same `fcntl` call at the start of `inherit`, before `pre_exec`. `cargo test -p atrium-host --lib inherit` should fail.

For round 1 (done, see "Verified"): `git checkout 9f87af76 -- crates/atrium-git/src` for `tests/issue67.rs`, and `drop(clearing);` in place of the line with `RECORD_CLEAR_TIMEOUT, clearing` for the two older tests in `runner.rs`.

Please run it on Linux too. There `/dev/fd/<n>` opens the file again through `/proc`; on macOS it duplicates the descriptor.

## Not covered
- **The race of the index copy** has no test: nothing in the crate can hold the copy at that moment.
- **A process that a hook leaves running** keeps the list's descriptor, and so the file's disk space, until it ends or closes it (see "Round 2").
- **A daemon killed while the list's file still has its name** leaves an empty file in the temp folder. Between making it and removing the name there is only one `open`.
- **`/dev/fd` is needed**, on Linux through `/proc`. Without it a commit fails and changes nothing.
- **`CommitInfo.branch: None`** also means a detached `HEAD`, so a dialog can't tell the two apart. A field for it would be a change to the protocol.
- **Other clearings of a record have no limit,** as on `dev`: after a failed spawn and after a process that ran.

## Found on the way, already on `dev`
Branches of 245 to 255 bytes, and a cancel in the moment the intent settles. Both are fixed in round 2.
