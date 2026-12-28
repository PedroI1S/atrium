# issue68-ownership-marks review, round 1 (Claude Sonnet)

Reviewed by a fresh, read-only Claude Sonnet subagent, because Gemini's quota is used up: the exception to the pairing rule in D-P016.

## Verdict

**request changes**

## Findings

### 1. With the worktree's folder already gone, the branch can never be deleted

`crates/atrium-git/src/branch.rs:281-287`, with `crates/atrium-git/src/worktree.rs:282`.

- **State:** an `Owned` worktree whose folder the user deleted by hand (`rm -rf`). Git still has its registration, listed as `prunable` with its `branch` line (`s7_never_prunes` in `tests/m2s1_git.rs:658` shows that such an entry stays listed).
- **Call:** `remove_worktree` answers `Ok` without git, as it should. Then `delete_branch(.., Some(tip), if_merged, mark)` with `IfMerged` or `Force`.
- **Wrong result:** the stale entry counts as a checkout, so the answer is `Precondition("branch is checked out")`. Atrium never prunes, so every retry answers the same until the user runs `git worktree prune`. The text says neither that nor where the branch is checked out. S7's Test asks for the opposite: "with the folder already gone, `IfMerged` and `Force` still delete the branch by its own rule". No test here covers it.
- **Fix:** don't count Atrium's own gone registration as a checkout. The branch's mark and the worktree's mark are the same `WorktreeId`, so it can be recognised: a `prunable` entry, nothing at its path, and `<common dir>/worktrees/<name>/atrium` holding this mark. A folder that was moved by hand looks the same, so the orchestrator should settle that case. The other way, letting `remove_worktree` remove its own registration with git, needs a contract change ("Ok, and no git"). In either case add the test, and keep `checked out` for every other entry.

### 2. The sentence that says what was left is dropped for the usual failure

`crates/atrium-git/src/branch.rs:27-35` (`left`), used at `180`, `195-202`, `321-325`, `338-351`.

- **State and call:** `create_branch` where the mark can't be written and `update-ref -d` then fails (the last case of `a_branch_that_cannot_be_marked_is_taken_back_or_named`). Or `delete_branch` with a `refs/heads/mine.lock` present (`a_deletion_that_fails_halfway_says_what_it_left`).
- **Wrong result:** for `Failed`, `Timeout` and `Cancelled`, `left` never reads `what`. The answer is `Failed { cleaned: false }` with only git's stderr about a lock. It doesn't name the branch, say that it was made, that it lost Atrium's mark, or that it is now the user's. The brief says `create_branch` "takes back the branch it has just made, or says that it couldn't", and S7 says the branch then "stays and is the user's". Both tests check only `cleaned: false`, so "or named" and "says what it left" are not tested.
- **Fix:** for `Failed`, put `what` at the end of `stderr_tail` (the end is what survives the cut). `Timeout` and `Cancelled` carry no text, so either answer `Unknown(what + reason)` where the contract allows it, or say in the handoff that the daemon must write that sentence for `cleaned: false`. Assert the text in both tests.

### 3. `IfMerged` with the main checkout on the branch is an error, not `NotMerged`

`crates/atrium-git/src/branch.rs:281-287` and `385-387`.

- **State:** Atrium's branch, its worktree removed, and the user has checked it out in the main checkout.
- **Call:** `delete_branch(.., Some(tip), true, mark)`.
- **Wrong result:** `Precondition("branch is checked out")`, so the daemon marks the worktree `Failed`. S7 says of `IfMerged`: "If that is none or the same one, it is `NotMerged`", and then the record goes (see the second question below). `into == branch` in `is_merged` can never be true, because the check at 281-284 has already refused every entry with that branch, the main one included. The doc comment on `is_merged` promises a result that isn't produced. The test (`tests/issue68.rs:1022-1026`) only asserts "not `Deleted`", so it passes for either answer and nothing fails if the comparison is removed.
- **Fix:** when `if_merged`, leave the main checkout (the first entry) out of the "checked out" refusal. Linked worktrees still refuse, the tip is still compared, and `is_merged` then answers `false` for the same branch. With `Force` the refusal stays. Assert `NotMerged` for both the direct and the symbolic case.

### 4. A branch name that clashes with a folder of refs is neither `Missing` nor `cleaned`

`crates/atrium-git/src/branch.rs:66-80` (`branch_exists`) and `176-180`.

`prove_absent` locks the ref with `update-ref --stdin verify`. Git's files backend can't do that for `mine` while `refs/heads/mine/sub` exists, nor for `dev/inside` while `dev` is a branch. This is read from how git locks refs; I ran no git here.

- **Delete:** Atrium's `mine` was deleted or renamed and `mine/sub` exists (`git branch -m mine mine/sub`). `delete_branch("mine", ..)` answers `Precondition("can't tell whether refs/heads/mine exists ... check with git fsck")` instead of `Missing`. No ref has that name, and S7 says there is then nothing to delete. The worktree stays `Failed` over a healthy repository.
- **Create:** `create_branch("dev/inside")` with a branch `dev`. `update-ref` fails, `prove_absent` fails too, and the answer is `Failed { cleaned: false }` although nothing changed. By the handoff the daemon would then tell the user that the branch may be there and is theirs. `dev` answered `cleaned: false` here too, but this change now claims to tell the two apart. `names_that_git_branch_refuses_stay_refused` (`tests/issue70.rs:331`) accepts any `Failed`.
- **Fix:** where the lock can't be taken because of a name clash, settle it by listing: `for-each-ref` (or `show-ref`) shows that no ref has exactly this name and that `name/...` or a prefix of the name is a ref, which by itself rules the name out. A broken or unreadable ref must still not count as missing. Add both cases to the tests, with `cleaned: true` for the creation.

### 5. Error texts that are untrue when the look after a commit or merge is refused

`crates/atrium-git/src/merge.rs:129` and `crates/atrium-git/src/commit.rs:453-456`.

- **State:** git commit or merge ends with 0, then the daemon refuses the processes that verify it (the closed state; the test reaches this and only matches `Unknown(_)`).
- **Wrong result:** merge says "merge did not complete", although git completed it. Commit says "HEAD moved without proof of our commit", although HEAD was never read. `Unknown` itself is right.
- **Fix:** when the look itself failed, say so: for example "git finished the merge, but Atrium couldn't check the result; look at the history before trying again", and the same for a commit.

## Questions about the contract

1. **A commit or merge that ended with 0 and whose check is refused.** §3.5's `Cancelled { cleaned }` is about `start` refusing, and `cleaned: false` would be literally possible. S5 ("Otherwise ... the proof below is needed", else `Unknown`), S6 ("If git ended well and this doesn't hold, the answer is `Unknown`") and S13 (a landed write is the success that can be proved) are the specific rules. `Unknown` is right and the code agrees; only the texts are wrong (finding 5).
2. **The main checkout on the branch.** S7's order puts "checked out nowhere" before "merged", but the `IfMerged` bullet says the same branch is `NotMerged`, and the record bullet and the Test ("keeps the branch ... also through a symbolic one") go with it. Read as a whole, the specific sentence must be reachable: for `IfMerged`, the main checkout's own branch is `NotMerged`, and "checked out" refuses it only for `Force` and for linked worktrees. The code disagrees, and its comparison for the same branch is never reached (finding 3). A one-line clarification in S7 would help.
3. **A check whose `start` is refused.** The contract names no status. It asks for no process and `clear`. §3.5's "`Hold` is right for every run" is about `may_start`, which `start` can't answer for. `Cancelled` is consistent with a stop, and the code does it with one `clear`. No change needed.

## Already on dev

- `delete_branch` takes "checked out" from `worktree list`'s `branch` line. A worktree that is rebasing or bisecting the branch is listed as detached, so the branch can be deleted from under it. Git's own `branch -d` refuses this.
- A `git worktree remove` that git refuses because of changes answers `Failed { cleaned: false }`, although nothing changed.

## Checked and fine

- `start`: every git and check process is spawned inside it; the closure keeps the child whatever the answer; a refusal clears the row once; upstream setup passes `cleanup: false`. In the check runner it runs under the state lock, which the handoff tells the daemon.
- Commit, merge, worktree add and push still run or honestly skip what they owe after a mid-method refusal.
- Worktree mark: written as a new file and published without replacing; read without following links, within a limit, and never blocking on a pipe; both directions of the link checked; the device number not compared; the last look sits after `intent`.
- Branch mark: `--local --no-includes`, counted exactly once, removed before the ref; symbolic and unreadable refs refused.
- Git 2.39 and Linux: I found no option or output that needs a newer git. The one test that depends on 2.48 skips that step. I saw no test that depends on sleeps, order or a case-insensitive disk.
- Changed older tests still prove what they did. The exception is small: the first two asserts of `s7_remove_worktree_validates_path_and_ancestors` are now stopped by the mark check before the registration checks.
