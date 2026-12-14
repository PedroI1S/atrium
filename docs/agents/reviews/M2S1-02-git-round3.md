<!-- Reviewer: Claude Opus 5.5, read-only, on the real host. Round 3 = agent/sol/M2S1-02-git a310b3b. 2026-12-14. -->

# M2S1-02-git review, round 3

Reviewed at `a310b3b`, crate diff `ced64ae..HEAD`. Reviewer: Claude Opus 5.5.

## Verdict

**Request changes: 5 Major, 8 Minor, 4 Nit.** The round-2 fixes do what they were written for, and 13 of those 19 findings are fully closed. As in earlier rounds, most new defects come from the fixes:

- **File diff (most urgent):** the new patch filter shows an empty diff for every file with a space in its name. It also drops changed lines that look like patch headers (findings 1 and 2).
- **Commit:** it can still return an agent's commit as the user's, this time on exit 0. CR-38's own rule allows it (3).
- **Worktree:** a failing `post-checkout` hook, such as Git LFS without `git-lfs` installed, now makes every creation fail and leaves a complete worktree behind (4).
- **Snapshot fallback:** one unreadable file makes every deleted file show zero lines and an empty diff (5).

**Before and after the reboot:**
- I reproduced findings 1 to 11 and 13 to 15 before the reboot.
- Afterwards I rewrote a smaller set and confirmed 1 to 11 and 13 again. I also reproduced 12 again and found its cause.
- The suite, clippy, fmt, the mutations, the older reproductions and findings 14 and 15 were run only before the reboot.
- Not run: git 2.39 and macOS.

## Findings

Paths are under `crates/atrium-git/`. "Run" means reproduced against this code. "Timed" means a wrapper around `git` placed the other process's action at the race point.

**1. Major: files with a space in their name show an empty diff** *(run)*. `src/changes.rs:904-926`, `src/runner.rs:71-88`
- Git ends the `---` and `+++` lines with a tab when the path contains a space. `patch_path` keeps that tab, so the path never matches and every hunk is dropped.
- `my file` (modified), `new file` (untracked) and a rename to `my dir/c d.txt` all returned no hunks and `truncated: false`. The summary shows `+1 −1` for the modified file.
- `diff.noprefix=true` or a custom `diff.dstPrefix` empties the diff of every file, because the code always cuts two characters.
- This worked in round 2.
- **Fix:**
  - Strip one trailing tab from an unquoted header path.
  - Pass `--src-prefix=a/ --dst-prefix=b/`. I checked that this overrides `diff.noprefix`.
  - Test a path with a space, and both settings.

**2. Major: changed lines that look like patch headers disappear from the diff** *(run)*. `src/changes.rs:905-918`, `src/runner.rs:76-87`
- `--- ` and `+++ ` are treated as headers even inside a hunk.
- **Removed SQL, Lua or Haskell comment:** the line `-- old` is printed as `--- old` and skipped. The user sees the diff without it, and later line numbers are wrong.
- **Added line `++ i;`:** it ends the section. The following added lines `B` and `d` were missing too.
- A file with 40,000 removed `-- …` lines returned one line, with `truncated: false` and `truncated_lines: 40000`.
- This breaks requirement 3: the diff silently hides changes.
- **Fix:** accept headers only between `diff ` and the first `@@`. Inside a hunk, use the line counts in `@@` to know where it ends. Do the same in the streaming counter.

**3. Major (also a contract issue): `commit` can still return an agent's commit as the user's** *(run, timed)*. `src/commit.rs:253-301`
- An agent commits after the second HEAD check but before `git commit` reads HEAD. Our commit then lands on top of the agent's, with exit 0.
- The code returns the child of `expected_head`, which is the agent's commit: `Ok(2acc38d… "agent commit")`, while ours is `12483ff`.
- CR-38 in S5 says "on exit 0 that is the child of `expected_head`". That rule can't tell the two apart, and it contradicts the sentence before it ("`Ok` names a commit that this operation made").
- **Fix:**
  - On exit 0, take the hash from git's own summary line (`[main 12483ff] …`) and resolve it.
  - If its parent isn't `expected_head`, answer `Unknown` and say that the commit landed on top of another one.
  - If the output was lost because a pipe stayed open, use the proof for interrupted commits.
  - Change S5 to match.

**4. Major: a failing `post-checkout` hook makes `add_worktree` fail and leaves a complete worktree** *(run)*. `src/worktree.rs:224-247`, `src/outcome.rs:13-19`
- `git worktree add` exits with the hook's status, after the worktree is complete.
- With a hook like Git LFS's when `git-lfs` is missing (exit 2), Atrium returns `Failed`. The folder, its registration and the checked-out branch all stay.
- `remove_empty_leaf` can't clean it up, and trying again is refused. In such a repository, Atrium can't create any worktree.
- In round 2 this returned `Ok`. S7 asks only that the registered worktree is complete, and it is.
- **Fix:** accept a nonzero exit when the completeness proof holds. That is safe here, because the leaf was empty and unregistered just before git ran. Alternatively, remove the worktree before reporting failure.

**5. Major: one unreadable file makes every deleted file look empty and costs two processes per deletion** *(run)*. `src/changes.rs:206-216,243-333`
- Deleted paths are first removed from the private index, then offered again to `git add` in the fallback. Git answers "did not match any files", so each one is isolated and marked unavailable.
- With 200 deleted files and one unreadable file:
  - Every deletion shows `+0 −0`, and its diff is empty.
  - The read starts 416 processes.
- Without the unreadable file, the same deletions show their two removed lines.
- Many unreadable files are also costly: 400 of them took 826 processes and 3.0 s with an in-memory recorder.
- **Fix:**
  - Leave the deleted paths out of the fallback list.
  - After `add --ignore-errors`, list only what is still missing with `ls-files --others --modified` on the private index. Split further only after a fatal error (exit 128).

**6. Minor: files that weren't deleted are shown as deleted** *(run)*. `src/changes.rs:193-216`
- `ls-files --deleted` lists every path that can't be examined, and the code removes them all from the private index.
- **Unreadable folder:** `d/x` is listed as Deleted, −1. `git status` doesn't report it as changed.
- **File marked `assume-unchanged` and removed:** listed as Deleted, while `git status` shows nothing.
- The unreadable-folder case is new in this round.
- **Fix:** remove a path only if `lstat` says it doesn't exist (or a parent isn't a folder) and it isn't marked `assume-unchanged`.

**7. Minor: merging a branch that is already merged answers `Unknown`** *(run)*. `src/merge.rs:33-72,100-127`
- The preview for `NoFf` has no blocker. Git says "Already up to date" with exit 0, and Atrium answers `Unknown("merge did not complete")`.
- This happens every time, with no race.
- **Fix:** add the blocker "the branch is already merged", and test it.

**8. Minor (contract issue): a merge is `Unknown` when a hook commits on top of it** *(run)*. `src/merge.rs:102-126`
- With a `post-merge` hook that commits a version bump, git exits 0 and the merge is in the history. Atrium answers `Unknown`.
- S6 requires HEAD to be the merge itself, while S5 accepts the same situation for a commit.
- **Fix:** on exit 0, accept the merge with exactly those two parents anywhere on the first-parent path to HEAD, and say so in S6.

**9. Minor: an interrupted commit is `Unknown` if git tidied the message** *(run)*. `src/commit.rs:290-299`
- The message is compared with the text as sent, but git removes trailing spaces, carriage returns and repeated blank lines.
- A cancel during `post-commit` gave `Ok` for `msg`, but `Unknown` for `"Title  \n\n\nBody"`, for a message with CRLF and for one that starts with a blank line. All of them had landed.
- `log.showSignature` with a signed commit, or `i18n.logOutputEncoding=latin1` with a non-ASCII message, gives `Unknown` too. A selected non-UTF-8 path does the same, because the path list is read as text.
- A `commit-msg` hook that adds a trailer also gives `Unknown`. That follows the contract's wording.
- **Fix:**
  - Compare after `git stripspace` on both sides.
  - Read the message with `--no-show-signature --encoding=UTF-8`.
  - Read the paths as bytes.

**10. Minor: `HeadMoved` leaves Atrium's intent-to-add entry in the index** *(run, timed)*. `src/commit.rs:309-312`
- An agent commits while Atrium runs `add --intent-to-add`. The answer is correctly `HeadMoved`, but ` A new` stays in the user's index.
- S5 says "On failure: the intent-to-add entries Atrium added are removed". Round 2's finding 1 already showed this entry.
- **Fix:** if `git commit` was never started, remove those entries that are still intent-to-add.

**11. Minor: worktrees of a `--separate-git-dir` repository can't be created or removed any more** *(run)*. `src/worktree.rs:236-247,266`, `src/repository.rs:276-306`
- `discover` now refuses such a linked worktree. `add_worktree` uses it as proof, and `remove_worktree` uses it as a check.
- Creation makes a complete worktree and then answers "created worktree not registered on requested branch". Removal fails with "main checkout unavailable".
- **Fix:** in both functions, compare the common dir and the branch with `rev-parse` directly, because the caller already has the right `Repo`.

**12. Minor: the new unit tests fail at random** *(run)*. `src/worktree.rs:318-325`, `src/runner.rs:942-1000`
- `leader_exit_still_terminates_descendants_before_clear` makes the whole test process a subreaper for a while. The new worktree tests run in the same process.
- Orphans of their git commands are then adopted by a process that never reaps them. The group doesn't empty in 2 s, and the recorder panics with "did not empty after SIGKILL".
- Six copies of the unit binary at once: 6 failures in 30 runs, and 3 in 48 before the reboot. One more happened in a single suite run during my mutations.
- With that test skipped: 0 in 30.
- **Fix:** move the subreaper test to its own test binary, or run it in a child process as the FIFO test does.

**13. Minor: committing a file inside a folder that replaced a file also commits the old file's deletion** *(run)*. `src/commit.rs:88-99`
- `initial` was replaced by a folder `initial/`. Selecting only `initial/x` committed `D initial` and `A initial/x`.
- S5 says the commit contains exactly the selected files. The opposite case, a folder replaced by a file, is already refused.
- **Fix:** refuse when a parent of a selected path is a tracked file that isn't selected.

**14. Nit: two checks aren't proved by their tests** *(run: each mutation left the suite passing)*
- **Merge: "HEAD is on `into`" removed.** `merge_checks_checkout_and_exact_parents` uses `NoFf`, where the parent check fails first. Use `FfOnly` with a switch to the other branch. The code itself handles that case correctly.
- **Removal of an inherited `GIT_ICASE_PATHSPECS` dropped.** `inherited_pathspec_controls_do_not_reach_hooks` sets the variables only in the base environment, which has its own filter.

**15. Nit: a missing main checkout gives a misleading error** *(run)*. `src/repository.rs:287-289`
- If a submodule's folder was deleted, `discover` from its linked worktree answers `Spawn(No such file or directory)`, meaning "couldn't start git".
- **Fix:** use the same `Precondition` as for the unknown main checkout.

**16. Nit (contract issue): S5's command line no longer matches the code**
- S5 says `git commit --only -F - -- <paths>`. The code runs `--pathspec-file-nul --pathspec-from-file=<temporary file>`, which is the right choice for large selections.
- **Fix:** update S5.

**17. Nit (contract issue): S5's proof after an interruption should define "the requested message"**
- It should say "after git's own cleanup", and say that a hook that changes the message or adds files makes the answer `Unknown`. See finding 9.

## What you asked me to look at

| Area | Result |
|---|---|
| `outcome.rs`, `run_write` | The table is right. The proofs given to it are wrong in 3, and too strict in 4, 8 and 9. Commit-msg hooks, amending hooks and signed commits give `Ok` when not interrupted. |
| `update-index --force-remove` | Solves the argument limit and the symlink case. It removes too much (6). |
| Splitting the list | One bad file among 4,000: 38 processes, 0.66 s. Wrong with deletions (5). |
| Promisor fetch | One fetch, then none. It added only one pack with its `.idx`, `.rev` and `.promisor` files. No automatic-safe method calls it, so S9 holds. |
| Detached `intent` finisher | Answers at the deadline (301 ms for 300 ms). The row is cleared later, with no process started. |
| Main-checkout correction | Right for submodules, also with `extensions.worktreeConfig`. Side effects in 11 and 15. |
| CR-38 wording | Wrong in S5 (3), too narrow in S6 (8), and unclear or outdated in S5 (16, 17). The S4, S7, S9, S13 and §3.5 text is consistent. |

## Requirements

| Item | Status | Evidence |
|---|---|---|
| S3 | Met | Earlier HEAD moves are refused; drop rule documented |
| S4 | Met | URL, mirror and interrupted-push cases re-run |
| S5 | **Not met** | 3, 9, 10, 13 |
| S6 | Partial | No false `Ok` found; 7 and 8 report successes or no-ops as `Unknown` |
| S7 | **Not met** | 4, 11; unsafe folders are still refused |
| S9 | Met | Hook environment and inherited variables checked |
| S13 | Met | No process left; rows closed |
| Req. 1 | Partial | Follows from S5 to S7; git 2.39 not run |
| Req. 2 | Met | Literal paths, including non-UTF-8 |
| Req. 3 | **Not met** | 1, 2, 5, 6 |
| Req. 4 | Met | Conflicts listed, no hunks |
| Req. 5 | Met | Real index untouched |
| Req. 6 | Met, with a cost in 5 | Deadline and cancel answered in time |

## Earlier findings

**Round 2:**
1. Fixed for both reported cases. A third race remains (3), and so does the leftover entry (10).
2. Fixed. All three reported cases now give an error or `Unknown`. The new proof is too strict (8).
3. Fixed. Stale and killed worktrees are refused. The fix introduced 4 and 11.
4. Fixed. 25,000 unselected deletions and the symlink cases now commit.
5. **Partly fixed.** See 5.
6. Fixed.
7. Fixed.
8. Fixed. The hook's message is kept.
9. Fixed.
10. Fixed (documentation, as settled).
11. Fixed. No folder left after 40 dropped reads.
12. Fixed for submodules; a clear refusal otherwise. Side effect in 11.
13. Fixed.
14. Fixed.
15. Fixed for the reported case. The fix introduced 1 and 2.
16. Fixed. I repeated 12 of its mutations, and each now fails a test.
17. Fixed. Its test is incomplete (14).
18. Fixed in the contract, except for the wording in 3, 8, 16 and 17.
19. Fixed.

**Round 1:** I re-ran its first reproduction set except the FIFO one, and nothing has regressed there. Its findings 6, 10 and 26, left partly fixed in round 2, now pass their original reproductions. The FIFO case is covered by its test, which now fails cleanly without the fix.

## Checked and fine

- **Suite (before the reboot):** 145 passed, 0 ignored. Clippy, fmt and the whitespace check are clean.
- **Mutations:** 16 run, 14 caught. The other two are in finding 14.
- **Scope:** the worker's changes stay in the crate and its handoff.
- **Also sampled:** names with tabs, quotes and accents, relative alternates, skip-worktree, 1,000 long paths, commit during a conflict, a foreign `index.lock`, a failing `post-merge` hook, and a cancelled `add_worktree`.
- **Cleanup:** no tracked file changed. My scratch folder, build folder and processes are gone, so the reproductions no longer exist; the cases above describe what each one did.
