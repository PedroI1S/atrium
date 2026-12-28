# issue68-ownership-marks handoff

Worker: Claude Opus 5.6 · Branch `agent/opus/issue68-ownership-marks` · Status: written. On macOS with git 2.54, `cargo fmt`, clippy on the three crates and on `atrium-daemon`, and every test file that changed pass. **The full suites, Linux and git 2.39 were not run.**

## Done
- **`atrium-host`**: `ProcessRecorder::start`, without a default. `atrium-daemon` on `dev` has no recorder and didn't change.
- **`atrium-git`**
  - `src/marks.rs` (new): the worktree's mark, all without git. `src/branch.rs` (new): `create_branch`, `delete_branch`, `verify_branch`.
  - `runner.rs`: every process starts inside `start`. `Input.check` is asked after `intent`, right before `start`; `remove_worktree` takes its last look there. `run_write` gives an outer error when nothing was started. `cleaning()` makes the copy of `Git` whose processes say `cleanup`.
  - `commit`, `merge` and `add_worktree` use both. `push` sets the upstream with `cleanup: false`.
- **`atrium-checks`**: the spawn is inside `start`, still under the runner's state lock, so nothing about the pause changed (#69, #99, #103).

## What must hold
| Point | How it came out |
|---|---|
| 1 `start` | Holds. The closure itself stores the child, so a process that runs is kept even if the recorder answers false |
| 2 refusals | Holds, one exception of the contract: see question 1 |
| 3 worktree's mark | Holds. Written under another name, flushed, then renamed without replacing |
| 4 branch's mark | Holds. The branch is taken back if the mark can't be shown to be there once |
| 5 order | Holds. `remove_worktree` looks at the start, and again after `intent` |
| 6 #70 | Its tests pass; only their signatures and marks changed |
| 7 git 2.39, macOS | macOS seen. All options used are older than 2.39; not run there |

## What the daemon must do (#9's last round)
**`start` of its recorder**
- Decide under one small lock, call `spawn` while holding it for reading, answer. No disk, no store, no other lock. Several may run at once; only closing waits.
- Two states after running: *stopping* allows only `cleanup: true` while its write still holds the root's lock; *closed* allows nothing.
- `atrium-checks` calls `start` **while it holds its own state lock**. So never call into the check runner (`cancel`, `pause`, `wake`, `shutdown`, `enqueue`) while holding the lock of `start`.
- After false, both runners call `clear` for that row. Don't clear it a second time or count it as unverified.
- The terminal's code must also put `Pty::spawn` inside `start`, with `cleanup: false`.

**What a refusal becomes**
- git: `Cancelled { cleaned }`. A check: its run ends `Cancelled`, the rest of its checks don't run, and the runner goes on with the next run. If queued runs must survive a stop, hold them (`may_start`) before `start` begins to refuse.
- `push` answers `Ok(false)` when only the upstream was refused.
- After a commit or merge that ended well but couldn't be looked at any more: `Unknown`.

**Creating a worktree**
1. `create_leaf`, store the `LeafId`.
2. `create_branch(.., mark)` with the `WorktreeId` as mark, then store `branch_created`. A name with `]` is `Invalid`: refuse it in the form too.
   - `Failed`, `Cancelled` or `Timeout` with `cleaned: false`, or `Unknown`: the branch may be there, perhaps without a mark. Say so. It is the user's.
3. `add_worktree`.
4. `mark_worktree(repo, path, OwnedTree { ino: leaf.ino, mark })`, and only then `Ready`. It looks at the disk and flushes: call it from `spawn_blocking`.

**Using a worktree** (session, terminal, check, git operation, a queued check again when it starts): `verify_worktree` for `Owned` only.
- `Some(ino)`: go on. Don't compare the inode here: the user may have restored the folder.
- `None`: the folder is gone. `Precondition`: refuse, and show the text.
- It also looks at the disk, so not in `start` and not under its lock.

**Removing**
1. Read the branch's tip before the folder goes and store it in `WorktreeOp::Remove.branch_tip`. If it can't be read, store `None`.
2. `remove_worktree(.., OwnedTree { ino, mark }, discard)`. `Ok` also when nothing is there. `Precondition`: nothing was deleted, the worktree becomes `Failed` with that text. `Failed`: git refused, for example because of changes, and it can be tried again.
3. Only if the user asked for it: `delete_branch(.., expected_tip, if_merged, mark)`.
   - `Deleted`, `Missing`, `NotMerged`: the record goes.
   - An error with `cleaned: true`, `Precondition`, `Changed`: the branch wasn't touched. The worktree is `Failed`, and it can be tried again.
   - `cleaned: false` or `Unknown`: the mark is gone. If the branch is still there it is the user's, and a new try answers `Precondition` (no mark). If it was deleted, a new try answers `Missing`.
   - `IfMerged` needs no branch from the daemon any more.

**Recovery of a creation**: `branch_created`, `verify_branch`, the worktree complete and on that branch, then `mark_worktree`, which itself checks the inode, the `index` and any other mark. An error means `Failed`. **Of a removal:** `verify_worktree`; only `None` goes on with the branch and the record.

The messages are made for the user. Names and git's text in them are cut to fit `MAX_TEXT_BYTES`; no test here measures the new ones.

## Choices
- A mark is 1 to 256 printable ASCII characters without spaces, and must be the whole file, without a newline.
- A crash during the write can leave `atrium.<pid>.<n>` in git's folder. It counts for nothing and goes with the folder.
- The links are compared as text after a walk that follows no link, so the path must be spelled as git stores it. The daemon's canonical path is.
- `verify_worktree` doesn't ask who owns the folders above; `remove_worktree` still does.
- `delete_branch` never gives a removed mark back: it could then mark a branch that somebody else has just made.
- `IfMerged` uses `branch --merged` with the commit that `worktree list` gave for the main checkout, as `merge-base` isn't in S9's list.

## Questions about the contract
1. §3.5 says that `start` answering false is `Cancelled { cleaned }`. For a commit or merge that ended with 0 and whose check is refused, S5 and S6 want `Unknown`. I kept `Unknown`: `Cancelled` would hide that it probably landed. All other methods answer `Cancelled`.
2. S7 lists the main checkout's own branch as `NotMerged`, but "checked out nowhere" comes earlier in the same order and is an error. So that case answers `Precondition`. The branch stays either way, but the worktree becomes `Failed` instead of its record going.
3. The contract doesn't say what a check becomes when `start` refuses. I took `Cancelled`.

## To verify
The commands work in fish. macOS and Linux; once also with git 2.39.

```
cargo fmt --all --check
env CARGO_TARGET_DIR=/Users/pedro/.t-68 CARGO_BUILD_JOBS=3 cargo clippy --offline --locked --workspace --all-targets -- -D warnings
env CARGO_TARGET_DIR=/Users/pedro/.t-68 CARGO_BUILD_JOBS=3 cargo test --offline --locked -p atrium-host -p atrium-git -p atrium-checks --no-fail-fast
```

`tests/issue68.rs` starts many processes: about 90 seconds on a busy Mac. The tests of refusals run each operation once, then again for each of its processes, with that one and all later ones refused.

### Small changes that make a test fail
All of these were run on macOS and seen to fail (`issue68.rs`, the last one in `m2s1_checks.rs`). Undo each with `git checkout -- crates`.

| Point | Change | Fails |
|---|---|---|
| 1 | `cleaning`: `git.cleanup = false` | All `a_refused_...` except removal and push, and `an_owed_cleanup_...` |
| 1 | `runner.rs`: refuse also when `start` said false though the closure ran | `a_refused_...` |
| 3 | `walk` or `read_file` without `NOFOLLOW` | `a_link_anywhere_...` |
| 3 | `walk`: `ACCESS` counts as nothing there | `only_a_path_that_surely_...` |
| 3 | `admin_of` without the check of the way back | `only_a_path_that_surely_...` |
| 3 | `mark_worktree` without the check of `index`, or of another mark | `a_mark_is_written_...` |
| 4 | `require_mark`: `[found, ..]`, or `--includes` for `--no-includes` | `a_branch_without_exactly_...` |
| 5 | `Input.check` not asked, or `is_owned` without the inode | `a_folder_that_changes_...` |
| 5 | "checked out" answers `Changed` | `a_deletion_asks_in_the_order_...` |
| 1 | `atrium-checks`: spawn without `start` | `a_check_that_the_recorder_refuses_...` |

### Not tested
- A crash in the middle of `write_mark` (only that nothing but the mark stays after it), and the way without `renameat(NOREPLACE)`, which this Mac has.
- A mark of a branch in other letter case, which S7 leaves out.
- Removal on git older than 2.48 of a worktree with a relative `gitdir`: the test skips it there.
