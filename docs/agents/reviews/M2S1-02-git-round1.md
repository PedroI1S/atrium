<!-- Reviewer: Claude Opus 5.5, read-only, on the real host. Round 1 = agent/sol/M2S1-02-git b1f695b. 2026-12-13. -->

# M2S1-02-git review, round 1

## Verdict

**request changes.** The structure is sound. Record order, frozen declarations, scope and the worktree add/remove branch all hold on this host, and 85/85 tests, clippy and fmt pass. But I reproduced 1 blocker and 11 majors:
- A push can land in a repository other than the previewed one.
- A merge that landed can be reported as `Cancelled { cleaned: true }`.
- A commit that succeeded can have its index damaged by Atrium's own cleanup.
- Ordinary repositories make every read and every commit fail.

Findings marked *(run)* were reproduced on this host with git 2.56.1. The reproductions are in `/tmp/claude-1000/s/681523620313/scratchpad/review-git/repro/tests/{r,r2,r3}.rs`. One of them (finding 22) used an HTTP server on 127.0.0.1; nothing left the machine.

## Findings

**1. Blocker: a push can go to a repository that was not previewed** *(run)*. `push.rs:72-100,139-149`
- `git push -- <url>` first looks for a remote *named* `<url>`. With `remote.origin.url = file://good` and `[remote "file://good"] url = file://evil`, the spec shows `good`. `push` returned `Ok(true)`, the commit landed in `evil`, and `good` stayed empty.
- This breaks S4 ("lands in that repository and in no other"). Only `insteadOf` values are checked.
- **Fix:** in `push_spec`, refuse if any `remote.<url>.*` key exists in the effective config. Add the test. The contract's fixed-point rule should name this case too.

**2. Major: a merge that landed is reported as `Cancelled { cleaned: true }`** *(run)*. `merge.rs:100-105`, `runner.rs:148-150`
- After a successful merge, `self.head(ctx, main).await?` still uses the caller's token. A cancel that arrives while `clear` is awaited makes the runner's pre-spawn check answer `cleaned: true`, although HEAD moved.
- A deadline in the same window gives `Deadline`.
- **Fix:** read HEAD with `cleanup_ctx` after a success, and never pass on a later process's `cleaned`.

**3. Major: a commit that succeeded gets its index damaged by the cleanup** *(run)*. `commit.rs:157-167`
- Any error after the commit landed still runs `update-index --force-remove` on the added paths.
- A cancel during `post-commit` gave `Cancelled { cleaned: false }` with HEAD moved and status `D  new` / `?? new`. The next commit of the index would delete the file just committed.
- Finding 4 triggers the same damage without any cancel.
- **Fix:** read HEAD first. If it moved and the new commit's parent is `expected_head`, don't touch the index and report the commit. Otherwise clean up.

**4. Major: git's exit 0 is turned into `Unknown` when a hook's background process holds the output** *(run)*. `runner.rs:246-270`
- A `post-commit` hook with `setsid sleep 8 &` gave `Unknown`, plus finding 3's damage.
- The same in `pre-push` gave "push was interrupted", no upstream, and the commit on the remote. S4 requires the upstream step after a confirmed success.
- **Fix:** once the group is verified empty, the exit status decides for `commit`, `merge`, `push` and `worktree add`. Incomplete output should fail only reads that parse it.

**5. Major: inherited `GIT_*` variables redirect every operation** *(run)*. `runner.rs:151-157`
- Nothing removes them, and `base_env` can only add. With `GIT_DIR` set in the daemon's environment, `discover(repo)` returned a different repository.
- With `GIT_INDEX_FILE` set, `commit` returned `Ok` and left the real index stale (`MM initial`).
- **Fix:** remove every variable from `git rev-parse --local-env-vars` (and `GIT_CONFIG_PARAMETERS`, `GIT_CONFIG_COUNT`) before applying `base_env`. Test it.

**6. Major: common repository states make all reads, and every commit, fail** *(run)*. `changes.rs:82`, used at `changes.rs:216,401,570`, `lib.rs:313` and `commit.rs:90`
- `git add -A` is fatal on an untracked folder with `git init` and no commits, on one unreadable file, and on a missing `required` filter (LFS not installed). Plain `git status` works in all three.
- In these cases `status` fails. `tree_fingerprint` and a commit of an unrelated file fail too (run for the empty nested repository; the unreadable file was run for the commit).
- The snapshot is also capped at 8 s inside `commit`. A 12 GB unselected sparse file made the commit of `initial` time out at 8.0 s; plain git took 4 ms.
- **Fix:** tolerate per-file failures and list those files without content. Take `status` counts from `git status`. In `commit`, don't snapshot unselected files (compare only the index, the deletions and the selected paths).

**7. Major: reads write into the user's object database and leave garbage when cancelled** *(run)*. `changes.rs:41-85`
- Three `tree_fingerprint` calls that timed out on a 300 MB untracked file left three `tmp_obj_*` files, 402 MB in `.git/objects`.
- Successful reads also store every version of every untracked file as loose objects.
- **Fix:** set `GIT_OBJECT_DIRECTORY` to the snapshot's temporary folder, with the real one in `GIT_ALTERNATE_OBJECT_DIRECTORIES`.

**8. Major: `tree_fingerprint` can block the runtime for ever** *(run)*. `changes.rs:62-75`
- The index is opened and copied with blocking calls, outside any deadline or cancel. With `.git/index` as a FIFO, a 1 s deadline and a cancel at 4 s did nothing. The Tokio worker stayed blocked, and the runtime's timers stopped with it, until I opened the FIFO from outside at 130 s.
- By reading: an index symlinked to `/dev/zero` would fill the temporary folder.
- This breaks requirement 6.
- **Fix:** open with `O_NONBLOCK`, require a regular file, bound the size, and copy in `spawn_blocking` under the deadline.

**9. Major: a directory id is accepted once the directory is deleted** *(run)*. `changes.rs:180-206`
- `ls-files -- dir` matches `dir/a` and `dir/b`, so `dir` passes as a "tracked deletion". Committing the single id `dir` committed both deletions, against S5 ("a directory id is refused").
- `file_diff` on `dir` returned both files mixed together.
- **Fix:** require a listed entry whose path equals the id exactly.

**10. Major: a folder replaced by a file or symlink can't be committed exactly** *(run)*. `changes.rs:169-179`
- The summary lists `dir` (Untracked) and `dir/a` (Deleted). `dir/a` then gives `Invalid("unsafe file ancestor")` in both `file_diff` and `commit`, although it is a tracked deletion.
- Selecting only `dir` silently commits the unselected deletion of `dir/a`.
- **Fix:** treat a path below a non-directory as a tracked deletion if the index or the tree has it. Require the removed paths to be selected, as for renames.

**11. Major: the user's configuration empties or corrupts file diffs** *(run)*. `changes.rs:124-132,424-484`
- With `color.ui` or `color.diff = always`, `file_diff` returned 0 hunks and `truncated: false` for a changed file.
- With `diff.suppressBlankEmpty = true`, blank context lines disappear and every later line number is wrong. `truncated_lines` stays 0.
- **Fix:** add `--no-color` and `-c diff.suppressBlankEmpty=false`, and treat an empty line inside a hunk as context.

**12. Major: push, merge and worktree hooks don't run as the user's git runs them** *(run)*. `runner.rs:155-157`
- `GIT_LITERAL_PATHSPECS=1`, `GIT_OPTIONAL_LOCKS=0` and `LC_ALL=C` reach every hook. A `pre-push` check using `git ls-files -- '*.rs'` refused the push by hand. Through Atrium it matched nothing and the push went through.
- S9 says these hooks run as the user's git runs them.
- **Fix:** set these only on commands that need them, never on `push`, `merge` or `worktree add`.
- **Contract issue:** S5 prescribes `GIT_LITERAL_PATHSPECS=1 git commit`, which has the same effect on `pre-commit` hooks.

**13. Minor: `Ok` from `merge` isn't checked** *(run)*. `merge.rs:99-105`
- With `branch.main.mergeOptions = --no-commit`, `merge` returned `Ok(<old HEAD>)` while `MERGE_HEAD` existed and the change was only staged. It would be shown as `Merged`.
- **Fix:** after exit 0, require no operation in progress and a HEAD that contains `branch_commit`. Otherwise abort and report a failure.

**14. Minor: cancelling before anything ran gives `cleaned: false`** *(run)*. `merge.rs:80-82`, `commit.rs:83-129`
- A cancel 0.5 ms into `merge`, during its revalidation reads, gives `Cancelled { cleaned: false }`. Under S6 the daemon then puts a `MergeResidue` block on an untouched checkout.
- **Fix:** map errors from before the first write to `cleaned: true`.

**15. Minor: a push killed after the spawn isn't always `Unknown`** *(run for `Record`)*. `push.rs:150-161`, `runner.rs:195,223`
- A failed `confirm` returned `Record` while the remote already had the commit. By reading, an error from `wait_exited` or from the output comes back as `Spawn`.
- **Fix:** map every post-spawn error of a push to `Unknown`.
- **Contract issue:** S13 says a failing `confirm` gives `Record`; S4 says a kill after the spawn gives `Unknown`.

**16. Minor: a valueless `mirror` passes** *(run)*. `push.rs:61-71`
- `[remote "origin"] mirror` with no value is true in git, but `config --get` prints an empty string, which is on the accepted list. S4 requires that `mirror` isn't set.
- **Fix:** use `config --type=bool --get`.

**17. Minor: type changes show patch headers as content** *(run)*. `changes.rs:424-484`
- A file replaced by a symlink shows a removed line `-- /dev/null` and an added line `++ b/initial`.
- **Fix:** leave the hunk at a `diff ` line, or count lines from the hunk header.

**18. Minor: a renamed file's diff contradicts its summary** *(run)*. `changes.rs:406-409`
- The summary says Renamed, +1 −1. `file_diff` shows 50 added lines and none removed.
- **Fix:** find the old path in the name-status listing and pass both paths.

**19. Minor: the stderr tail loses its end** *(run)*. `runner.rs:276-279`
- The last 16 KiB are kept, then `cut` trims them from the end to fit the escaped size. A hook whose last line was `FINAL: the reason it failed` lost exactly that line.
- **Fix:** trim from the start.

**20. Minor: an interrupted `intent` leaves a row for ever** *(run)*. `runner.rs:165-168`
- At the deadline the `intent` future is dropped after its row may be durable. Nothing clears it. After a restart it becomes a false `CleanupUnverified` block, though nothing was started.
- **Fix:** let `intent` finish, then `clear` it.

**21. Minor: dropping the future leaves `index.lock` and an open row** *(run)*. `runner.rs:33-39`
- Dropping a commit during `pre-commit` kills at once: `.git/index.lock` stayed and the recorder ended at `intent`. Later commits fail, and `RemoveRoot` stays `Busy` until a restart. The handoff mentions only the row.
- **Fix:** run the supervised part in its own task, and let a drop act as a cancel.

**22. Minor: git can prompt for credentials** *(run, loopback)*. `runner.rs:151-164`
- With a terminal attached, a push to a server answering 401 printed `Username for …` there, then hung until the deadline and gave `Unknown`. Without a terminal it fails at once. S4 says Atrium never prompts.
- **Fix:** set `GIT_TERMINAL_PROMPT=0`.

**23. Minor: `add_worktree` accepts names that aren't local branches** *(run)*. `worktree.rs:79,99-102`
- With only `origin/feature` present, git created a local branch `feature` with tracking. A commit hash gave a detached worktree and `Ok` with `branch: None`. S7 says Atrium creates the branch explicitly.
- **Fix:** require `refs/heads/<branch>` first, and check the returned entry's branch.

**24. Minor (also a contract issue): a failed add leaves a folder nobody can claim** *(run)*. `worktree.rs:90-102`
- After `invalid reference`, the empty leaf stays, and a retry answers "worktree leaf already exists".
- The function creates the leaf itself and refuses one the daemon made. So the daemon can't store the `LeafId` before git runs, and S7's recovery (which acts only on a stored `LeafId`) can't clean up after a crash there.
- **Fix:** remove the leaf on failure if it is still the same empty folder. Settle in a CR who creates the leaf, for example by accepting an empty one owned by the user.

**25. Minor: one non-UTF-8 branch disables the whole repository** *(run)*. `repository.rs:222-225`
- A linked worktree on branch `b\xff` makes `worktrees` fail, so `discover` of the main checkout fails too. By reading, so do add, remove and branch deletion.
- **Fix:** skip and count that entry, or keep it with no branch and a mark.

**26. Minor: `Repo.main` is wrong with `--separate-git-dir`** *(run)*. `repository.rs:150-174`
- `discover` returned the git folder as `main`, and `is_main: false`. By reading, `merge_spec` then refuses with `NotMainWorktree`.
- **Fix:** when `--absolute-git-dir` equals the common dir, use `--show-toplevel`.

**27. Minor: a legal commit starts thousands of processes** *(run)*. `commit.rs:86-88,116-129`
- 1,000 files took 3,009 processes and 7.5 s with an in-memory recorder. With the real one that is about 9,000 durable store calls under the root's write lock.
- **Fix:** validate all paths with one `ls-files` and one `ls-tree` call.

**28. Minor: some tests don't prove their promise**
- `m2s1_git.rs:437` (`s7_unsafe_ancestors_are_refused`) *(run)*: I disabled the owner, mode, no-follow and `..` checks, and the check in `remove_worktree`. All five `s7_` tests still passed. The test asks for branch `main`, which is already checked out, so git refuses anyway. Use a free branch, and assert `Precondition` and that nothing was created.
- `s7_remove_worktree_validates_path_and_ancestors`: never tries an unsafe ancestor.
- `s5_directory_and_gitlink_ids_are_refused`: only an empty untracked folder (see finding 9).
- `s4_hook_rejected_push_fails_without_upstream`: doesn't check `branch.main.remote` or `branch.main.merge`.

**29. Nit: `CommitInfo.author` includes the raw time** *(run)*. `lib.rs:329-332`
- It returns `Test <t@e.invalid> 1797204764 -0300`. Cut it after `>`.

**30. Nit: the handoff's macOS count is wrong.**
- Two tests are Linux-only (`runner.rs:479` and `:511`), so 83 apply there, not 84.

## Requirements

| Item | Status | Evidence |
|---|---|---|
| 1. S4–S7, S9 under 2.39 and current git | not met | Findings 1–4, 9, 10, 12–16, 22–24. I found no option newer than 2.39 by reading; not run there |
| 2. Literal pathspecs, `FileId` checks | partly | `validation.rs:31`, `runner.rs:155`; finding 9 |
| 3. Diffs | partly | `SinceBase`, empty tree, symlinks and the cap work; findings 11, 17, 18 |
| 4. Conflicts listed without hunks | met | `changes.rs:336-359,394-400`; `req4_…` |
| 5. Real index untouched | met for the index | `req5_…`, split and unborn index; but finding 7 |
| 6. Deadlines and cancels | not met | Findings 8, 20, 21 |
| S3 (crate's part) | met | `commit.rs:83,136`, `push.rs:136`, `merge.rs:80-85` |
| S4 | not met | Findings 1, 4, 5, 12, 15, 16, 22 |
| S5 | not met | Findings 3, 4, 6, 9, 10 |
| S6 | not met | Findings 2, 13, 14. Conflict, abort failure and moved tips are correct |
| S7 | partly | Add and remove really ran here, inside a namespace with safe ancestors too; findings 23, 24, 28 |
| S9 | partly | Automatic-safe methods ran no program (`s9_…`); finding 12 |
| S13 | partly | Order correct on a natural exit, cancel, deadline, failed confirm and failed spawn; findings 20, 21 |
| S14 | partly | Budgets and counts hold; findings 19, 25 |
| S18 | met | `changes.rs:95-107`; both `s18_` tests |

## Earlier findings

None (round 1).

## Checked and fine

- **Suite:** 85 passed, 0 ignored, run twice. `clippy -D warnings`, `fmt --check` and `git diff --check` are clean.
- **Stubs:** all 40 keep their names; none is ignored.
- **Scope:** against `dev`, only `crates/atrium-git`, its `Cargo.lock` entry, the handoff and the change requests differ, besides the host primitives. No frozen declaration changed, and there is no `unsafe`.
- **Host primitives** are used as CR-29 and CR-33 say.
- **Runner:** input and both outputs are handled together, so I found no deadlock. A 77 MB patch was cut with an exact count (53,912 + 6,946,088 = 7,000,000 lines).
- **Pushes** to local `file://` remotes: argv, `pushurl`, a single rewrite, chained rewrites and rejecting hooks behave as promised. A non-ASCII rewrite base expanded correctly.
- **Split index:** repeated fingerprints left no extra `sharedindex` files.
- **Sparse checkouts:** status and commit work.
- **A file inside a nested repository** is refused, with `cleaned: true`.
- **A failed hook with a folder replaced by a file** restores the index correctly.
- **Not run:** git 2.39, macOS, and the daemon's parts of S3, S7, S9 and S13.
