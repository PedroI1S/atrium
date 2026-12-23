# Issue 68 contract review, round 4

- **Reviewer:** Gemini 4 Neon via agy
- **Commit:** `def61336` (`def61336fdc39a40bc7a71362a117a12d586f25e`)
- **Diff reviewed:** `git diff b5a473a2..HEAD -- docs/contracts` (`docs/contracts/m2-stage1.md`, plus `git diff origin/dev...HEAD -- docs/contracts/m2-stage1.md` for full promise/Test alignment)
- **Verdict:** **approve**

---

## Round 3 findings status

| # | Round 3 finding | State | Notes |
|---|---|---|---|
| 1 | `§3.5` gives `atrium-daemon` no no-link way to check "if nothing is at its path" and leaves `remove_worktree` unspecified on an absent path | **Resolved** | `verify_worktree` (`docs/contracts/m2-stage1.md:L371`) now returns `Result<Option<u64>, GitError>` with `None` strictly when nothing is at `path` and no link or unreadable folder on the way leaves that open; `remove_worktree` (`L372`) specifies `Ok`, and no git, when nothing is at `path` by the same rule; `S7` **Test** (`L705`) adds the link/unreadable-ancestor line. |
| 2 | `§3.5` leaves `atrium-daemon` unable to record `WorktreeOp::Remove.branch_tip` and call `delete_branch` safely when the branch may be missing, dangling-symbolic, or unreadable | **Resolved** | `delete_branch` (`docs/contracts/m2-stage1.md:L365`) now takes `expected_tip: Option<&str>`. When `None` (tip couldn't be read before removal), it deletes nothing and returns `BranchDelete::Missing` only if no ref has that name (not even a symbolic or unreadable one), otherwise an error. Both `RemoveWorktree` and `Removing` recovery now pass `branch_tip.as_deref()` without swallowing dangling symrefs or unreadable refs. |
| 3 | `S7` "nobody gets stuck" silently drops only the record on a first `RemoveWorktree(false, Keep)` for `Missing`, and on a repeated `(false, Keep)` after an unrelated `Failed` or crash recovery | **Resolved** | `S7` **Removal** (`docs/contracts/m2-stage1.md:L691`) restricts record-only removal to `Failed`, explicitly accepts case 2a ("That holds whatever it failed for, as nothing is deleted"), and states that a `Missing` worktree with something unverified at its path becomes `Failed` first so the user reads why. `S7` **Recovery** (`L693`) now has `Failed` state whether what is at the path can still be shown to be Atrium's. |
| 4 | `S7` **Test** omits a test bullet for a symbolic target branch | **Resolved** | `S7` **Test** (`docs/contracts/m2-stage1.md:L709`) adds `- a symbolic branch under the recorded name is refused, also with the mark, and the branch it points to stays;`. |

*(Three non-blocking items from round 3 were also addressed: `BranchDelete` in `§2:L83`, `worktrees` in `S7` Test `L700`, and `for a marked worktree` in `S7` Test `L707`.)*

---

## New findings

None.

---

## Improvable wording (non-blocking)

- `S7` **Removal** (`docs/contracts/m2-stage1.md:L691`): "A `Missing` one becomes `Failed` first, so that the user reads why" is clear in context as the contrast to "already `Failed` and what is at its path can't be shown to be Atrium's to delete", while `L687` handles the gone-folder case; phrasing it "In that case, a `Missing` one becomes `Failed` first" would remove any chance of misreading it as applying when nothing is at `path`.
- `S7` **Recovery** (`docs/contracts/m2-stage1.md:L693`): "Otherwise it is `Failed`, which says whether what is there can still be shown to be Atrium's" is slightly tighter than "If something is, it is `Failed`", since a link or unreadable ancestor above `path` yields `Err(Precondition)` without proving something is at `path`.
- `S7` **Test** (`docs/contracts/m2-stage1.md:L696-L714`): the core behaviors are covered (`L698`, `L703`-`L709`, `L714`); naming `Missing` alongside `L698`/`L705` (a `Missing` record whose path is replaced or behind an unreadable folder becomes `Failed` first before `(false, Keep)` drops it) and noting a dangling symbolic or unreadable ref under `delete_branch(..., None, ...)` alongside `L709` would tighten test traceability.
- `§3.5` (`docs/contracts/m2-stage1.md:L370`): `mark_worktree`'s comment ("git's folder for it has no `index` yet") could note "(regular file, no link)" to mirror `S7:L680` (carried over from round 3).

---

## Verification of checks 2 and 3

### Check 2: Implementability for `#68` (`atrium-git`) and `#9` (`atrium-daemon`) from `§3.5`, `§3.6`, and `S7` alone

Every answer of `verify_worktree`, `remove_worktree`, and `delete_branch` maps to one next step in `#9`, and every required check in `#68` is implementable on git 2.39+ (`files` and `reftable`) within `S9`'s automatic-safe command set (`symbolic-ref`, `show-ref` including `--exists` on git >= 2.43 and loose/packed-ref checks via `repo.common_dir` on 2.39-2.42, `config --local --no-includes`, `worktree list --porcelain`, `rev-parse`, `check-ref-format`, `branch`, `update-ref --no-deref -d`, plus `rustix::fs` for no-link walks):

| Method | Return value | Next step in `RemoveWorktree` | Next step in `Removing` recovery |
|---|---|---|---|
| `verify_worktree` | `Ok(None)` | Folder step done; proceed to branch step (`IfMerged`/`Force`) then record removal | Go on with branch step (`IfMerged`/`Force`) then record removal |
| `verify_worktree` | `Ok(Some(ino))` with `leaf.ino == ino` | Ordinary removal (`resolve` tip if branch != `Keep`, persist `Removing`, call `remove_worktree`) | Set `Failed` saying the folder is still Atrium's; delete nothing |
| `verify_worktree` | `Ok(Some(ino))` with `leaf` missing or `leaf.ino != ino`, or `Err(_)` | If already `Failed` and `(!discard_changes && branch == Keep)`: drop record only. Otherwise (including `Missing`): set `Failed` with reason; delete nothing | Set `Failed` saying what is there can't be shown to be Atrium's (with reason); delete nothing |
| `remove_worktree` | `Ok(())` | Folder is gone (deleted or already absent with no git); proceed to branch step then record removal | *(Never called in recovery; `S9`)* |
| `remove_worktree` | `Err(e)` | Do not delete branch or record; set `Failed` with reason (or leave `Removing` if cancelled on daemon stop) | *(Never called in recovery; `S9`)* |
| `delete_branch` | `Ok(Deleted \| Missing \| NotMerged)` | Remove worktree record (`remove_worktree_record`) | Remove worktree record (`remove_worktree_record`) |
| `delete_branch` | `Err(e)` | Keep record as `Failed` with reason (branch untouched unless error states mark was removed before `update-ref` failed) | Keep record as `Failed` with reason |

For recording `WorktreeOp::Remove.branch_tip` before `remove_worktree` (when `branch` is `IfMerged` or `Force`): `resolve(ctx, repo, "refs/heads/<branch>")` gives `Ok(tip)` -> `Some(tip)`, `Err(GitError::Failed { .. })` -> `None`, and any lifecycle/transport error (`Cancelled`, `Timeout`, `Deadline`, `Record`, `Spawn`) fails/cancels before touching the folder. Passing `branch_tip.as_deref()` to `delete_branch` handles deleted/renamed, dangling-symbolic, unreadable, moved, checked-out, and recreated branches without ambiguity.

### Check 3: Promise <-> Test line bijection

- **Every changed/added Test line in `b5a473a2..HEAD` traces to a promise:**
  - `S7:L700` (`worktrees` in the no-link list) -> `S7:L680`.
  - `S7:L705` (link or unreadable ancestor never taken for gone) -> `§3.5:L371`-`L372`, `S7:L680`, `L687`, `L693`.
  - `S7:L707` (`for a marked worktree` on device-number change) -> `S7:L684` (`remove_empty_leaf` still compares both).
  - `S7:L709` (symbolic branch under recorded name refused, also with mark, target stays) -> `S7:L685`, `L688`, `§3.5:L365`.
- **Every changed promise in `b5a473a2..HEAD` (and across `origin/dev...HEAD`) is backed by its Test lines:** `S2:L572` -> `S7:L699`; `S4:L601` -> `S4:L621`; `§3.5:L365`, `L371`-`L372` and `S7:L687`-`L693` -> `S7:L698`, `L700`, `L703`-`L712`, `L714`; `S9:L730` -> `S9:L739`; `S13:L790`, `L808` -> `S13:L814`-`L815`, `L820`. (Minor traceability polish noted under non-blocking improvable wording above.)

---

## What I ran and what I only read

- **Ran:**
  - `git rev-parse --short HEAD`, `git rev-parse HEAD`, `git status --short` (clean, HEAD unchanged at `def61336fdc39a40bc7a71362a117a12d586f25e`).
  - `git log --oneline b5a473a2..HEAD`.
  - `git diff b5a473a2..HEAD --stat` and `git diff b5a473a2..HEAD -- docs/contracts` (in full via `wc -l` and `sed -n`).
  - `git diff origin/dev...HEAD --stat` and `git diff origin/dev...HEAD -- docs/contracts/m2-stage1.md` (via `wc -l` and `sed -n`).
  - `git grep -n` queries on `docs/contracts/m2-stage1.md` for `verify_worktree`, `remove_worktree`, `delete_branch`, `RemoveWorktree`, `Missing`, and `branch_tip`.
- **Command denied by worker policy hook (not worked around):**
  - `git grep -n -e ...` containing a literal backtick inside a single-quoted pattern was rejected by the pre-tool hook (`command substitution is not allowed`); exact line numbers were verified directly from the already-read file output instead.
- **Only read (not run):**
  - `docs/agents/reviews/issue68-contract-neon-r3.md`, `docs/agents/reviews/issue68-contract-neon-r2.md`, `docs/agents/reviews/issue68-contract-neon-r1.md`.
  - `docs/contracts/m2-stage1.md` (`§2`, `§3`, `§3.1`-`§3.6`, `§4` preamble and `S1`-`S18`, `§5`-`§8`).
  - `crates/atrium-git/src/lib.rs`, `crates/atrium-git/src/worktree.rs`, `crates/atrium-git/src/repository.rs`, and `crates/atrium-daemon/src/worktrees.rs`.
