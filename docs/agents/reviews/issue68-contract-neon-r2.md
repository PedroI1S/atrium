# Issue 68 contract review, round 2

- **Reviewer:** Gemini 4 Neon via agy
- **Commit:** `c473e590` (`c473e590ec279ea0548dab9e9c709b1d5a552c57`)
- **Diff reviewed:** `git diff origin/dev...HEAD -- docs/contracts` and rework `git diff 0e4c9141..HEAD -- docs/contracts` (`docs/contracts/m2-stage1.md`)
- **Verdict:** **request changes**

---

## Round 1 findings status

| # | Round 1 finding | State | Notes |
|---|---|---|---|
| 1 | `ProcessRecorder::start` cannot distinguish write cleanup from primary writes / concurrent reads | **Resolved** | `start(id, cleanup, spawn)`, leaf-lock + concurrent `start` rules, `End::NotStarted` short-circuit, and S13 step 2/Test are consistent and implementable. |
| 2 | Permanently stuck `Owned` worktree records; branch-staying record disposition | **Partially resolved** | Avoiding a new command works in principle, but the `Failed`/`Missing` rule introduces surprise record-only forgets on valid worktrees, drops gone-folder handling for `IfMerged`/`Force` and `Removing` recovery, leaves a `LockFile` wedge on missing/replaced worktrees, and relies on an untyped `delete_branch` error (New findings 1, 3, 5). |
| 3 | Branch names containing `]` keep `branch.<name>.atrium-id` across `branch -m`/`-D` | **Resolved** | `create_branch` refuses `]` with `Invalid` and S7 states the rule. (Missing a Test bullet; New finding 6.) |
| 4 | `WorktreeRecord.branch` not immutable for `Owned` worktrees | **Resolved** | Frozen as creation-time branch in `§3.6` and S7, with rename+refresh+restart test. (Interacts with New finding 1 on removal.) |
| 5 | Branch-mark `git config` scope, multivars, and S9 automatic-safe list | **Resolved** | `--local --no-includes`, replace-all/single-value rule, S7 Test, and S9 all align. |
| 6 | "Outside this promise" omits git operations that leave branch marks orphaned | **Resolved** | Covers `-c`, `-M`, `-C`, `-f`, `checkout -B`, `update-ref`, locked config, and case-insensitive mismatch. (New exclusions opened by the r2 Use/Deletion changes remain; New finding 6.) |
| 7 | `IfMerged` symbolic-main check on git 2.39; `delete_branch` signature, order, `--no-deref` | **Partially resolved** | `if_merged: bool` with "as git names it" holds cleanly on git 2.39+ without `--no-recurse`, and check order before mark removal is specified; however, checking mark before existence misclassifies renamed/deleted branches as missing-mark failures, `Result<(), GitError>` cannot distinguish record-dropping vs `Failed` outcomes, and `update-ref --no-deref -d` is still unstated (New finding 1). |
| 8 | S7 Recovery can adopt a user-created worktree when `branch_created == false` | **Partially resolved** | S7 Recovery prose closes the hole, but `§3.5` exposes no `Git` API for `M2S1-07a` to check the branch mark, worktree `index` completeness, or unmarked worktree inode (New finding 2). |
| 9 | S7 Use omits terminals and conflicts with S2 `may_start` | **Resolved** | Terminals added to S7 Use/Test; S2 `may_start` now checks four things including S7 Use. |
| 10 | Non-git worktree mark parsing: relative paths, `O_NOFOLLOW`/containment, errors, shared verifier | **Partially resolved** | Relative paths, `gitdir` round-trip, idempotent `mark_worktree`, and `verify_worktree -> Result<u64, GitError>` are clean, but the no-link rule omits `<path>` itself (and its ancestors) and `<common_dir>/worktrees/<name>` (New finding 4), and dropping `worktree_mark` left Recovery unable to check an unmarked folder's inode (New finding 2). |
| 11 | Minor omissions in `§8` dependencies, `§3` runtime types, tests, `End::NotStarted` | **Resolved** | `§3`, `§8`, `§3.5`, S7 Test, and S13 Test updated. |

---

## New findings

### 1. [High] `delete_branch`'s check order and `Result<(), GitError>` return type cannot implement S7 Removal's branch-disposition rule
- **Section:** `§3` (`docs/contracts/m2-stage1.md:L102`), `§3.5` (`docs/contracts/m2-stage1.md:L364`, `L385-L387`), `S7` **Removal** (`docs/contracts/m2-stage1.md:L685-L687`)
- **Concrete scenario:**
  1. An agent renames (`git branch -m atrium/foo keep-me`) or deletes (`git branch -D atrium/foo`) an `Owned` worktree's branch. Git removes `[branch "atrium/foo"] atrium-id = wt_1` along with `refs/heads/atrium/foo`.
  2. The user runs `RemoveWorktree { discard_changes: false, branch: IfMerged }` (or `Force`). The folder is deleted, and `M2S1-07a` calls `git.delete_branch(..., "atrium/foo", tip, if_merged, "wt_1")`.
  3. Because `S7:L685` mandates checking conditions "in this order, it is Atrium's, it is checked out nowhere, it is at the recorded tip, and it is merged if that was asked", checking "it is Atrium's" before ref existence sees no `branch.atrium/foo.atrium-id` and returns `Precondition` ("missing mark") instead of recognizing that `atrium/foo` no longer exists under its name — turning the worktree into `Failed` instead of removing the record, contradicting `S7:L687` and `S7` Test (`L702`).
  4. Even when existence is checked first, `delete_branch` returns `Result<(), GitError>`, where `GitError` collapses "not merged", "main checkout is detached/unborn/same branch", "branch missing", "missing/double/wrong mark", "symbolic branch", and "checked out" into `GitError::Precondition(String)` (or `Failed` for a missing ref; see `crates/atrium-git/src/lib.rs:L242-L265`). `M2S1-07a` (a different task/worker from `#68`) has no typed way to distinguish outcomes that remove the worktree record (`Missing`, `NotMerged`) from outcomes that keep it in `Failed { message }` (missing/wrong mark, symbolic, checked out, tip moved, delete error) without string-matching undocumented `Precondition` messages. It is also ambiguous whether `if_merged: true` with a detached, unborn, or same-branch main checkout counts as "isn't merged" (record goes) or "another reason" (`Failed`).
  5. Additionally, `S7:L685` still omits `--no-deref` on `update-ref -d` (currently absent in `crates/atrium-git/src/lib.rs:L266`), where dereferencing a symbolic `refs/heads/<branch>` deletes its target branch.
- **Reproduced:** Verified against `docs/contracts/m2-stage1.md:L364`, `L385-L387`, `L685-L687` and `crates/atrium-git/src/lib.rs:L231-L270`. Reproduced on `git 2.56.1` that `git branch -m` and `git branch -D` remove `branch.<name>.atrium-id`, and that `git update-ref -d refs/heads/sym <tip>` (without `--no-deref`) deletes `refs/heads/main` whereas `--no-deref` leaves `refs/heads/main` intact.
- **Exact wording suggested:**
  In `§3` (`L102`), add `BranchDelete` to the runtime types list.
  In `§3.5` (`L356`, `L364`):
  ```rust
  pub enum BranchDelete { Deleted, Missing, NotMerged }
  pub async fn delete_branch(&self, ctx: &GitCtx, repo: &Repo, branch: &str, expected_tip: &str, if_merged: bool, mark: &str) -> Result<BranchDelete, GitError>; // W, automatic-safe; Missing if the branch doesn't exist, NotMerged if `if_merged` doesn't hold; otherwise every condition of S7, in its order
  ```
  In `S7` **Removal** (`L685-L687`):
  > - **the branch** is deleted only if the user asked for it. If no ref exists under its name, nothing is deleted (`Missing`). Otherwise, in this order, it must be Atrium's, checked out nowhere, at the recorded tip, and merged if that was asked (if not, `NotMerged`). Only then is the mark removed, and the branch after it with `update-ref --no-deref -d`, so that no mark outlives its branch. If that last step fails, the branch stays and is the user's;
  > - `IfMerged` means merged into the branch that is checked out in the main checkout at that moment, as git names it. If that is none (detached, unborn or not under `refs/heads/`) or the same one, the branch stays (`NotMerged`). The base chosen for Changes (S18) decides nothing here. `Force` gives up only this condition;
  > - **the record** goes once the folder is gone. `Missing` and `NotMerged` don't hold it. If the branch stays for another reason, the worktree is `Failed` with that reason;

---

### 2. [High] `§3.5` lacks the `Git` API needed for `M2S1-07a` to implement S7 Recovery (branch mark, worktree `index` completeness, and unmarked worktree inode)
- **Section:** `§3.5` (`docs/contracts/m2-stage1.md:L358-L370`), `S7` **Recovery** (`docs/contracts/m2-stage1.md:L690`), `S9` (`docs/contracts/m2-stage1.md:L722`)
- **Concrete scenario:**
  1. `CreateWorktree` creates the empty leaf (`LeafId`), creates and marks the branch (`branch_created = true`), runs `add_worktree`, and the daemon crashes before `mark_worktree` (or before persisting `Ready`).
  2. On restart, `M2S1-07a` (`crates/atrium-daemon/src/workspaces.rs`) must execute `S7:L690`: recover to `Ready` and mark the worktree only if `branch_created` is stored, **the branch has this mark**, and **the worktree is complete**, on that branch, **with the stored inode** and **without another mark**.
  3. Under `§2:L83` and `S9:L722`, `M2S1-07a` cannot modify `crates/atrium-git` or invoke `git` directly, yet `§3.5` exposes no way to check three of those four conditions:
     - **Branch mark:** there is no `verify_branch` method on `Git`, even though `S9:L722` was updated to allow `config --local --no-includes` to *read* a branch's mark without a user action.
     - **Worktree completeness:** `complete_worktree` in `crates/atrium-git/src/worktree.rs:L240-L261` is private and checks that `<admin>/index` is a regular file (tested by `a_worktree_without_an_index_is_not_complete`, `worktree.rs:L562-L579`). `Git::worktrees` only exposes `locked`, `prunable`, and `branch`, missing an index-less half-rolled-back worktree.
     - **Unmarked worktree inode:** replacing `worktree_mark` with `verify_worktree` (which returns `Err(Precondition)` when unmarked) left no `atrium-git` call that checks an unmarked worktree's inode under `safe_walk`, and `mark_worktree(&self, repo, path, mark)` does not check `ino` or `index`, forcing the daemon either to `stat` `path` separately (following symlinks and racing with `mark_worktree`) or to skip the inode/index checks.
- **Reproduced:** Verified in `docs/contracts/m2-stage1.md:L83`, `L358-L370`, `L690`, `L722` and `crates/atrium-git/src/worktree.rs:L240-L261`, `L562-L579`. Verified on `git 2.56.1` that `<common_dir>/worktrees/<name>/index` is the worktree's index path across plain repos, `--separate-git-dir`, `worktree.useRelativePaths = true`, and `--ref-format=reftable`.
- **Exact wording suggested:**
  In `§3.5` (`L364`, `L368`):
  ```rust
  pub async fn verify_branch(&self, ctx: &GitCtx, repo: &Repo, branch: &str, mark: &str) -> Result<(), GitError>; // S7. Automatic-safe; Precondition unless the branch exists, isn't symbolic, and has this mark once
  pub fn mark_worktree(&self, repo: &Repo, path: &Path, owned: OwnedTree<'_>) -> Result<(), GitError>; // S7. W, automatic-safe (no git); requires stored ino and `<admin>/index`; Ok if it has this mark already, Precondition if another, mismatched or incomplete
  ```
  (Passing `OwnedTree` to `mark_worktree` also removes the TOCTOU window between `add_worktree` and `mark_worktree` during normal creation.)

---

### 3. [High] S7 Removal's `Failed`/`Missing` rule both silently turns requested real removals into record-only forgets AND breaks `IfMerged`/`Force` and `Removing` recovery when the folder is already gone
- **Section:** `S7` **Removal** (`docs/contracts/m2-stage1.md:L683-L688`), `S14` (`docs/contracts/m2-stage1.md:L839`)
- **Concrete scenario:**
  1. **Surprise record-only forget on an intact Atrium worktree (`Failed`):** A `Ready` `Owned` worktree `wt_1` has uncommitted changes (or is temporarily locked / times out). The user runs `RemoveWorktree { discard_changes: false, branch: Keep }`. As a long write (`S14`), `RemoveWorktree` reports `git worktree remove`'s failure only through `WorktreeUpdated(WorktreeState::Failed { message })`. The user cleans or commits their changes and calls `RemoveWorktree { discard_changes: false, branch: Keep }` again to remove the worktree. Because `wt_1` is now `Failed`, `S7:L688` ("for a `Failed` or `Missing` worktree, `RemoveWorktree` with `discard_changes: false` and `Keep` removes only the record and touches no folder and no branch") fires unconditionally **even though the folder is still Atrium's to delete**. Atrium emits `WorktreeRemoved`, leaves the folder and git registration on disk, and next discovery re-adds it as `Discovered` — permanently losing Atrium ownership.
  2. **Surprise record-only forget (`Missing`):** A worktree on a removable volume is marked `Missing` while unmounted, the volume is remounted before a refresh, and the user calls `RemoveWorktree { discard_changes: false, branch: Keep }`. Atrium drops only the record without checking disk, leaving the real Atrium worktree behind to become `Discovered`.
  3. **Broken `IfMerged`/`Force` and `Removing` crash recovery when the folder is already gone:** Round 2 deleted round 1's rule ("if the folder is gone, the record can still be removed, and the branch by its own rule"). Now three ordinary flows all fail at `S7:L684` ("**the folder** is looked at again right before git removes it. If it isn't Atrium's to delete, nothing is deleted and the worktree becomes `Failed`"):
     - crash recovery of `Removing` after `git worktree remove` deleted the folder and before `delete_branch` ran;
     - retrying `RemoveWorktree(..., IfMerged | Force)` on a `Failed` worktree whose folder was already deleted before `delete_branch` failed (e.g., branch was checked out in main);
     - running `RemoveWorktree(..., IfMerged | Force)` (such as Archive → "delete if merged") after the user already removed the folder with `git worktree remove`.
- **Reproduced:** Verified in `docs/contracts/m2-stage1.md:L683-L688`, `L839` and `crates/atrium-protocol/src/workspace.rs:L157-L163`. Also tested on `git 2.56.1` that external `rm -rf` leaves a `prunable` worktree entry still reporting `branch refs/heads/<branch>` in `git worktree list --porcelain` (so `delete_branch` safely refuses as checked out unless pruned), whereas `git worktree remove` clears the entry cleanly.
- **Exact wording suggested:**
  In `S7` **Removal** (`L684`, `L688`), keeping zero new commands and zero protocol changes:
  > - **the folder** is looked at again right before git removes it. If it is already gone, removal skips deleting the folder and continues to the branch and record. If it exists and isn't Atrium's to delete, nothing is deleted and the worktree becomes `Failed`, with the reason and what the user can do;
  > - **nobody gets stuck:** for a `Failed` or `Missing` worktree whose folder is gone or isn't Atrium's to delete, `RemoveWorktree` with `discard_changes: false` and `Keep` removes only the record and touches no folder and no branch. Blocks still refuse it (S13). (If the folder exists and is still Atrium's to delete, `RemoveWorktree` performs a normal removal.)

---

### 4. [Medium] S7 Marks' no-link rule covers only `.git`, `gitdir`, and `atrium`, omitting `<path>` (and its ancestors) and `<common_dir>/worktrees/<name>`
- **Section:** `S7` **Marks** (`docs/contracts/m2-stage1.md:L677`), `S7` **Test** (`docs/contracts/m2-stage1.md:L697`)
- **Concrete scenario:**
  1. `Owned` worktree `wt_1` is at `/wt/foo` (inode 100), with `<common_dir>/worktrees/foo/gitdir` = `/wt/foo/.git` and `atrium` = `wt_1`.
  2. The user moves `/wt/foo` to `/elsewhere/foo` (still inode 100) and places a symlink `/wt/foo -> /elsewhere/foo` (or symlinks an ancestor of `/wt/foo`).
  3. `S7:L677` states "Neither these files nor the mark are read through a link" (referring to `.git`, `gitdir`, and `atrium`), and `S7` Test (`L697`) tests only "a `.git`, `gitdir` or mark that is a link is refused". An implementer of `verify_worktree` and `mark_worktree` who opens `<path>/.git` with `O_NOFOLLOW` without walking `<path>` via `safe_walk` (`O_NOFOLLOW` on every component) follows `/wt/foo`, reads `/elsewhere/foo/.git` (a regular file), matches `gitdir` and `atrium`, and returns `Ok(100)` — allowing **Use** (and even matching `OwnedTree.ino` if `remove_worktree` didn't separately call `safe_walk`).
  4. Likewise, if `<common_dir>/worktrees/<name>` (or `worktrees`) is a symlink to another repository's worktree admin dir, opening `<common_dir>/worktrees/<name>/atrium` with `O_NOFOLLOW` follows the directory symlink.
- **Reproduced:** Verified against `docs/contracts/m2-stage1.md:L677`, `L697` and `crates/atrium-git/src/worktree.rs:L26-L78`, `L266` (`remove_worktree_impl` calls `safe_walk`, while `verify_worktree`/`mark_worktree` are not specified to).
- **Exact wording suggested:**
  In `S7` **Marks** (`L677`):
  > To find it, `<path>` is opened through S7's no-link walk, `<path>/.git` must be a regular file that names a direct child of `<common dir>/worktrees`, and that folder's `gitdir` file must name `<path>/.git` back. Both can hold relative paths. Neither `<path>`, `worktrees`, `<name>`, these files nor the mark are opened through a link.
  In `S7` **Test** (`L697`):
  > - relative worktree paths work, and a symlinked worktree path, admin folder, `.git`, `gitdir` or mark is refused;

---

### 5. [Medium] A `LockFile` block on a `Missing` or replaced `Owned` worktree permanently wedges the record, its root, and its workspace
- **Section:** `S7` **Use** (`docs/contracts/m2-stage1.md:L680`), `S7` **Removal** (`docs/contracts/m2-stage1.md:L688`), `S13` (`docs/contracts/m2-stage1.md:L800`, `L803`)
- **Concrete scenario:**
  1. An interrupted git write in `Owned` worktree `wt_1` leaves `<common_dir>/worktrees/foo/index.lock`. Recovery records a `LockFile` block on `wt_1`.
  2. Outside Atrium, the user deletes or replaces `/wt/foo` (e.g. `git worktree remove --force /wt/foo`, which removes both the worktree and `index.lock`).
  3. Now `index.lock` is gone, `/wt/foo` has no mark, and `wt_1` still holds the `LockFile` block:
     - `AcknowledgeBlock` cannot clear a `LockFile` block (`S13:L800`: "clear only when a refresh finds the file gone");
     - `RemoveWorktree` (even `discard_changes: false, Keep`) and `RemoveRoot`/`RemoveWorkspace` are refused by the block (`S7:L688`, `S13:L803`, `crates/atrium-core/src/store/workspaces.rs:L419-L424`, `L807-L813`);
     - `RefreshWorktree` is a git operation on `wt_1`, which `S7` **Use** (`L680`) refuses because `/wt/foo` lacks `wt_1`'s mark.
  4. The `LockFile` block can never clear, permanently wedging `wt_1`, its root, and its workspace.
- **Reproduced:** Verified in `docs/contracts/m2-stage1.md:L680`, `L688`, `L800`, `L803` and `crates/atrium-core/src/store/workspaces.rs:L419-L424`, `L807-L813`.
- **Exact wording suggested:**
  In `S13` **Lifting a block** (`L800`):
  > - `LockFile` blocks (a lock file left by an interrupted write) clear only when a refresh finds the file gone, and **Atrium never deletes lock files**; `RefreshWorktree` checks and clears gone `LockFile` blocks before refusing git operations on a missing or replaced `Owned` worktree;

---

### 6. [Low] "Outside this promise" omits two limits introduced by mark-only Use and dev-less Deletion, and S4/S7 Test omit two new promises
- **Section:** `S4` **Test** (`docs/contracts/m2-stage1.md:L612-L620`), `S7` **Outside this promise** (`docs/contracts/m2-stage1.md:L691`), `S7` **Test** (`docs/contracts/m2-stage1.md:L693-L706`)
- **Concrete scenario:**
  1. **Copied `.git` file under Use:** `S7` Test (`L695`) treats replacing a folder with a copied `.git` file as in-scope for **Deletion** (refused via `ino`), while `S7` **Outside this promise** (`L691`) only excludes copying/forging a *mark* (`atrium`). Because **Use** (`L680`) checks only the mark, a folder replaced at `path` with a copied `.git` file (while `<common_dir>/worktrees/<name>` stays unpruned) is still accepted by **Use** (allowing Normal/Trusted agent edits/deletes, checks, commits, and pushes) even though Deletion refuses it.
  2. **Worktree-volume snapshot/clone under dev-less Deletion:** Dropping `dev` from `OwnedTree` means a writable filesystem snapshot or block clone of the worktree volume mounted at `/wt` (new `dev`, same `ino` and `.git` file) passes both mark and `ino` and is deleted on `RemoveWorktree`. `S7:L691` mentions only "a copy of the whole repository put in its place".
  3. **Missing Test bullets:** `S4:L599` adds a new safety promise for symbolic tracking / fetch-refspec refs (`#70`), with no bullet in `S4` **Test** (`L612-L620`), contrary to the contract's preamble rule ("safety and security promises, each one with its test"). `S7` **Test** (`L693-L706`) also omits a bullet for refusing `]` in a created branch name (`S7:L678`, `§3.5:L363`).
- **Reproduced:** Reproduced copied `.git` passing mark/`gitdir` check with a new inode, and reproduced `git push -- <url>` following a symbolic `refs/remotes/origin/main` to overwrite another branch (`refs/heads/v1`), both on `git 2.56.1`.
- **Exact wording suggested:**
  In `S7` **Outside this promise** (`L691`):
  > ...a copy of the whole repository or a filesystem snapshot/clone of the worktree volume put in its place, a replaced folder given a copy of the worktree's `.git` file (which Use still accepts while Deletion refuses it), a branch that got the old name again...
  In `S4` **Test** (`L612-L620`), add:
  > - a symbolic tracking ref, and a symbolic ref named by a fetch refspec, are refused;
  In `S7` **Test** (`L693-L706`), add:
  > - a branch name containing `]` is refused;

---

## Short answers to points 1–6

1. **Round 1 findings and losses (a)–(g):**
   - Round 1 findings 1, 3, 4, 5, 6, 9, and 11 are resolved; findings 2, 7, 8, and 10 have new or residual gaps (New findings 1–6).
   - **(a)** Ruled out for Deletion (ordinary replacement, copied `.git`, `worktree move`, prune+add, `add -f` without prune), except symlinked `<path>`/`worktrees/<name>` (New finding 4) and a mounted snapshot/clone of the worktree volume (New finding 6). For Use, see point 2.
   - **(b)** Ruled out (`--local --no-includes` restricts reads to `<common_dir>/config`).
   - **(c)** Ruled out for `branch -D` / `branch -m` + recreate (including `]` refused and immutable `WorktreeRecord.branch`), with remaining git quirks honestly listed in "Outside this promise". (Removal of a renamed/deleted branch currently breaks on check order/return type; New finding 1.)
   - **(d)** Ruled out (`if_merged: bool` with "as git names it" resolves symbolic ref chains to the target branch on git 2.39+ without `--no-recurse`, reproduced on `git 2.56.1`; add `--no-deref` on `update-ref -d` per New finding 1).
   - **(e)** Ruled out for another worktree moved via `git worktree move` (sessions, terminals, commits, pushes, and checks including queued checks in S2 `may_start`); caveat for OS `mv` + copied `.git` or symlinked `<path>` (New findings 4, 6).
   - **(f)** Ruled out (`ProcessRecorder::start(id, cleanup, spawn)` with `stopping` vs `closed`).
   - **(g)** Ruled out (no timestamps or birth times), once Recovery's missing `Git` API is added (New finding 2).

2. **Weaker rule for Use (mark only) and inode without device for Deletion:**
   - **Use (mark only):** Concrete case — if `/wt/foo` (inode 100) is moved aside with OS `mv` and another folder (inode 200) is put at `/wt/foo` with a copied `.git` file while `<common_dir>/worktrees/foo` is unpruned (reproduced on `git 2.56.1`), `verify_worktree` passes. Normal/Trusted agent sessions (auto-allowing writes/deletes in the folder per S1), checks, commits, and pushes then modify or delete files in that replaced folder, even though Deletion refuses the same folder on inode mismatch. (And without `safe_walk` on `<path>`, a symlinked `/wt/foo -> /elsewhere/foo` passes Use too; New finding 4.) If allowing folder restores from backup is worth accepting copied `.git` on Use, state that limit explicitly in "Outside this promise" (New finding 6).
   - **Deletion (inode without device):** Dropping `dev` is genuinely necessary on Linux/WSL (`st_dev` is dynamic `0:N` across reboots/remounts on btrfs, ZFS, FUSE, NFS, overlayfs, and WSL). Concrete case where dropping `dev` can delete user data: mounting a writable filesystem snapshot or block clone of the worktree volume at `/wt` (new `dev`, identical `ino` and `.git` file) while the main repo still holds `<common_dir>/worktrees/<name>/atrium`. That cannot be distinguished from a reboot via `st_dev`, so it is the right trade-off as long as it is declared in "Outside this promise" (New finding 6).

3. **`Failed`/`Missing` rule — stuck records, losing track, and surprise forgets:**
   - **Surprise forget:** Yes — a `Ready` worktree whose removal fails on uncommitted changes/lock/timeout enters `Failed` (the only error state on `WorktreeSummary` for an async long write), and a `Missing` worktree on a remounted volume stays `Missing` until refresh. Retrying `RemoveWorktree(false, Keep)` silently drops only the record without deleting the intact Atrium worktree, losing Atrium ownership when it reappears as `Discovered` (New finding 3).
   - **Broken gone-folder branch deletion:** Dropping the "if the folder is gone" rule breaks `RemoveWorktree(..., IfMerged | Force)` on `Missing`/externally-removed worktrees, retrying after branch-delete failure, and `Removing` crash recovery (New finding 3).
   - **Still stuck:** A `LockFile` block on a missing or replaced `Owned` worktree permanently wedges the record, root, and workspace because `AcknowledgeBlock` can't clear it and S7 Use refuses `RefreshWorktree` (New finding 5).
   - **Losing track:** On a `Failed` creation where `create_branch` succeeded and `add_worktree` left a partial folder, forgetting with `Keep` leaves the half-made folder and branch untracked (expected and safe since they aren't Atrium's to delete); on a `Ready` worktree where `WorktreeRemoved` has no note, `NotMerged` / `Missing` branches stay silently (acceptable once `IfMerged` non-merge behavior is typed per New finding 1).

4. **`start` with `cleanup` in `atrium-git`, `atrium-checks`, and terminals:**
   - **Implementable as written, with no protocol/signature gaps:**
     - `crates/atrium-git`: internal `cleanup: bool` (not on public `GitCtx`) is passed as `true` only for post-write undo/verification (`commit.rs`'s `our_commit`/`restore_index`/`head` after `intent-to-add` or `commit` started; `merge.rs`'s post-merge verification/abort; `add_worktree`/`create_branch`/`delete_branch` post-write verification). Short-circuiting `End::NotStarted` (and tracking whether `add --intent-to-add` started in `commit.rs`) satisfies `Cancelled { cleaned: true }` with no block. Minor note: `crates/atrium-git/src/push.rs:L199-L245` currently reuses `cleanup_ctx` for post-push upstream installation (`config` + `update-ref`); passing `cleanup: false` there strictly matches `§3.5` ("undoes or verifies") and cleanly falls back to `upstream_set: false` during stop.
     - `crates/atrium-checks`: `Runner` holds `Inner::state` across `spawn` (`crates/atrium-checks/src/runner.rs:L474-L486`), calling `recorder.start(id, false, ...)`. Because `start`'s lock is a leaf `RwLock` (read lock during `start`, write lock only for closing), lock order is strictly `Runner::state` → recorder lock (no deadlock) and a slow 3 s `Pty::spawn` abandon does not stall `Runner::state`.
     - Terminals (`M2S1-07b`): `Pty::spawn` (`crates/atrium-host/src/pty.rs:L186`) runs inside `tokio::task::spawn_blocking` (which retains `Handle::try_current()`) wrapped in `recorder.start(id, false, ...)`.
     - Daemon recorder (`M2S1-07a`): maps `id -> ProcessOwner` in memory at `intent`, tracks each root's active write lock holder `(Option<GitOpId>, Option<WorktreeId>)`, allows `cleanup = true` during `Stopping` only when `id`'s owner matches that root's holder, and rejects everything once closed.

5. **Contradictions and `atrium-core` compatibility:**
   - **`atrium-core` store and schema (`crates/atrium-core/schema/0002_workspaces.sql`, `crates/atrium-core/src/lib.rs`, `crates/atrium-core/src/store/workspaces.rs`):** Fully compatible with zero changes planned — `worktrees` already stores `branch`, `leaf_dev`, `leaf_ino`, `state` (`Failed { message }`), and `op`; `ws_remove_worktree` enforces S13's idle/block checks; `process_clear` works while read-only.
   - **Contract contradictions found:**
     - `S7` **Recovery** (`L690`) + `S9` (`L722`, automatic-safe reading of branch marks) vs `§3.5` (`Git` has no `verify_branch`, no worktree `index` check, and no unmarked-inode check; New finding 2).
     - `S7` **Removal** (`L685`, `L687`) vs `§3.5` (`delete_branch -> Result<(), GitError>` and mark-before-existence order; New finding 1).
     - `S7` **Use** (`L680`) + `S7` **Removal** (`L688`) vs `S13` (`L800`, `L803` `LockFile` clearing; New finding 5).
     - `S4:L599` new promise vs `S4` **Test** (`L612-L620`; New finding 6).
   - `S2`, `S3`, `S18`, `§2`, `§3`, and `§8` have no remaining contradictions with the diff.

6. **Sentences that can go without losing a promise:**
   - `S7:L676`: "A path, a name, a time or an inode says what is there now, not that Atrium made it." (Pure rationale; fold into the next sentence.)
   - `S7:L677`: "The mark stays through `git worktree move`, `repair` and `gc`. It is gone after a remove or a prune, also when a worktree is then added again in the same folder;" (Describes git's behavior rather than a contract requirement; already covered by S7 Test.)
   - `S7:L678`: "`git branch -m` takes it along to the new name, and `git branch -D` removes it." (Same — fact about git, already tested.)
   - `S7:L680`: "A `Main` or `Discovered` worktree is whatever git has at its path: there `expected_head` and the previews (S3) bind a write to what the user saw." (Contrast/explanation already implied by "in an `Owned` worktree" and S3.)
   - `S7:L681`: "The device isn't compared: Linux can number its disks anew at each start." (Replace with "(not its device)" on the preceding clause; the Linux explanation is rationale.)
   - `S7:L688`: "What is at the path can then be discovered like any other worktree." (Consequence of removing the record and freeing the unique path.)
   - `S7:L690`: "That deletes nothing." (Becoming `Ready` and writing a mark obviously deletes nothing.)
   - `S4:L599`: ": newer git follows the link and moves another ref (#70)." (Rationale clause.)
   - `S9:L722`: "Reading and writing a worktree's mark (S7) runs no git." (Already stated in `§3.5` on `mark_worktree`/`verify_worktree`.)
   - `S13:L781`: "So no process starts after that, whatever was waiting between `intent` and here." (Restatement of the preceding sentence and `§3.5:L308-L309`.)

---

## What I ran and what I only read

- **Ran:**
  - `git status`, `git rev-parse HEAD`, `git log -n 5 --oneline`, `git log -n 2 --stat`, `git diff 0e4c9141..HEAD -- docs/contracts`, `git diff origin/dev...HEAD --stat -- docs/contracts`, `git diff origin/dev...HEAD -- docs/contracts`, `find crates`, `git grep` on `ProcessRecorder` and `cleanup_ctx`/`run_write`/`execute`/`End::`, and Python line-number verification on `docs/contracts/m2-stage1.md`.
  - Four isolated Python/git test scripts under `target/scratch-review-68-r2/` (deleted afterwards; `git status` verified clean) on `git version 2.56.1` with per-repo isolated `HOME`, `GIT_CONFIG_GLOBAL`, and `GIT_CONFIG_NOSYSTEM=1`, verifying:
    - chained symbolic `HEAD` refs (`HEAD -> sym -> atrium/foo`, `HEAD -> sym1 -> sym2 -> main`, `HEAD -> sym_unborn -> unborn`, `HEAD -> sym_remote -> refs/remotes/origin/main`, and linked worktrees) under `symbolic-ref`, `symbolic-ref --no-recurse`, `branch --show-current`, and `worktree list --porcelain`;
    - `git update-ref -d` vs `git update-ref --no-deref -d` on symbolic and normal branch refs;
    - external `rm -rf` of a linked worktree folder under `worktree list --porcelain` (`prunable` still claiming the branch) and `worktree remove` / `remove --force`;
    - `git push -- <url> <commit>:refs/heads/<branch>` and `git update-ref` against symbolic `refs/remotes/origin/main` and custom fetch refspecs (confirming `#70`: `git push -- <url>` matched `remote.origin` by push URL and moved the symref target even without `branch.main.remote`);
    - 21 special/punctuation/UTF-8 branch name characters under `check-ref-format`, `config --local --no-includes`, `branch --merged --list`, `branch -D`, and `branch -m` (only `]` left config behind);
    - `worktree move` swap, OS `mv` + copied `.git` file (new inode passing mark/`gitdir`), `worktree add` / `add -f` into an unpruned deleted path, and `<common_dir>/worktrees/<name>/index` across plain, `--separate-git-dir`, `worktree.useRelativePaths = true`, and `--ref-format=reftable`.
- **Only read (not run):**
  - `docs/contracts/m2-stage1.md`, `docs/agents/reviews/issue68-contract-neon-r1.md`, `crates/atrium-git/src/{lib,runner,worktree,commit,merge,push,repository,outcome,pr}.rs`, `crates/atrium-checks/src/{runner,parser}.rs`, `crates/atrium-host/src/{supervise,pty}.rs`, `crates/atrium-core/schema/0002_workspaces.sql`, `crates/atrium-core/src/{lib,store/workspaces}.rs`, `crates/atrium-protocol/src/{workspace,wire}.rs`, and `crates/atrium-daemon/src/{lib,worktrees,terminals}.rs`.
  - Git 2.39 and Linux btrfs/ZFS/WSL `st_dev` behavior were not executed locally (only `git 2.56.1` on Linux is present here); git 2.39 compatibility of `symbolic-ref` without `--no-recurse` and dynamic major-0 `st_dev` across reboots were reasoned from git/Linux semantics.
