# issue70-symbolic-refs handoff

All five points of the brief are done, with one change that the orchestrator agreed to: a push whose tracking ref is already symbolic is refused before it starts (see "Push"). No public signature, contract or argv of S4 changed. Reworked after review rounds 1 to 5.

## What each place did and does

"Other" is the branch that the symbolic ref points to.

| Place | Before | Now |
|---|---|---|
| `delete_branch` | Deleted other, and said `Ok` | `Precondition`, nothing changed. Deletes with `update-ref --no-deref -d <ref> <tip>` |
| `delete_branch`, the ref turns symbolic after the check | Deleted other | Only the named ref can go. If other is at a different commit, git refuses |
| `delete_branch`, proof that the branch is gone | Any failure of `rev-parse` counted as gone | `symbolic-ref`, then `update-ref --stdin` with `verify <ref>`, which exits 0 only if the ref doesn't exist. Anything else is `Unknown`, with git's reason |
| `create_branch` | `git branch` followed a dangling ref, created other, and said `Ok` | `Precondition`. Creates with `update-ref --no-deref -m … <ref> <commit> ""`, which fails if the ref exists |
| `add_worktree` | Made the worktree on other, then answered `Unknown` and left it there | `Precondition` before git runs; the leaf stays empty |
| `push_spec`, `push` | Moved other (`dev` in the issue) | `Precondition` in the preview, and again right before git starts; nothing is pushed |
| Upstream step of `push` | Wrote the config first, then the ref without an expected value | The ref first, with `--no-deref` and the value the push saw, then the config. If the ref can't be written: `upstream_set: false`, config untouched |

A ref that git can't read is a `Precondition` in all of these. It names the ref and points to `git fsck`.

**Checked, no change needed:** `worktree remove` writes no branch. `commit` and `merge` write through `HEAD`. If `HEAD` goes through a symbolic branch, git names the branch at its end, and so do `branch`, `worktrees`, the merge blockers and "branch is checked out". What is shown and what moves are the same branch (`a_checkout_through_a_symbolic_branch_goes_by_the_real_one`).

## Push
Git 2.56.1 writes a tracking ref itself as part of `git push <url>`, and follows a symbolic one. 2.39.5 doesn't. I read the rule in the 2.56.1 source (`repo_remote_for_push_tracking`, `remote.c`) and tried it: git takes the only remote with that push URL, and the ref that its fetch refspec names.

- **Remotes that matter:** the chosen one, and any other with the same push URL, compared as bytes. Only their refs are looked at: `refs/remotes/<remote>/<branch>`, and every ref that one of their fetch refspecs maps the branch to. `refs/remotes/<remote>/HEAD` causes no refusal.
- **Broader than git in one case:** if two remotes have the URL, git 2.56.1 writes no tracking ref, and a symbolic one is still refused. I know the rule of only two versions, so the code doesn't count on it.
- **Negative refspecs** don't stop git 2.56.1 from writing the ref when it pushes to a URL (tried), so refusing a symbolic one there is needed.
- **After an ordinary push** the ref may already be at the pushed commit. A direct ref there is accepted as it is.

## Rework round 1 (`docs/agents/reviews/issue70-neon-r1.md`)
Findings 1 to 4 are correct and fixed.

1. **Errors about other remotes:** a remote is first matched by name or push URL, and then its refs are checked. Every error on the way is returned. Refs of other remotes are never asked about.
2. **Message length:** ref names and targets are cut to a quarter of `MAX_TEXT_BYTES`, git's text to its last half, both counted as JSON with S14's `cut` and `cut_tail`. The advice always stays.
3. **Non-UTF-8 URLs:** compared as bytes. The same went wrong for a remote's name, a fetch refspec and an `insteadOf` value that aren't UTF-8; these are bytes now too.
4. **`--` before the ref** in `symbolic-ref`.

The four older bugs:
- **`HEAD` as a branch:** refused in `check_branch`, so for `create_branch`, `add_worktree`, `delete_branch`, merge, push and pull request. A branch of that name can't be pushed, merged or deleted through Atrium any more. Git itself makes none.
- **`head()`:** an error other than git's own failure is returned.
- **`required_filters`:** only exit 1 means "none". Before, a commit went through after a failed lookup.
- **Empty `insteadOf`: not a bug, the refusal stays.** Both git versions put its base before every URL (`x:file:///…`), so the push wouldn't go to the previewed URL, and S4 asks for this refusal. The exception is an entry whose base is empty as well, which changes nothing and is still refused, as S4 says. A new test shows what git does.

### Where an error can still be taken for "no"
I went through every `let Err … else`, `is_ok_and`, `.ok()`, `is_ok()`, `unwrap_or*`, `optional` and broad `Failed { .. }` match in `src/`.

- **Two more fixed:** the promisor question (`fetch_missing`) and `core.worktree` in `worktrees` accepted any failure. Now only exit 1 does.
- **Git checks again as it writes:** `create_branch`'s "already exists", `push_spec`'s `remote_tip`, and the look at the tracking ref after a push.
- **Only a display:** the author, whether `gh` is installed, commits ahead, the upstream, counts and file sizes.
- **Ends in an error or the careful answer:** the merge base; the proofs after `create_branch`, `commit`, `merge` and `add_worktree`; `cleaned`; `upstream_set`; `remove_empty_leaf` ("not removed"); the missing-filter check ("uncertain").
- **The legacy-remote check** in `push_spec`: where the file can't be looked at (no permission, a symlink loop), `rev-parse --git-path` has failed already (tried).
- **`operation`** (merge, rebase and the like in progress) used `Path::exists`, so a state file that couldn't be looked at counted as none, also for `cleaned`. Now only `NotFound` does. Fixed by the orchestrator, with `a_state_file_that_cannot_be_followed_is_not_taken_for_none`.
- **Four more that lead to no write, deletion or success** (review round 2): the `canonicalize` of a separate git folder in `worktrees`, `DiffFile.symlink`, the list of conflicts in `merge`, and the read-only snapshots.
- **`head`** still uses `show-ref`, but a malformed branch fails earlier, in `symbolic-ref`. `git commit` refuses such a `HEAD` too (tried with both versions).

## `update-ref` instead of `git branch`
- **The same, tested:** the reflog entry, no tracking config under `autoSetupMerge=always`, a conflict with a folder of refs (`Failed`), refused names, and the time limit in `runner.rs`.
- **Different:** the name `HEAD` gives `Invalid` (was `Failed`), and git's own error texts differ.

## Shared change
`tests/round3.rs`, agreed with the orchestrator: two wrapper patterns matched the old argv. Names and assertions are unchanged. With the old code both tests fail, because the new patterns don't fire there, so neither can pass without its wrapper.

## Verification
Linux, Rust 1.99.1, `--offline --locked`.

- `cargo fmt --all`, clippy for `atrium-git` (`--all-targets -- -D warnings`) and `cargo check -p atrium-daemon`: clean.
- **Git 2.56.1: 259 passed, 0 failed, 0 ignored.** Unit 35, audit 10, edge_cases 21, issue70 31, m2s1_git 40, reaper 1, round2 28, round3 23, round4 32, round5 6, round6 10, round7 3, table 19. (Cargo's lines add up to 260: one `round2` test runs itself again in a child process.)
- Four fixes of the orchestrator came after these two runs, with their tests, which haven't run on 2.39.5: `operation`; settings of what git doesn't take for a remote (round 2); and settings in a section without a name, which git reads as those of a remote named `.fetch`, `.url` or `.pushurl` (round 3: such a remote's refspec could still move another branch, and a push URL of that name went to another repository, on `dev` too); and a push URL of another remote that has a line break (rounds 4 and 5; the first URL is compared whole, but git gives no way to tell where the later ones end, so a later one with a line equal to the push URL still refuses the push). With them, 264 passed on git 2.56.1.
- **Git 2.39.5: the same 259 passed.** Built from the tag `v2.39.5` of github.com/git/git in a temporary folder, without curl, OpenSSL, Perl or gettext, and removed afterwards.
- **Round 1's 15 new tests with the code of `d06288ef`** (a copy, git 2.56.1): 14 fail. The one that passes is the `insteadOf` test, which comes with no fix.
- **The first 16 tests with `dev`'s `src/`:** 12 failed; the other 4 cover ordinary behaviour.
- A test stops at its first failing case, so later cases in the same test weren't seen failing. In round 1 that concerns the refspec and `insteadOf` rows of `other_settings_that_are_not_utf8_do_not_stop_a_push`, and the later rows of `an_error_about_another_remote_stops_the_push`.

Options relied on, all run with 2.39.5: `update-ref --no-deref`, `-d`, `-m`, an empty old value, `--stdin` with `option no-deref` and `verify`; `symbolic-ref --quiet --`; `remote get-url --push --all --`.

## Not covered
- **The tracking ref becomes symbolic while `git push` runs:** newer git writes through it. Not worked around, as agreed.
- **A server that reports another ref name** (a `proc-receive` hook): newer git then updates the tracking ref of that name. Atrium can't know it before the push.
- **The remote's own refs:** if the branch is symbolic in the remote repository, the remote decides what moves.
- **A dangling ref that appears between `create_branch`'s check and its write:** git 2.39.5 replaces that ref and Atrium says `Ok`; 2.56.1 refuses. The branch it points to isn't created in either.
- **Config after the ref:** if the ref was written and a config write fails, the answer is `upstream_set: false` with the ref at the pushed commit.
- macOS and the reftable format weren't run.
