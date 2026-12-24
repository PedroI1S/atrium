# issue67-git-leftovers handoff

The three points of the brief are done. No public signature and no contract changed. The writer ran no test; the verification below was run afterwards by the orchestrator.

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
- **A commit's list of paths** (`src/commit.rs`) is now a file without a name (`tempfile::tempfile`), which git inherits and opens as `/dev/fd/<n>`. The kernel drops it when the last process closes it, however that process ends.
  - Stdin isn't possible: S5 fixes `-F -`, so the message takes it. The command keeps S5's shape, `--pathspec-from-file=<private file>`.
  - The new `Input` in `runner.rs` carries stdin and this file. That is why `run_write` and `execute` have other arguments in `merge.rs`, `worktree.rs`, `pr.rs` and `lib.rs`.
  - The file becomes inheritable right before the spawn, and Atrium closes it right after.
- **The folder of a fingerprint** (`src/snapshot.rs`; diffs, status and the rename check of a commit use the same one) stays, as git opens its files by path. Two small measures:
  - it is named `atrium-git-<random>` instead of `.tmp<random>`, so that a person can tell whose it is. Nothing sweeps by that name;
  - the thread that copies the index now holds the folder. Before, a cancel or a deadline during the copy removed the folder while a file could still be made in it; the removal then failed and the folder stayed.

**What a daemon killed during a fingerprint still leaves:** one folder per running fingerprint, diff, status or rename check, in the temp folder, with mode 0700. In it: a copy of the index (the names of all tracked files) and git objects with the content of the changed files. Until the system empties the temp folder, nothing removes it. A full fix needs a folder that the daemon owns and empties at start, passed to `Git::new`: a contract change, and `atrium-daemon`.

## Tests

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

## For the verification task

```
cd ../atrium-wt/issue67-git-leftovers
cargo fmt --all --check
env CARGO_TARGET_DIR=/Users/pedro/.t cargo clippy -p atrium-git --all-targets --locked -- -D warnings
env CARGO_TARGET_DIR=/Users/pedro/.t cargo test -p atrium-git --locked
env CARGO_TARGET_DIR=/Users/pedro/.t cargo check -p atrium-daemon --locked
```

To see the tests fail without the fixes, in a copy of the worktree:
- `git checkout 9f87af76 -- crates/atrium-git/src`, then `cargo test -p atrium-git --test issue67`: all five should fail.
- With the new `src/`, replace the line `let _ = tokio::time::timeout(RECORD_CLEAR_TIMEOUT, clearing).await;` in `runner.rs` with `drop(clearing);`, then `cargo test -p atrium-git --lib runner::tests`: the two new tests should fail.

Please run it on Linux too. There `/dev/fd/<n>` opens the file again through `/proc`; on macOS it duplicates the descriptor. I tried only the macOS way, by hand, with a shell script and Apple's git 2.54.0: git read the list from a deleted file and committed only the selected path.

## Not covered
- **The race of the index copy** has no test: nothing in the crate can hold the copy at that moment.
- **Who else gets the list:** a hook inherits the descriptor from git, and so does any process that the daemon starts in the moment between. It is a file of path names, without a name of its own, that exists until they close it. Passing it to git alone would need `unsafe` code in `atrium-host`.
- **On systems without `O_TMPFILE`** (macOS), `tempfile` makes the file and removes its name at once, before the list is written. A daemon killed exactly there leaves an empty file.
- **`/dev/fd` is needed**, on Linux through `/proc`. Without it a commit fails and changes nothing.
- **`CommitInfo.branch: None`** also means a detached `HEAD`, so a dialog can't tell the two apart. A field for it would be a change to the protocol.

## Found on the way, already on `dev`
**Branches of 245 to 255 bytes** pass `check_branch`, but are then looked up as `refs/heads/<branch>`, which `semantic` refuses over 255 bytes. From reading the code, not tried:
- `create_branch` makes the branch, can't verify it, and answers `Unknown` ("created branch not verified"). The branch stays;
- `delete_branch`, `add_worktree` and `merge_spec` answer `Invalid` ("invalid ref") and change nothing.

Not changed, as the brief names three fields. A fix would check the cap on the branch's own name and not on the ref that Atrium builds from it, or refuse such a branch in `check_branch`.
