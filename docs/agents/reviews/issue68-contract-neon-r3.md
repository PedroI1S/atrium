# Issue 68 contract review, round 3

- **Reviewer:** Gemini 4 Neon via agy
- **Commit:** `b5a473a2` (`b5a473a2537609e9103e9c47b8a6778f6bd3b824`)
- **Diff reviewed:** `git diff c473e590..HEAD -- docs/contracts` and `git diff origin/dev...HEAD -- docs/contracts` (`m2-stage1.md`)
- **Verdict:** **request changes**

---

## Round 2 findings status

| # | Round 2 finding | State | Notes |
|---|---|---|---|
| 1 | `delete_branch` check order and `Result<(), GitError>` return type | **Partially resolved** | `BranchDelete { Deleted, Missing, NotMerged }`, existence-before-mark order, detached/unborn/same-branch → `NotMerged`, and `update-ref --no-deref -d` are all in place. Residual gaps: `delete_branch` still requires non-optional `expected_tip: &str` while `resolve` returns untyped `GitError::Failed` on missing refs, dangling symrefs, and repo errors (New finding 2), and `S7` **Test** still omits a symbolic target branch (New finding 4). |
| 2 | `§3.5` lacks `Git` API for `M2S1-07a` to implement S7 Recovery | **Partially resolved** | `verify_branch` and `mark_worktree(..., OwnedTree)` with `ino` and `index` checks make `WorktreeOp::Create` recovery implementable from `§3.5` alone. Residual gap: `WorktreeOp::Remove` recovery ("if nothing is at the path") still has no `§3.5` API to check absence without following ancestor links, since `verify_worktree` collapses absent/present/unreadable/symlink into `Err(Precondition)` and `atrium-daemon` has neither `rustix::fs` nor `unsafe` (New finding 1). |
| 3 | S7 Removal's `Failed`/`Missing` surprise forget and broken gone-folder handling | **Partially resolved** | Gone-folder handling (`S7:L687`, `L693`) and ordinary removal when a `Failed`/`Missing` folder is still Atrium's (`S7:L691`) fix the main round 2 regressions. Residual gaps: `§3.5` leaves `remove_worktree` unspecified on an absent path (New finding 1), and `S7:L691` still silently drops only the record without telling the user on a first `RemoveWorktree(false, Keep)` for `Missing` (when something non-Atrium or unreadable is at `path`) and on a repeated `(false, Keep)` after an unrelated `Failed` if the folder is unreadable or replaced (New finding 3). |
| 4 | S7 Marks' no-link rule omits `<path>` (and ancestors) and `<common_dir>/worktrees/<name>` | **Resolved** | `m2-stage1.md:L680` ("not in any part of `<path>`, nor for `worktrees`, `<name>`, these files or the mark") and `m2-stage1.md:L700` cover every component. |
| 5 | `LockFile` block on a `Missing` or replaced `Owned` worktree permanently wedges record, root, and workspace | **Resolved** | `m2-stage1.md:L806` (`RefreshWorktree` clears gone `LockFile` blocks first, without git, before S7 refuses the rest) and `m2-stage1.md:L818` close the wedge. |
| 6 | "Outside this promise" omits two limits; S4/S7 Test omit two new promises | **Resolved** | `m2-stage1.md:L694` states both limits (disk snapshot, copied `.git` under Use); `m2-stage1.md:L621` and `m2-stage1.md:L701` add both Test bullets. |

---

## New findings

### 1. [High] `§3.5` gives `atrium-daemon` no no-link way to check "if nothing is at its path" (needed for Removal and `Removing` recovery) and leaves `Git::remove_worktree` unspecified on an absent path
- **Section:** `§3.5` (`m2-stage1.md:L371-L372`), `S7` **Removal** (`m2-stage1.md:L687`, `m2-stage1.md:L691`), `S7` **Recovery** (`m2-stage1.md:L693`)
- **Concrete scenario:**
  1. `RemoveWorktree { discard_changes: false, branch: Force }` persists `state = Removing` and crashes before `git worktree remove` deletes `/wt/foo`. Before restart, `/wt` is renamed aside and replaced with a symlink `/wt -> /empty` (or `/wt` is `chmod 000`). On restart, Recovery (`m2-stage1.md:L693`) cannot call `remove_worktree` (`S9`), yet must decide "if nothing is at the path" vs "if something is" without following any link in `<path>` (`S7:L680`) and without misclassifying an unreadable ancestor (`EACCES`) or dangling symlink as absent.
  2. In `§3.5`, `verify_worktree` returns `Result<u64, GitError>`, collapsing absent (`ENOENT`), present-not-Atrium's, unreadable (`EACCES`), and symlink (`ELOOP`) into `Err(GitError::Precondition(String))`. Meanwhile, `Cargo.toml:L27` has `rustix` only with `features = ["process"]` (`§2:L94` restricts `rustix` `fs` to `atrium-git`, and `§2:L95` forbids `unsafe` in `atrium-daemon`). If `atrium-daemon` calls `std::fs::symlink_metadata(&wt.path)`, the symlinked ancestor `/wt -> /empty` is followed and returns `NotFound`, causing Recovery (or `RemoveWorktree`) to treat the symlinked path as gone, delete the branch, and remove the record. (Using `Path::exists()` additionally turns both dangling symlinks and `chmod 000` unreadable ancestors into `false`.)
  3. Independently, `§3.5:L372` (`remove_worktree`) says only `// W; compares owned last, right before git starts` without specifying whether `remove_worktree` returns `Ok(())` or `Err(Precondition)` when nothing is at `path` (existing `worktree.rs:L266` fails `safe_walk` with `Precondition`). Because `#68` (`atrium-git`) and `#9` (`atrium-daemon`) are separate tasks, `#68` returning `Err(Precondition)` while `#9` relies on `S7:L687` breaks gone-folder `RemoveWorktree(..., IfMerged | Force)` (and any `path` disappearing between a pre-check and `remove_worktree`).
- **Reproduced:** Verified by reading `m2-stage1.md:L94-L95`, `m2-stage1.md:L371-L372`, `m2-stage1.md:L680`, `m2-stage1.md:L687`, `m2-stage1.md:L693`, `Cargo.toml:L14-L28`, and `worktree.rs:L26-L78`, `worktree.rs:L266-L287`. (Not executed; see "What I ran and what I only read".)
- **Exact wording suggested:**
  In `§3.5` (`m2-stage1.md:L371-L372`):
  ```rust
  pub fn verify_worktree(&self, repo: &Repo, path: &Path, mark: &str) -> Result<Option<u64> /* Some(ino) if it has this mark; None if nothing is at path */, GitError>; // S7. Automatic-safe (no git); S7's no-link walk on `path`; None only on ENOENT with no link or unreadable/unsafe folder on the way; otherwise Precondition, and why, unless the worktree at `path` has this mark
  pub async fn remove_worktree(&self, ctx: &GitCtx, repo: &Repo, path: &Path, owned: OwnedTree<'_>, discard_changes: bool) -> Result<(), GitError>; // W; compares `owned` last, right before git starts; Ok without starting git if nothing is at `path` (same walk)
  ```
  *(Use requires `Ok(Some(_))`; Removal and `Removing` recovery treat `Ok(None)` as "nothing is at its path", `Ok(Some(ino))` with `ino == leaf.ino` as Atrium's to delete, and any other `Ok(Some(_))` or `Err` as "can't be shown to be Atrium's to delete / something is at the path".)*

---

### 2. [High] `§3.5` leaves `atrium-daemon` unable to record `WorktreeOp::Remove.branch_tip` and call `delete_branch` safely when the branch may already be missing, dangling-symbolic, or unreadable
- **Section:** `§3.5` (`m2-stage1.md:L363`, `m2-stage1.md:L365`), `§3.6` (`m2-stage1.md:L435`), `S7` **Removal** (`m2-stage1.md:L688`, `m2-stage1.md:L690`)
- **Concrete scenario:**
  1. Before removing the folder in `RemoveWorktree { branch: IfMerged | Force }`, `atrium-daemon` must record `WorktreeOp::Remove { branch_tip: Option<String>, .. }` (`m2-stage1.md:L435`) so `delete_branch` can enforce "at the recorded tip" (`m2-stage1.md:L688`), including across a crash.
  2. The only `§3.5` method to resolve `refs/heads/<wt.branch>` is `Git::resolve` (`m2-stage1.md:L363`), which in `repository.rs:L140-L154` returns the same untyped `Err(GitError::Failed { code: Some(128), .. })` for three distinct cases: (a) the branch was renamed or deleted (`Missing`), (b) `refs/heads/<wt.branch>` is a dangling symbolic ref (`refs/heads/foo -> refs/heads/unborn`), and (c) git failed to read refs (e.g. unreadable or corrupt `packed-refs`). (`verify_branch` cannot disambiguate either, because it returns `Precondition` for missing, dangling-symbolic, *and* unmarked branches.)
  3. Because `delete_branch` requires a non-optional `expected_tip: &str` (`m2-stage1.md:L365`, checked by `semantic()` in `lib.rs:L240`), `atrium-daemon` has no valid path:
     - propagating `resolve`'s `Err(Failed)` fails `RemoveWorktree(..., IfMerged | Force)` whenever an agent renamed or deleted the branch beforehand, contradicting `S7:L688`, `L690`, and Test `L707`–`L708`;
     - mapping `resolve`'s `Err(Failed)` to `branch_tip = None` and skipping `delete_branch` silently treats a dangling symbolic ref or a broken/unreadable `packed-refs` as `BranchDelete::Missing` — dropping the record and leaving the branch behind without telling the user, contradicting `S7:L688` + `L690`.
- **Reproduced:** Verified by reading `m2-stage1.md:L363-L366`, `m2-stage1.md:L435`, `lib.rs:L231-L270`, and `repository.rs:L80-L154` (where `head()` already uses `symbolic-ref --quiet` + `show-ref --verify --quiet` with exit code `1` to distinguish a missing ref from a git failure).
- **Exact wording suggested:**
  In `§3.5` (`m2-stage1.md:L365`):
  ```rust
  pub async fn delete_branch(&self, ctx: &GitCtx, repo: &Repo, branch: &str, expected_tip: Option<&str>, if_merged: bool, mark: &str) -> Result<BranchDelete, GitError>; // W, automatic-safe; every condition of S7, in its order; nothing is changed unless `Deleted` or an error says so; `None` (no tip recorded) gives `Missing` only when no ref (symbolic or direct) has this name, never deletes, and otherwise fails with S7's reason (`Changed` once the ref passes mark and checkout checks)
  ```
  *(Then `atrium-daemon` records `branch_tip = resolve(...).ok()` on `GitError::Failed` and always passes `branch_tip.as_deref()` to `delete_branch`, both in normal removal and in `Removing` recovery.)*

---

### 3. [Medium] `S7` "nobody gets stuck" silently drops only the record without telling the user on a first `RemoveWorktree(false, Keep)` for `Missing`, and on a repeated `(false, Keep)` after a non-ownership `Failed` when the folder is unreadable or non-Atrium
- **Section:** `S7` **Removal** (`m2-stage1.md:L687`, `m2-stage1.md:L691`), `S7` **Recovery** (`m2-stage1.md:L693`)
- **Concrete scenario:**
  1. **`Missing` (first request):** Discovery marks `Owned` `wt_1` as `Missing` while `/wt` is unmounted (or `chmod 000`). Later `/wt` is remounted unreadable (`chmod 000`, hiding Atrium's real worktree) or the user restores a copy / creates another folder at `/wt/foo`. On the user's **first** `RemoveWorktree { discard_changes: false, branch: Keep }`, `m2-stage1.md:L691` ("if a worktree is already `Failed` or `Missing` and what is at its path can't be shown to be Atrium's to delete, `RemoveWorktree` with `discard_changes: false` and `Keep` removes only the record") emits `WorktreeRemoved` and leaves the unreadable real worktree or restored/other folder on disk without telling the user anything was at `/wt/foo` (an unreadable Atrium worktree then reappears as `Discovered` once permissions return). Yet `Missing` does not need to be in `L691` at all: when a `Missing` worktree's folder is genuinely gone, `L687` ("If nothing is at its path, this step is done") already removes the record on the first request.
  2. **`Failed` after an unrelated failure (repeated request):**
     - *(a)* `Ready` `wt_1` fails `RemoveWorktree(false, Keep)` because of uncommitted changes → `Failed { message: "uncommitted changes" }`. Before the user retries, `/wt/foo` (or `/wt`) becomes unreadable (`chmod 000`) or is restored from a copy / replaced / symlinked. When the user retries `RemoveWorktree(false, Keep)` expecting deletion, `L691` sees `Failed` and silently removes only the record, leaving the folder on disk even though the user was never told it wasn't Atrium's or couldn't be read.
     - *(b)* `Ready` `wt_1` has an unreadable or replaced folder; `RemoveWorktree(false, Keep)` persists `Removing` and crashes before checking `/wt/foo`. Recovery (`L693`) sets `Failed` ("interrupted; folder still on disk") without checking ownership. When the user retries `RemoveWorktree(false, Keep)`, `L691` silently drops only the record without ever having told the user `/wt/foo` wasn't Atrium's.
- **Reproduced:** Verified against `m2-stage1.md:L687-L693`, `m2-stage1.md:L137`, and `0002_workspaces.sql:L39-L53`.
- **Exact wording suggested:**
  In `S7` **Removal** (`m2-stage1.md:L691`) — drop `or Missing` (zero protocol/store change; fixes scenario 1 completely):
  > - **nobody gets stuck:** if a worktree is already `Failed` and what is at its path can't be shown to be Atrium's to delete, `RemoveWorktree` with `discard_changes: false` and `Keep` removes only the record and touches no folder and no branch. Where the folder is still Atrium's, it is an ordinary removal. Blocks still refuse both (S13).

  In `S7` **Recovery** (`m2-stage1.md:L693`) — inspect the folder with `verify_worktree` (no git) so `Failed`'s message already tells the user when what is at the path isn't Atrium's (fixes scenario 2b):
  > An interrupted removal goes on with the branch and the record if nothing is at the path. If something is, it is `Failed` (saying whether what is there can still be shown to be Atrium's) and nothing more is deleted: a folder is only ever removed when the user asks (S9).

  *(Note on scenario 2a: because `WorktreeState::Failed { message }` is frozen with no typed reason and no separate forget command, a `Failed` worktree whose folder changes from Atrium's to unreadable/replaced *between* a git-remove failure and a retry still forgets on `(false, Keep)` unless either a persisted forget-ready marker/command is added or that residual case is explicitly accepted in `S7`.)*

---

### 4. [Low] `S7` **Test** omits a test bullet for a symbolic target branch (`refs/heads/<branch>` symbolic, refused and never dereferenced)
- **Section:** `S7` **What each mark allows** (`m2-stage1.md:L685`), `S7` **Removal** (`m2-stage1.md:L688`), `S7` **Test** (`m2-stage1.md:L696-L712`)
- **Concrete scenario:** `S7:L685` and `S7:L688` explicitly promise that a branch is deleted only if it is **not symbolic** and via `update-ref --no-deref -d` (preventing a marked symbolic `refs/heads/<branch> -> refs/heads/main` from deleting `refs/heads/main`). `S7` **Test** (`L709`) tests only a symbolic **main checkout** `HEAD` under `IfMerged`, not a symbolic target branch under `delete_branch`. Without a Test line, neither `#68` nor `M2S1-13b` is required to test symbolic target branch refusal or `--no-deref`.
- **Reproduced:** Verified by reading `m2-stage1.md:L685-L712`.
- **Exact wording suggested:**
  In `S7` **Test** (after `m2-stage1.md:L707`), add:
  > - a symbolic branch under the recorded name (even with the mark) is refused, and its target branch stays;

---

## Improvable wording (non-blocking)

- `§2` (`m2-stage1.md:L83`): names `OwnedTree` in `#68`'s row but omits `BranchDelete` (already covered by "and the changed signatures", cleaner to list both).
- `§3.5` (`m2-stage1.md:L370`): `mark_worktree`'s comment ("git's folder for it has no `index` yet") could note "(regular file, no link)" to match `S7:L680`.
- `S7` **Test** (`m2-stage1.md:L700`): mentions "git's folder for it" (`<name>`) without naming `worktrees` itself, though `S7:L680` forbids links on both.
- `S7` **Test** (`m2-stage1.md:L706`): "another device number changes nothing" could say "for a marked worktree, another device number changes nothing" to avoid seeming to contradict `remove_empty_leaf`'s `(dev, ino)` rule in `S7:L684`.
- `S7` **Test** (`m2-stage1.md:L696-L712`): adding an explicit mention of an unreadable mark/folder (`S7:L682`) and a gone folder still listed as checked out (`prunable` → `Failed`, then `Keep`) would tighten test alignment.

---

## Point 2: `RemoveWorktree` matrix (short)

Preconditions common to all rows: `Main`/`Discovered` always refuse (`Precondition`); any live session, terminal, run, git op, or S13 block always refuses (`Busy`/`Blocked`) — `LockFile` blocks now clear via `RefreshWorktree` even on gone/replaced worktrees (`S13:L806`).

**Branch sub-matrix** (applies whenever the folder step completes — either Atrium's folder was deleted or nothing was at `path` — and `branch` is `IfMerged` or `Force`):

| Branch state | `Keep` | `IfMerged` | `Force` | Deletes non-Atrium? | Can get out? | Does less silently? |
|---|---|---|---|---|---|---|
| Present (marked, direct, not checked out, at tip, merged) | Kept; record goes | `Deleted`; record goes | `Deleted`; record goes | No | Yes | No |
| Missing (deleted/renamed) | Untouched; record goes | `Missing`; record goes *(F2 if missing before start)* | `Missing`; record goes *(F2)* | No | Yes | No *(unless F2 swallows repo error/dangling symref)* |
| Unmarked (or wrong/double mark or symbolic) | Kept; record goes | `Err(Precondition)` → `Failed` | `Err(Precondition)` → `Failed` | No | Yes (retry `(false, Keep)`) | No |
| Checked out (in main, another wt, or `prunable` gone wt) | Kept; record goes | `Err(Precondition)` → `Failed` | `Err(Precondition)` → `Failed` | No | Yes (`(false, Keep)`, or switch/prune + retry) | No |
| Moved (tip ≠ recorded tip) | Kept; record goes | `Err(Changed)` → `Failed` | `Err(Changed)` → `Failed` | No | Yes (`(false, Keep)`, or retry) | No |
| Not merged (incl. main detached, unborn, non-`refs/heads/`, same branch) | Kept; record goes | `NotMerged` (kept); record goes | `Deleted`; record goes | No | Yes | No (`IfMerged` means keep if unmerged) |

**State × Folder × `RemoveWorktree` form matrix:**

| State | Folder | `(false, Keep)` | `(true, Keep)` | `(false/true, IfMerged/Force)` | Deletes non-Atrium? | Can get out? | Does less silently? |
|---|---|---|---|---|---|---|---|
| `Creating` | Any | Refused (`Busy`); after crash Recovery → `Ready`/`Failed` | Same | Same | No | Yes (wait / recovery) | No |
| `Removing` | Any | Refused (`Busy`); after crash Recovery → branch+record (if gone) or `Failed` (if present) *(F1)* | Same | Same | No | Yes (wait / recovery) | No |
| `Ready` | Present & Atrium's | `git worktree remove` → record goes (or `Failed` on dirty/lock) | `git worktree remove --force` → record goes (or `Failed`) | `git worktree remove [--force]` → Branch sub-matrix | No | Yes | No |
| `Ready` | Present & not Atrium's / Unreadable | Nothing deleted → `Failed` with reason *(F1 for ancestor link / `EACCES`)* | Same | Same | No | Yes (then `(false, Keep)`) | No |
| `Ready` | Gone | Skip folder *(F1)* → record goes | Same | Skip folder *(F1)* → Branch sub-matrix | No | Yes | No |
| `Missing` | Present & Atrium's | Ordinary removal (same as `Ready` + Atrium's) | Same | Same | No | Yes | No |
| `Missing` | Present & not Atrium's / Unreadable | **Record dropped only, folder left untouched without warning (F3)** | Nothing deleted → `Failed` | Nothing deleted → `Failed` | No | Yes | **Yes on `(false, Keep)` (F3)** |
| `Missing` | Gone | Skip folder *(F1)* → record goes | Same | Skip folder *(F1)* → Branch sub-matrix | No | Yes | No |
| `Failed` | Present & Atrium's | Ordinary removal (same as `Ready` + Atrium's) | Same | Same | No | Yes | No |
| `Failed` | Present & not Atrium's / Unreadable | Record dropped only, folder & branch untouched *(silent if `Failed` was from dirty/lock/crash-recovery: F3)* | Nothing deleted → stays `Failed` | Nothing deleted → stays `Failed` | No | Yes (`(false, Keep)`) | **Yes on `(false, Keep)` after non-ownership `Failed` (F3)** |
| `Failed` | Gone | Skip folder *(F1)* → record goes | Same | Skip folder *(F1)* → Branch sub-matrix | No | Yes | No |

---

## Points 3 and 4 (summary)

- **Point 3 (implementable from `§3.5` alone for `#68` and `#9`, including recovery):**
  - `atrium-host` (`ProcessRecorder::start`), `atrium-checks` (`Runner` calling `start(id, false, ...)` under `Runner::state` with leaf-lock ordering), `atrium-git`'s `start`/`cleanup` wiring, and `atrium-daemon`'s `WorktreeOp::Create` recovery (`verify_branch`, `worktrees`, `mark_worktree(..., OwnedTree)`, `remove_empty_leaf`, `delete_branch`) and `LockFile` clearing are all cleanly implementable from `§3.5`.
  - Two gaps prevent `#68` and `#9` from implementing `RemoveWorktree` and `WorktreeOp::Remove` recovery from `§3.5` alone without ambiguity or bypassing S7's no-link/ref rules: **New finding 1** (`verify_worktree` / `remove_worktree` on absent vs symlinked/unreadable paths) and **New finding 2** (`resolve` + `delete_branch(..., expected_tip: &str)` on missing / dangling-symbolic / unreadable branches).
- **Point 4 (promise ↔ Test line bijection):**
  - Every new Test line in `S4`, `S7`, and `S13` follows from a promise in `§3.5`/`§4`.
  - Every new promise in `S2`, `S3`, `S4`, `S7`, `S9`, and `S13` is covered by a Test line except one: symbolic target branch refusal / `update-ref --no-deref -d` (`S7:L685`, `L688`) has no bullet in `S7` **Test** (**New finding 4**).

---

## What I ran and what I only read

- **Ran:**
  - `git rev-parse HEAD`, `git status --short`, `git log --oneline -n 5`, `git diff c473e590..HEAD -- docs/contracts` (full, piped through `wc -l` and `sed -n`), `git diff origin/dev...HEAD --stat -- docs/contracts` and `git diff origin/dev...HEAD -- docs/contracts` (full, via `sed -n`), `find crates -maxdepth 4 -name '*.rs'`, and targeted `git grep -n` queries against `docs/contracts/m2-stage1.md`, `crates/atrium-host/src/`, and `crates/atrium-checks/src/`.
- **Commands denied by the worker policy hook (not worked around):**
  - Reading truncated command output under `<appDataDir>/brain/.../.system_generated/steps/...` ("path outside the worktree") and redirecting to `/tmp/...` ("redirect outside the worktree").
  - `git grep -n -E '...|...'` ("could not parse command").
  - Local `git` reproduction scripts under `target/scratch-r3-git/` via `python3` heredoc / multiline `-c` ("absolute paths outside the worktree are not allowed: /" and "could not parse command"), `env` ("'env' is not on the worker allowlist"), and `git -C` ("git -C is not allowed"). Because `git -C` and `env` were denied, no live `git` commands were executed in `target/` during round 3.
  - `nl` ("'nl' is not on the worker allowlist").
- **Only read (not run):**
  - `issue68-contract-neon-r2.md`, `m2-stage1.md` (`§2`, `§3`, `§3.1`–`§3.6`, `S1`–`S18`, `§5`–`§8`), `crates/atrium-git/Cargo.toml`, `crates/atrium-daemon/Cargo.toml`, `crates/atrium-git/src/lib.rs`, `crates/atrium-git/src/worktree.rs`, `crates/atrium-git/src/repository.rs`, `crates/atrium-git/src/runner.rs`, `crates/atrium-git/src/push.rs`, `crates/atrium-git/src/commit.rs`, `crates/atrium-git/src/merge.rs`, `crates/atrium-host/src/supervise.rs`, `crates/atrium-checks/src/runner.rs`, `crates/atrium-core/schema/0002_workspaces.sql`, `crates/atrium-core/src/lib.rs`, `crates/atrium-core/src/store/workspaces.rs`, `crates/atrium-daemon/src/workspaces.rs`, and `crates/atrium-daemon/src/worktrees.rs`.
  - Worktree verified clean (`git status --short` empty, HEAD unchanged at `b5a473a2537609e9103e9c47b8a6778f6bd3b824`).
