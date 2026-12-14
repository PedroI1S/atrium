<!-- Reviewer: Claude Opus 5.5, read-only, on the real host. Round 2 = agent/sol/M2S1-02-git d87f9c0. 2026-12-14. -->

# M2S1-02-git review, round 2

Reviewed at `d87f9c0`, diff `9d25a6b..HEAD`. Reviewer: Claude Opus 5.5.

## Verdict

**Request changes: 5 Major, 11 Minor, 3 Nit.** Most round-1 fixes hold. The Blocker is gone, and nothing can now push to a repository the preview didn't show.

To your question, whether a write can now say `Ok` for work that isn't Atrium's: **yes**.
- The new reconciliation does this for commit, merge and `add_worktree`, and more mildly for `create_branch` (findings 1, 2, 3 and 6).
- In the commit case, code that used to answer `HeadMoved` correctly now reports an agent's commit as the user's.

Two round-1 fixes also fail on ordinary repositories:
- Commit breaks when a large tracked folder has been deleted, or a tracked folder was replaced by a symlink (4).
- The read fallback starts one process per file (5).

Not run: git 2.39 (no binary here) and macOS.

## Findings

Paths are under `crates/atrium-git/`. "Run" means reproduced against the current code. "Timed" means a wrapper around `git` placed the other process's action at the race point.

**1. Major: `commit` returns `Ok` with someone else's commit** *(run)*. `src/commit.rs:234-247`
- After any error, a HEAD whose only parent is `expected_head` is taken as ours.
- **Case A (timed):** an agent commits while Atrium runs `add --intent-to-add`.
  - The second HEAD check finds `HeadMoved`, and the error path turns it into `Ok(<agent's commit>)`.
  - The user's file `new` isn't in that commit, and its intent-to-add entry stays in the index (` A new`).
- **Case B (no wrapper):** an agent commits while Atrium's `pre-commit` hook runs. Git refuses to move the ref, and Atrium still returns `Ok(<agent's commit>)`. The selected file stays modified.
- This breaks S3 ("refuses … HEAD moved") and S5. External git is outside the lock, but the answer must still be true.
- **Fix:**
  - Never reconcile `HeadMoved`, or an error from before `git commit` was spawned.
  - After a nonzero exit or an interruption, claim HEAD only if it is provably ours, for example by message, author time and changed paths.
  - Otherwise return the error with `cleaned: false`.

**2. Major: `merge` returns `Ok` when the previewed merge didn't happen** *(run, timed)*. `src/merge.rs:99-116`
- The only test is that `branch_commit` is an ancestor of whatever HEAD is now. Git's own result is ignored.
- **HEAD moved to `w` before the merge:** the answer is `Ok(<tip of w>)`, and `main` never moved.
- **An agent committed on `main` first:** the answer is `Ok`, with a merge whose first parent isn't the previewed `into_commit`.
- **Branch already merged and `git merge` exits 128:** `Ok(<old HEAD>)`.
- This breaks S6 ("changes only the previewed checkout, honestly reported").
- **Fix:** require all of these:
  - HEAD is on `into`.
  - For `NoFf`, the parents are exactly `into_commit` and `branch_commit`.
  - For `FfOnly`, HEAD equals `branch_commit`.
  - Otherwise return `Unknown`, or the error with `cleaned: false`.

**3. Major: `add_worktree` returns `Ok` for a worktree that doesn't exist or is half made** *(run)*. `src/worktree.rs:179-188`
- Any listed entry with the same path and branch counts as success, whatever git answered.
- **Stale registration:** the user deletes a worktree folder by hand, then creates the same worktree again.
  - Git fails with "missing but already registered worktree".
  - Atrium returns `Ok(… prunable: true)` with an empty folder and no `.git`. Agents would then start there.
- **Killed checkout:** git was killed with SIGKILL during checkout. Atrium returned `Ok(… locked: true)` with the `m*` files missing.
- **Fix:**
  - Before running git, refuse if the path is already registered, with a message telling the user to prune.
  - After a failure, accept only an entry that is neither `prunable` nor `locked` and whose folder resolves to this repository on that branch.

**4. Major: unselected deletions make every commit fail** *(run)*. `src/changes.rs:169-198`
- The commit snapshot puts every deleted tracked path into the argv of one `git add -A`, selected or not.
- **Large folder deleted:** with 25,000 tracked files removed and not selected, committing `initial` fails with `Spawn(ArgumentListTooLong)`.
- **Folder replaced by a symlink:** committing an unrelated file fails with "pathspec 'dir/a' is beyond a symbolic link".
  - Selecting `dir`, `dir/a` and `dir/b` together fails the same way.
  - Plain `git commit --only` with the same pathspecs works in both symlink cases.
- **Fix:** remove deletions from the temporary index with `git update-index --force-remove -z --stdin`. I checked that this works beyond a symlink.

**5. Major: the snapshot fallback starts one process per file** *(run)*. `src/changes.rs:201-250`
- One path that can't be added (unreadable file, empty nested repository, missing LFS filter) sends every read through one `git add` per listed file.
- With one unreadable file and an in-memory recorder:
  - 1,000 files: 1,014 processes, 2.8 s.
  - 4,000 files: `Timeout` at 8 s.
- The Atrium repository has 1,413 files, and the real recorder adds durable writes to every process.
- So round-1 finding 6 still holds for ordinary repositories.
- **Fix:**
  - Use `git add --ignore-errors -A`. It handled the unreadable file and the nested repository in one process.
  - For fatal cases such as a required filter, split the path list in halves to isolate the bad paths.
  - Add a test that bounds the process count.

**6. Minor: `create_branch` returns `Ok` for a branch someone else created** *(run, timed)*. `src/lib.rs:218-228`
- If another process creates the branch at the same commit after the existence check, git says "already exists" and Atrium returns `Ok(())`.
- The daemon then stores `branch_created = true`, and may later delete a branch it didn't create. S7 forbids that.
- **Fix:** when git exits with a failure, return the failure. Reconcile only after an interruption.

**7. Minor: a successful commit is reported `Unknown` if a hook commits again** *(run)*. `src/commit.rs:218-232`
- With a `post-commit` hook that makes a second commit (a version bump, for example), git exits 0 and both commits land. Atrium answers `Unknown("commit's new HEAD has unexpected parents")`.
- **Fix:** on exit 0, look for the child of `expected_head` in `expected_head..HEAD`.

**8. Minor: the reason a hook failed is lost if it leaves a background process** *(run)*. `src/runner.rs:334-353`
- A `pre-commit` that starts a daemon, prints `lint: unused variable` and exits 1 gives `Failed { stderr_tail: "" }`, after a 5 s wait.
- **Fix:** keep the bytes drained so far in a shared buffer, and use them when the pipe stays open.

**9. Minor: `intent` ignores the deadline and the cancel** *(run)*. `src/runner.rs:221-225`
- With a recorder that takes 6 s and a 300 ms deadline, `resolve` answered after 6.0 s. This breaks requirement 6 and S14's deadline.
- **Fix:** answer at the deadline, and let the owned task finish `intent` and clear the row.

**10. Minor (contract issue): a dropped W call keeps writing after the caller released the lock** *(run)*. `src/runner.rs:376-404`, `src/commit.rs:253-261`
- I dropped a `commit` future while its hook was stopping, then staged the file by hand. Three seconds later Atrium's cleanup had unstaged it.
- A daemon that holds the root lock inside the dropped future can start its next operation during that cleanup. Nothing in §3.5 or the docs warns about it (S3).
- **Fix:** document that W futures must be cancelled and awaited, never dropped. Alternatively, let the owned task hold the lock guard.

**11. Minor: dropped reads leave temporary folders behind** *(run)*. `src/changes.rs:59`
- The `TempDir` is deleted with the caller's future, while the supervised `git add` is still writing into it.
- Forty `tree_fingerprint` calls dropped part-way left 12 folders of up to 8.9 MB each. Cancelling through the token left none.
- **Fix:** run the whole read inside `operation()`, so the folder outlives git.

**12. Minor: `Repo.main` is still wrong when discovered from a linked worktree** *(run)*. `src/repository.rs:170-215`
- For a linked worktree of a `--separate-git-dir` repository, `main` is the git folder. For one of a submodule, it is `.git/modules/sub`.
- `worktrees()` also lists that folder as the first entry, even when called from the main checkout.
- §3.5 says `main` is the "canonical main worktree".
- **Fix:** use `core.worktree` when it is set. Otherwise refuse with a clear `Precondition`. Correct the first entry of `worktrees()` in the same way.

**13. Minor: in a partial clone, every read fetches from the network again** *(run)*. `src/changes.rs:92-100`
- Fetched blobs go into the temporary object folder and are thrown away. Three `diff_summary` calls made three fetches. Plain `git diff` fetched once, then not again.
- **Fix:** when the repository has a promisor remote, fetch the missing objects into the real store first, or document the cost.

**14. Minor: `status.showStash=true` adds a changed file that doesn't exist** *(run)*. `src/changes.rs:904-908`
- A clean tree with one stash gives `changed_files: 1`, because the `# stash 1` header is counted.
- **Fix:** skip records that start with `#`, and pass `--no-show-stash`.

**15. Minor: the diff of a file that replaced a folder includes the folder's deleted files** *(run)*. `src/changes.rs:718-742`
- `dir/a` and `dir/b` were replaced by a file `dir`. `file_diff("dir")` returned three hunks, two of them from `dir/a` and `dir/b`. The summary lists these as separate files.
- **Fix:** keep only the patch section whose path is exactly the requested one.

**16. Minor: several tests don't prove their fix** *(run: each mutation left all 116 tests passing)*

| Mutation | Test that should have failed |
|---|---|
| Commit snapshots everything again | `commit_does_not_hash_unselected_files` |
| `LC_ALL` set for hooks; literal pathspecs set for push, merge and worktree hooks | `hook_receives_normal_git_environment` |
| Pre-write `cleaned: true` mapping removed in commit or merge | `prewrite_cancel_reports_cleaned` (its token is cancelled before the call, so the preflight never runs) |
| Unreadable-HEAD guard removed | `unreadable_postwrite_head_never_triggers_index_cleanup` (without HEAD, git refuses the cleanup anyway) |
| `remove_empty_leaf` never removes anything | none; success is never asserted |
| `add_worktree` ancestor or empty-leaf check removed | none |
| `create_leaf` location check removed | none |
| Parent check after a successful commit removed | none |
| Index "regular file" check removed | `fifo_index_is_refused_without_opening_it` |

- With `O_NONBLOCK` removed, the FIFO test hangs the suite instead of failing.
- **Fix:** strengthen these tests, and add tests for findings 1 to 15.

**17. Nit (contract issue): inherited pathspec variables break commits** *(run)*. `src/runner.rs:189-206`
- With `GIT_LITERAL_PATHSPECS=1` or `GIT_ICASE_PATHSPECS=1` in the daemon's environment, every commit fails. These variables aren't in `git rev-parse --local-env-vars`, so S9's list misses them.
- **Fix:** also remove `GIT_{LITERAL,GLOB,NOGLOB,ICASE}_PATHSPECS`, and name them in S9.

**18. Nit (contract issue): wording of CR-36 in the contract**
- **S4:** "any other error after the spawn … gives `Unknown`" contradicts its own test, "a hook-rejected push gives `Failed`". Exclude a normal nonzero exit.
- **S13, S5, S6:** S13 says a failed `confirm` fails with `Record`, and S6 describes only cleanup after a cancel. The code returns `Ok` when the commit or merge had landed. The contract should say so, with the proof required (findings 1 and 2).
- **S9, hooks:** the four hook commands get "no variable of Atrium's that changes what a hook's own git does", but S4 sets `GIT_TERMINAL_PROMPT=0` on them. Name the exception.
- **S9, automatic list:** `discover` on an unborn HEAD also runs `symbolic-ref` and `show-ref`, which the list doesn't have.
- **S7:** a crash between `create_leaf` and storing the `LeafId` still leaves an empty folder that nobody can claim. Say that it stays and blocks that path.
- S5's CR-37 text is consistent with the code.

**19. Nit: messages and docs of the new API**
- `create_leaf` on an existing folder returns `Spawn(File exists)`, although no process was started. Use `Precondition`. `src/worktree.rs:14-18`
- `WorktreeEntry.branch` lacks the contract's note that `None` can mean a name that isn't UTF-8. `src/lib.rs:72`

## Requirements

| Item | Status | Evidence |
|---|---|---|
| S3 | **Not met** | `HeadMoved` is turned into `Ok` (1); dropped calls (10) |
| S4 | Met | URL-as-remote, legacy remotes, mirror, chained rewrite and prompt cases all refused; wording in 18 |
| S5 | **Not met** | 1, 4, 7 |
| S6 | **Not met** | 2 |
| S7 | **Not met** | 3, 6; ancestor, symlink, `..` and replaced-leaf refusals work |
| S9 | Met, with wording gaps | 17, 18 |
| S13 | Met | Rows closed on cancel, drop and failed `confirm`; no process left |
| Req. 1 | Partial | Follows from S5 to S7; git 2.39 not run |
| Req. 2 | Met, except 17 | Literal operands checked, including non-UTF-8 and leading-dash names |
| Req. 3 | Partial | 15; color, blank lines, type changes and renames now correct |
| Req. 4 | Met | Conflicts listed, no hunks |
| Req. 5 | Met | Real index and object store untouched |
| Req. 6 | Partial | 5, 9 |
| CR-36 functions | Met | Run under safe ancestors; folders are created 0700 |

## Earlier findings

1. Fixed. Its tests fail without the fix.
2. Fixed for the reported case, tested. The check is too loose (finding 2).
3. Fixed for the reported case, tested. The fix introduced finding 1.
4. Fixed on success, tested. On failure the reason is lost (finding 8).
5. Fixed, tested. Pathspec variables remain (finding 17).
6. **Partly fixed.** Small repositories work, larger ones time out (finding 5). Commit no longer reads unselected files, but its test doesn't prove it (16).
7. Fixed, tested. Side effects in findings 11 and 13.
8. Fixed. Without the fix the suite hangs.
9. Fixed, tested.
10. **Partly fixed.** A folder replaced by a file works; one replaced by a symlink can't be committed (finding 4).
11. Fixed, tested for both settings.
12. Fixed. The test covers only `commit`, and not `LC_ALL` (16).
13. Fixed for `--no-commit`. Other false `Ok` results in finding 2.
14. Fixed in my five reproductions. The test doesn't prove it (16).
15. Fixed, tested.
16. Fixed, tested.
17. Fixed, tested.
18. Fixed, tested.
19. Fixed. My reproduction now keeps the final line; I didn't mutate this one.
20. Fixed, tested. It introduced finding 9.
21. Fixed, tested. See findings 10 and 11 for what outlives the caller.
22. Fixed, tested. A loopback 401 server gives `Failed` at once, with no prompt.
23. Fixed, tested.
24. Fixed by CR-36. Successful removal is untested (16).
25. Fixed, tested.
26. **Partly fixed.** Right from the main checkout, wrong from a linked worktree (finding 12).
27. Fixed: 15 processes and 0.14 s for 1,000 files. The test exists; I didn't mutate this one.
28. The four named tests were strengthened. New weak ones in finding 16.
29. Fixed, tested.
30. Fixed.

## Checked and fine

- **Suite:** 116 passed, 0 failed, 0 ignored. Clippy with `-D warnings`, `fmt --check` and `git diff --check` are clean.
- **Scope:** code changes stay inside `crates/atrium-git`. The only new public functions are CR-36's two.
- **Round-1 reproductions:** all 41 re-run, with `c01` adapted to `create_leaf`. Results are in the list above.
- **Mutations:** besides those in finding 16, removing the caller-drop cancel, the interrupted-intent clear or both rename checks makes a test fail.
- **Batched validation:** 1,000 files with 1,018-byte paths commit correctly. Gitlinks, directories, partial folder replacements and half renames are refused.
- **Leaf functions:** a replaced, missing or non-empty folder is never removed. A cancelled `add_worktree` leaves no folder and no registration.
- **Other states sampled:** relative alternates, skip-worktree, mode-only changes, unreadable folders, an untracked FIFO, commit during a conflicted merge, and merge with a foreign `index.lock`.
- **Large files:** a 700 MB untracked file makes `status` hit its 8 s deadline. I don't count this as a finding, because S14's tests expect a deadline on very large content.
- **Cleanup:** no tracked file changed and no process of mine is left. The reproduction sources are in `/tmp/claude-1000/s/681523620313/scratchpad/review-git/repro/tests/`: `r4.rs` to `r7.rs` are new, and `r3.rs` has the stale and killed worktree cases.
