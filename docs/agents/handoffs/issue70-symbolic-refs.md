# issue70-symbolic-refs handoff

All five points of the brief are done, with one change that the orchestrator agreed to: a push whose tracking ref is already symbolic is refused before it starts (see "Push"). No public signature, contract or argv of S4 changed. Not committed.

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

- **Looked at before the push:** `refs/remotes/<remote>/<branch>`, and every ref that a fetch refspec of the chosen remote, or of another remote with the same push URL, maps the branch to. `refs/remotes/<remote>/HEAD` causes no refusal.
- **Broader than git:** with two other remotes of that URL, or a negative refspec, git may write none of these refs, and a symbolic one is still refused.
- **After an ordinary push** the ref may already be at the pushed commit. A direct ref there is accepted as it is.

## `optional` (a failure taken for "no")
- **Now an error:** the four config questions of `push_spec` (the branch's remote, `mirror`, remote names, `insteadOf`). Only exit 1 means "not set". Before, a failing git skipped these guards.
- **Left, git checks again as it writes:** `create_branch`'s "already exists" and `push_spec`'s `remote_tip`.
- **Left, only leaves something out of a display:** the author, the count of commits ahead, the upstream, and the promisor question.
- **Left, already ends in an error:** the merge base.
- **`head`** still uses `show-ref`, but a malformed branch fails earlier, in `symbolic-ref`. `git commit` refuses such a `HEAD` too (tried with both versions).

## `update-ref` instead of `git branch`
- **The same, tested:** the reflog entry, no tracking config under `autoSetupMerge=always`, a conflict with a folder of refs (`Failed`), refused names, and the time limit in `runner.rs`.
- **Different:** the name `HEAD` gives `Invalid` (was `Failed`), and git's own error texts differ.

## Shared change
`tests/round3.rs`, agreed with the orchestrator: two wrapper patterns matched the old argv. Names and assertions are unchanged. With the old code both tests fail, because the new patterns don't fire there, so neither can pass without its wrapper.

## Verification
Linux, Rust 1.99.1, `--offline --locked`.

- `cargo fmt --all -- --check`, clippy for `atrium-git` (`--all-targets -- -D warnings`) and `cargo check -p atrium-daemon`: clean.
- **Git 2.56.1: 244 passed, 0 failed, 0 ignored.** Unit 35, audit 10, edge_cases 21, issue70 16, m2s1_git 40, reaper 1, round2 28, round3 23, round4 32, round5 6, round6 10, round7 3, table 19.
- **Git 2.39.5: the same 244 passed.** Built from the tag `v2.39.5` of github.com/git/git in a temporary folder, without curl, OpenSSL, Perl or gettext, and removed afterwards.
- **`tests/issue70.rs` with the old `src/`** (a copy, git 2.56.1): 12 of 16 fail. The four that pass cover ordinary behaviour: deletion, creation, push, and `HEAD` through a symbolic branch. Each failing test stops at its first failing case, so later cases in the same test weren't seen failing.

Options relied on, all run with 2.39.5: `update-ref --no-deref`, `-d`, `-m`, an empty old value, `--stdin` with `option no-deref` and `verify`; `symbolic-ref --quiet`; `remote get-url --push --all`.

## Not covered
- **The tracking ref becomes symbolic while `git push` runs:** newer git writes through it. Not worked around, as agreed.
- **A server that reports another ref name** (a `proc-receive` hook): newer git then updates the tracking ref of that name. Atrium can't know it before the push.
- **The remote's own refs:** if the branch is symbolic in the remote repository, the remote decides what moves.
- **A dangling ref that appears between `create_branch`'s check and its write:** git 2.39.5 replaces that ref and Atrium says `Ok`; 2.56.1 refuses. The branch it points to isn't created in either.
- **Config after the ref:** if the ref was written and a config write fails, the answer is `upstream_set: false` with the ref at the pushed commit.
- macOS and the reftable format weren't run.
