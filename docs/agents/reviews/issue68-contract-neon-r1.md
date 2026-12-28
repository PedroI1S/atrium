# Issue 68 contract review, round 1

- **Reviewer:** Gemini 4 Neon via agy
- **Commit:** `0e4c9141` (`0e4c9141fb2de49f3a094844f11ca259adf65b03`)
- **Diff reviewed:** `git diff origin/dev...HEAD` (`docs/contracts/m2-stage1.md`)
- **Verdict:** **request changes**

---

## Findings

### 1. [High] `ProcessRecorder::start` cannot distinguish a write's cleanup from a primary write or a concurrent read on the same root
- **Section:** `§3.5` (`docs/contracts/m2-stage1.md:L303-L315`), `S13` (`docs/contracts/m2-stage1.md:L766-L774`)
- **Concrete scenario:**
  1. A `Commit` or `Merge` holds root `R`'s write lock, calls `recorder.intent(ProcessOwner::Git { op: Some(op_1), root: Some(R), .. })`, and pauses between `intent` and `start` for `git commit` or `git merge`. The daemon begins stopping (`Phase::Stopping`). S13 requires `start` to refuse the primary write (`git commit`/`git merge`) while allowing the cleanup of an in-flight write that holds its root (`git merge --abort`, `restore_index`, post-write checks).
  2. In `crates/atrium-git/src/commit.rs:L16-L22`, `cleanup_ctx` clones `ctx.owner` unchanged, and `ProcessRecorder::start(&self, id: ProcessId, spawn: &mut dyn FnMut()) -> bool` receives only `id`. The daemon therefore sees the exact same `ProcessOwner` for `git merge` and `git merge --abort`, and the exact same `ProcessOwner::Git { op: None, root: Some(R), .. }` for a worktree write's cleanup (`create_branch`/`delete_branch`/`add_worktree`) and an unrelated concurrent read (`status`/`diff_summary`) on `R`.
  3. Because the daemon creates one `Git` instance with one `ProcessRecorder`, there is no channel through `GitCtx`, `ProcessOwner`, or `start` to separate (i) `cleanup_ctx` processes from primary writes, (ii) worktree writes (`op: None`) from concurrent reads (`op: None`), or (iii) an attached write's cleanup from a dropped CR-38 future's detached cleanup if another write holds `R`. In addition, if a task was already inside `start` when stopping began, the daemon must wait for every `ProcessId` that passed `start` to finish before closing its work, and `start`'s lock must be a leaf lock (never held across calls into `atrium_checks::Runner`, which holds `Inner::state` in `crates/atrium-checks/src/runner.rs:L475-L484` across `spawn`; an `RwLock` also avoids serializing `Runner::state` behind a 3 s `Pty::spawn` failure in `crates/atrium-host/src/pty.rs:L176-L179`).
- **Reproduced:** Traced in code (`crates/atrium-host/src/supervise.rs:L1896-L1920`, `crates/atrium-git/src/commit.rs:L16-L22`, `crates/atrium-git/src/merge.rs:L107-L178`, `crates/atrium-git/src/runner.rs:L206-L235`, `crates/atrium-checks/src/runner.rs:L473-L486`, `crates/atrium-host/src/pty.rs:L163-L250`); not executed (`start` is not implemented yet).
- **Exact wording suggested:**
  In `§3.5` (`ProcessRecorder`):
  ```rust
  /// The last decision, right before the process starts (#68). `cleanup` is true only for the post-write cleanup
  /// or verification of a write (`atrium-git`'s `cleanup_ctx`); every read, check, terminal and primary write passes
  /// `false`. Either runs `spawn` exactly once, on this thread, and answers true, or never runs it and answers false:
  /// then nothing was started, and the caller clears the row. What the implementation closes is closed for good when
  /// its closing returns: no `spawn` is running then, and none runs later.
  /// Synchronous and short: it looks at no disk, takes only its own leaf lock (never one held across calls into
  /// `Runner`, `Git` or `Pty`), and waits at most for closing or another `start` (a read/write lock lets concurrent
  /// `start`s run without waiting on a slow `Pty::spawn`). `spawn` only starts the process.
  fn start(&self, id: ProcessId, cleanup: bool, spawn: &mut dyn FnMut()) -> bool;
  ```
  In `S13` step 2:
  > 2. `start`, with `spawn_recorded` (or `Pty::spawn`) inside it. Once the daemon is stopping, it refuses every `cleanup = false` call and allows `cleanup = true` only while a write still holds that root's write lock; after awaiting all in-flight work and every process that already passed `start`, it closes its work and refuses everything. So no process starts after that, whatever was waiting between `intent` and here. A refusal starts nothing and is followed by `clear`. If the spawn fails, `clear` only when its `cleanup` is `Verified`, otherwise `unverified` (CR-33);

---

### 2. [High] Users are permanently stuck with an unremovable `Owned` worktree record whenever a foreign, failed, restored, or remounted folder exists at `path`
- **Section:** `S7` (`docs/contracts/m2-stage1.md:L673-L686`), `§3.4` (`docs/contracts/m2-stage1.md:L276-L286`)
- **Concrete scenario:**
  1. An `Owned` worktree `wt_1` exists at `/wt/foo`, and any of the following occurs:
     - the user replaces `/wt/foo` with another folder or moves another worktree into `/wt/foo`, or prunes and re-adds a worktree at `/wt/foo`;
     - `CreateWorktree` crashes mid-`add_worktree` (leaving a non-empty, unmarked folder and `WorktreeState::Failed`), or `RemoveWorktree` crashes mid-`git worktree remove` after `.git` is deleted;
     - the user restores the worktree from backup, copies it to another disk, or remounts a filesystem whose `st_dev` changes (FUSE, NFS, tmpfs, macOS external volume), changing `LeafId`.
  2. `/wt/foo` still exists on disk, so it is neither Atrium's nor "gone". By S7 **Use**, all operations on `wt_1` are refused. By S7 **Removal**, `RemoveWorktree` refuses ("the folder was replaced") because the only escape hatch is "if the folder is gone, the record can still be removed".
  3. `§3.4` has no command or flag to drop a worktree record without deleting the folder. The user cannot get rid of the dead record without manually removing or moving the foreign folder outside Atrium (impossible if they want to keep it there!) or running `RemoveRoot` (which wipes every worktree and archives every thread in that root). Because `worktrees.path` is `UNIQUE` (`crates/atrium-core/schema/0002_workspaces.sql:L40-L43`), the stuck record also blocks discovering any replacement worktree at `/wt/foo`.
  4. A related gap exists on branch retention: when the folder is removed (or gone) and the branch stays (unmerged under `IfMerged`, agent-renamed, or missing/different mark), S7 says "the thing stays, and the message says what the user can do", but `WorktreeRemoved { worktree_id }` has no message field and S7 does not say whether the record is removed or left in `Failed { message }` (leaving it `Failed` would break ordinary Archive → `IfMerged` on an unmerged or agent-renamed branch).
- **Reproduced:** Verified in `docs/contracts/m2-stage1.md:L262-L288`, `docs/contracts/m2-stage1.md:L673-L686`, and `crates/atrium-core/schema/0002_workspaces.sql:L40-L52`.
- **Exact wording suggested:**
  In `§3.4`, add a record-only escape hatch (e.g. `ForgetWorktree { worktree_id }` or `forget_only: bool` on `RemoveWorktree`) and an optional note on `WorktreeRemoved`:
  ```rust
  ForgetWorktree { worktree_id } // removes only an Owned record whose folder is not Atrium's or Failed; touches no folder or branch
  // Server messages: WorktreeRemoved { worktree_id, #[serde(default, skip_serializing_if = "Option::is_none")] note: Option<String> }
  ```
  In `S7` **Removal**:
  > - if the folder is gone, the record can still be removed, and the branch by its own rule;
  > - if the folder exists and is not Atrium's (replaced, restored/remounted, or left non-empty by a failed creation or removal), `RemoveWorktree` refuses to delete the folder and tells the user they can remove the folder manually or forget the record (`ForgetWorktree`), which removes only Atrium's record (requiring no live session, terminal, run, op or block) and touches no folder or branch;
  > - once the folder is removed (or gone), the worktree record is removed even when the branch stays (unmerged, renamed, checked out, or missing/different mark); if the user requested deletion and the branch stayed for a mark or deletion failure, `WorktreeRemoved.note` carries why and what the user can do.

---

### 3. [High] Branch names containing `]` silently retain `branch.<name>.atrium-id` across `git branch -m` and `git branch -D`, defeating (c)
- **Section:** `S7` (`docs/contracts/m2-stage1.md:L675`), `§3.5` (`docs/contracts/m2-stage1.md:L361`)
- **Concrete scenario:**
  1. `[worktree] branch_prefix = "a]b/"` in `atrium.toml` (accepted by `crates/atrium-checks/src/parser.rs:L258-L262`) or a direct call `create_branch(..., "a]b", ..., "wt_1")` passes `git check-ref-format refs/heads/a]b` and writes `[branch "a]b"]\n\tatrium-id = wt_1` to `.git/config`.
  2. The user runs `git branch -m a]b renamed` or `git branch -D a]b`. Git exits 0 with no warning, renames/deletes the ref, and **leaves `[branch "a]b"] atrium-id = wt_1` untouched in `.git/config`** (a git config-section parser quirk on `]`).
  3. The user later creates a new branch `a]b`. It inherits `atrium-id = wt_1`, and Atrium deletes the user's new branch on `RemoveWorktree`, breaking (c) and S7's statement that "`git branch -m` takes it along to the new name, and `git branch -D` removes it."
- **Reproduced:** **Yes**, on `git version 2.56.1` in `target/scratch-review-68`. Tested every printable ASCII character (32–126) accepted by `git check-ref-format`; `]` was the sole failing ASCII character, reproducing on both `a]b` and `a]b/slug` for both `git branch -m` and `git branch -D`.
- **Exact wording suggested:**
  In `§3.5` (`create_branch` comment):
  > `pub async fn create_branch(&self, ctx: &GitCtx, repo: &Repo, branch: &str, at: &str, mark: &str) -> Result<(), GitError>; // W, automatic-safe; fails if it exists; Invalid if `branch` contains `]`; Ok only once it is marked (S7)`
  In `S7` **Marks** (`the branch`):
  > - **the branch:** `branch.<name>.atrium-id` in the repository's own configuration, written right after Atrium has created the branch (Atrium refuses `]` in branch names it creates, because git's `branch -m` and `branch -D` silently leave `[branch "...]..."]` sections behind). `git branch -m` takes it along to the new name, and `git branch -D` removes it.

---

### 4. [High] `WorktreeRecord.branch` is not marked immutable for `Owned` worktrees, allowing discovery/refresh to delete a renamed branch
- **Section:** `§3.6` (`docs/contracts/m2-stage1.md:L406-L409`), `S7` (`docs/contracts/m2-stage1.md:L676-L677`)
- **Concrete scenario:**
  1. Atrium creates an `Owned` worktree `wt_1` on `atrium/foo` (`WorktreeRecord.branch = Some("atrium/foo")`, `branch.atrium/foo.atrium-id = wt_1`).
  2. An agent renames the branch (`git branch -m atrium/foo keep-me`), which S7 **Use** permits. `git branch -m` moves `branch.keep-me.atrium-id = wt_1` to `keep-me`.
  3. On the next `RefreshWorktree` or daemon restart discovery, because `WorktreeRecord` (`§3.6` and `crates/atrium-core/schema/0002_workspaces.sql:L44-L47`) marks `leaf` as `Owned: kept for the record's life` but places no immutability rule on `branch` (and `WorktreeSummary.branch` shows the live branch), `M2S1-07a` naturally updates `WorktreeRecord.branch = Some("keep-me")`.
  4. When the user removes `wt_1` with branch deletion, `keep-me` now matches both "the name in the record" and `branch.keep-me.atrium-id == wt_1`, so **Atrium deletes the renamed branch `keep-me`**, contradicting S7's Test ("a branch renamed, deleted or replaced under its old name stays").
- **Reproduced:** Verified against `docs/contracts/m2-stage1.md:L406-L409`, `crates/atrium-core/src/lib.rs:L299-L313`, and `crates/atrium-core/schema/0002_workspaces.sql:L40-L52`; `git branch -m` config carry-over reproduced on `git 2.56.1`.
- **Exact wording suggested:**
  In `§3.6`:
  > `pub branch: Option<String> /* Owned: the branch Atrium created, kept for the record's life (S7); the live branch is transient in WorktreeSummary.branch */,`
  In `S7` **What is Atrium's**:
  > A branch, only under the creation-time name kept in the record (discovery and refresh never overwrite an `Owned` record's stored branch), not symbolic, and with its mark.

---

### 5. [High] Branch-mark `git config` scope, multivar handling, and S9's automatic-safe list are inconsistent/underspecified
- **Section:** `S7` (`docs/contracts/m2-stage1.md:L675`), `S9` (`docs/contracts/m2-stage1.md:L710`), `§3.5` (`docs/contracts/m2-stage1.md:L361-L362`)
- **Concrete scenario:**
  1. **Scope (`--local --no-includes`):** S9 names `config --get` and S7 does not specify flags. Plain `git config --get branch.<name>.atrium-id` reads `~/.gitconfig`, `[include]`/`[includeIf]` files, `-c` flags, and `config.worktree` (under `extensions.worktreeConfig = true`). Meanwhile `git branch -D` only edits `<common_dir>/config` and leaves `config.worktree` and included files untouched. A mark in global/included config can match in another repository at the root's path (re-opening (b)), and a mark in `config.worktree` survives `git branch -D`.
  2. **Multivars (`--get-all` / `--replace-all` / `--unset-all`):** After `git branch -M atrium/a atrium/b` (where `a` has `wt_aaa` and `b` has `wt_bbb`), `.git/config` holds both `atrium-id = wt_aaa` and `atrium-id = wt_bbb` under `[branch "atrium/b"]`. `git config --local --get` silently returns only the last entry (`wt_bbb`, falsely matching `wt_bbb` even though `atrium/a` replaced it!), and `git config --local --unset` fails with exit 5 (`has multiple values`). Similarly, writing with plain `git config --local` fails with exit 5 if a stale multivar exists.
  3. **S9 contradiction:** `create_branch` is marked `automatic-safe` in `§3.5` and now writes `branch.<name>.atrium-id`, yet S9's parenthetical only adds "the removal of a branch's mark", omitting writing it.
- **Reproduced:** **Yes**, on `git 2.56.1` in `target/scratch-review-68`:
  - `git config --get` returned marks from `GIT_CONFIG_GLOBAL`, `[include]`, and `config.worktree`; `git branch -D` deleted only `.git/config`'s section and left `config.worktree` and included files intact.
  - `git config --local --no-includes --get-all` read only `<common_dir>/config` (ignoring global, includes, `-c`, and `config.worktree` even with `core.repositoryformatversion = 1` + `extensions.worktreeConfig = true`).
  - `git branch -M atrium/a atrium/b` produced two `atrium-id` entries; `--get` returned `wt_bbb`; `--unset` exited 5; `--unset-all` exited 0.
- **Exact wording suggested:**
  In `S7` **Marks** (`the branch`):
  > - **the branch:** `branch.<name>.atrium-id` in the repository's own `<common dir>/config` (`git config --local --no-includes`, never global, system, included or `config.worktree` files), written with `--replace-all` right after Atrium has created the branch, checked with `--get-all` requiring exactly one entry equal to the `WorktreeId` (multiple entries count as ambiguous and refuse deletion), and removed with `--unset-all`.
  In `S9`:
  > - **Without a user action**, the daemon runs only the methods marked automatic-safe in §3.5 (`version`, `rev-parse`, `worktree list --porcelain`, `config --get` and `config --local --no-includes` for a branch's mark, `symbolic-ref` and `show-ref` to read, `check-ref-format`, and `branch`/`update-ref` for recovery's ref operations).

---

### 6. [Medium] "Outside this promise" omits reproduced git operations that leave a branch mark orphaned
- **Section:** `S7` (`docs/contracts/m2-stage1.md:L685`)
- **Concrete scenario:**
  1. **`git branch -M` / `git branch -C`:** Running `git branch -M user/b atrium/a` (or `-C`) overwrites Atrium's branch `atrium/a` with `user/b`, **while keeping `[branch "atrium/a"] atrium-id = wt_aaa` intact in `.git/config`** (even if `user/b` has its own config section — git appends a second `[branch "atrium/a"]` section). Because `RemoveWorktree` snapshots `branch_tip` at removal time, Atrium later deletes `user/b`'s commits under `atrium/a`.
  2. **Locked `.git/config` (`config.lock`):** When `.git/config.lock` exists, `git branch -D atrium/ro` deletes `refs/heads/atrium/ro`, prints `warning: update of config-file failed`, **exits 0**, and leaves `branch.atrium/ro.atrium-id` in `.git/config`. `git branch -m atrium/ro renamed` renames the ref, exits 128 (`branch is renamed, but update of config-file failed`), and leaves `branch.atrium/ro.atrium-id` in `.git/config`. Recreating `atrium/ro` inherits the orphaned mark.
  3. **`git checkout -B` / `git switch -C` / `git branch -f`:** Resetting an existing Atrium branch to another commit preserves its mark.
  4. **Case-insensitive filesystems (macOS APFS):** If a created branch name contains uppercase letters (possible via `atrium.toml`'s `branch_prefix`), `git branch -D <different-case>` deletes the loose ref without matching the case-sensitive `[branch "<name>"]` section in `.git/config`.
- **Reproduced:** **Yes** for (1), (2), and (3) on `git 2.56.1` in `target/scratch-review-68` (plus case-sensitive config subsection matching; APFS loose-ref collision inferred from Linux test + APFS semantics).
- **Exact wording suggested:**
  In `S7` **Outside this promise**:
  > - **Outside this promise:** somebody with the user's account who copies or forges a mark on purpose, a copy of the whole repository put in its place, a branch that was copied (`git branch -c`/`-C`), force-overwritten (`git branch -M`, `git checkout -B`, `git switch -C`, `git branch -f`), deleted with `update-ref`, or deleted/renamed while `.git/config` was locked (`config.lock`) or under a different letter case on a case-insensitive file system and then given the old name again, and another program that changes the folder or the ref while git is already running (S3).

---

### 7. [Medium] `IfMerged`'s symbolic-main check fails on git 2.39 with standard git commands, and `delete_branch` leaves `merged_into`, check order, and `--no-deref` underspecified
- **Section:** `S7` (`docs/contracts/m2-stage1.md:L681-L682`), `§3.5` (`docs/contracts/m2-stage1.md:L362`)
- **Concrete scenario:**
  1. Main checkout has `.git/HEAD` = `ref: refs/heads/sym` and `.git/refs/heads/sym` = `ref: refs/heads/main`. S7 says "`IfMerged` means merged into the branch that is checked out in the main checkout at that moment. If that is none, the same one or a symbolic one, the branch stays."
  2. `git symbolic-ref HEAD`, `git branch --show-current`, `git worktree list --porcelain`, `git rev-parse --symbolic-full-name HEAD`, and `git for-each-ref` **all dereference `refs/heads/sym` to `refs/heads/main`**. Detecting `refs/heads/sym` via git requires `git symbolic-ref --no-recurse HEAD`, which was added in **git 2.40** and fails under `GIT_MIN_VERSION = (2, 39)` (M2S1-02 req. 1). On git 2.39 only the `files` backend exists so reading `<common_dir>/HEAD` directly works; on git ≥ 2.45 with `reftable`, `.git/HEAD` is `ref: refs/heads/.invalid` so `--no-recurse` must be used there.
  3. Existing `crates/atrium-git/src/lib.rs:L230-L270` accepts any commit-ish in `merged_into: Option<&str>` (without refusing `into == branch`, symbolic `into`, or non-`refs/heads/` refs) and calls `git update-ref -d` **without `--no-deref`** — which deletes the *target* of a symbolic ref if one slips in.
  4. S7 also does not explicitly state that `delete_branch` verifies all preconditions (`not symbolic`, `mark`, `expected_tip`, `checked out nowhere`, `IfMerged`) **before** unsetting `branch.<name>.atrium-id` (otherwise a normal unmerged `IfMerged` check would strip the mark).
- **Reproduced:** **Yes**, on `git 2.56.1` in `target/scratch-review-68`: every recursive command printed `refs/heads/main`/`main`; `--no-recurse` printed `refs/heads/sym`; `reftable` `.git/HEAD` contained `ref: refs/heads/.invalid\n`; `git update-ref -d refs/heads/sym <tip>` (no `--no-deref`) deleted `refs/heads/main`.
- **Exact wording suggested:**
  In `§3.5`, consider replacing `merged_into: Option<&str>` with `if_merged: bool` so `atrium-git` enforces S7 directly (making bug (d) impossible by construction):
  ```rust
  pub async fn delete_branch(&self, ctx: &GitCtx, repo: &Repo, branch: &str, expected_tip: &str, if_merged: bool, mark: &str) -> Result<(), GitError>; // W, automatic-safe; Precondition without that mark, if symbolic, or if `if_merged` fails (S7)
  ```
  (If keeping `merged_into: Option<&str>`, specify that `delete_branch` requires `merged_into` to be a local branch name distinct from `branch` and non-symbolic, resolved as `refs/heads/<into>`.)
  In `S7` **Removal**:
  > - the branch is deleted only if the user asked for it, it is Atrium's, it is checked out nowhere, it is at the recorded tip, and (for `IfMerged`) the merge check holds. Once all of those pass, its mark is removed right before `update-ref --no-deref -d` deletes the ref, so no mark outlives its branch and a refused check never strips the mark. If the deletion then fails, the branch stays and is the user's;
  > - `IfMerged` means merged into the branch that is checked out in the main checkout at that moment (checked without dereferencing a symbolic branch: `symbolic-ref --no-recurse HEAD` on git ≥ 2.40, or reading `<common dir>/HEAD` on git 2.39, then verifying the target ref is not symbolic). If that is none, the same one or a symbolic one, the branch stays. The base chosen for Changes (S18) decides nothing here. `Force` gives up only this condition.

---

### 8. [Medium] S7 Recovery can adopt a user-created worktree if a crash happened before `create_branch` (`branch_created == false`)
- **Section:** `S7` (`docs/contracts/m2-stage1.md:L684`)
- **Concrete scenario:**
  1. `CreateWorktree` creates the empty leaf (`LeafId`), stores `WorktreeRecord { state: Creating, leaf: Some(leaf), op: Some(Create { branch: "atrium/foo", branch_created: false, .. }) }`, and crashes before `create_branch`.
  2. While the daemon is stopped, the user manually creates their own branch `atrium/foo` (unmarked) and runs `git worktree add <path> atrium/foo` into that empty folder (preserving `LeafId`).
  3. On restart, S7 Recovery says: "A creation that ended between git and the mark becomes `Ready` if the worktree is complete and on the record's branch, with the stored `LeafId`, and is marked then, which deletes nothing." Because this omits checking `branch_created == true`, the branch's mark, and that the worktree has no foreign mark, recovery marks and adopts the user's manually-created worktree as `Owned`.
- **Reproduced:** Traced against `docs/contracts/m2-stage1.md:L684` and `crates/atrium-core/src/lib.rs:L291-L298`.
- **Exact wording suggested:**
  In `S7` **Recovery**:
  > A creation that ended between git and the mark becomes `Ready` only if `branch_created` is true, the record's branch carries this `WorktreeId`'s mark, the worktree is complete and on that branch with the stored `LeafId`, and `worktree_mark` is `None` or already this `WorktreeId`; it is marked then, which deletes nothing. Otherwise it is `Failed`, and a folder that isn't empty stays. A branch that was created and not yet marked stays too.

---

### 9. [Medium] S7 Use omits terminals (`OpenTerminal`) and conflicts with S2's `may_start` checklist
- **Section:** `S7` (`docs/contracts/m2-stage1.md:L677`, `docs/contracts/m2-stage1.md:L690`), `S2` (`docs/contracts/m2-stage1.md:L565-L569`)
- **Concrete scenario:**
  1. An `Owned` worktree is moved away with `git worktree move` and another folder/worktree is moved into its path. S7 **Use** says "every session, check and git operation in an `Owned` worktree first requires its folder to be Atrium's" (and Test says "gets no commit, session or check"), omitting **terminals** (`OpenTerminal`), even though S7 **Removal** lists all four ("session, terminal, run or operation").
  2. A check run is enqueued while the `Owned` folder is valid, sits queued while another worktree is moved into its path, and then reaches `RunSink::may_start`. S2 explicitly says "`may_start` checks **three** things" (trusted hash, blocks, store writable), omitting S7's ownership check — so an implementer following S2 only checks ownership at enqueue and lets the queued check run in the moved-in worktree.
- **Reproduced:** Verified in `docs/contracts/m2-stage1.md:L565-L569` and `docs/contracts/m2-stage1.md:L677-L690`.
- **Exact wording suggested:**
  In `S7` **Use** and **Test**:
  > - **Use:** every session, terminal, check and git operation in an `Owned` worktree first requires its folder to be Atrium's.
  > - a worktree that git moved away, with another one moved into its place, gets no commit, push, session, terminal or check (including one that was already queued);
  In `S2` **At start**:
  > - **At start**, `may_start` checks four things:
  >   - the root's trusted hash still equals the run's; otherwise `Reject` ("configuration changed since it was queued");
  >   - for an `Owned` worktree, its folder is still Atrium's (S7); otherwise `Reject` ("the folder was replaced");
  >   - no block covers the run's worktree, root or slot; otherwise `Hold`;
  >   - the store is writable; otherwise `Hold`.

---

### 10. [Medium] Non-git worktree mark parsing (`worktree_mark` / `mark_worktree`) omits relative worktree paths, `O_NOFOLLOW`/containment rules, `GitError` variants, and a shared `OwnedTree` verifier
- **Section:** `§3.5` (`docs/contracts/m2-stage1.md:L353-L369`), `S7` (`docs/contracts/m2-stage1.md:L674`)
- **Concrete scenario:**
  1. When `worktree.useRelativePaths = true` (git 2.48+, e.g. in a user's `~/.gitconfig` or repo config), `<wt>/.git` contains a relative path (`gitdir: ../repo/.git/worktrees/wt`) resolved relative to `<wt>`, and `<common_dir>/worktrees/wt/gitdir` contains a relative path (`../../../../wt/.git`) resolved relative to `<common_dir>/worktrees/wt`. Because `worktree_mark`/`mark_worktree` run no git, an implementer assuming absolute paths breaks every repository using relative worktree paths.
  2. The contract leaves unstated: (a) `safe_walk` + `O_NOFOLLOW` on `.git`, `gitdir`, and `atrium` (preventing symlink tricks, directory `.git` from a standalone repo, or `..` escaping `<common_dir>/worktrees/<name>` into another repo or parent dir); (b) the `atrium` file format (UTF-8 `WorktreeId`, optional trailing `\n`, atomic write, idempotent `Ok(())` when `mark_worktree` sees the same mark); and (c) which `GitError` variant `worktree_mark` returns when `path` is missing vs unregistered vs unreadable `atrium` file (`Precondition` vs `Spawn`).
  3. `OwnedTree` is accepted only by `remove_worktree`, forcing `M2S1-07a`/`07b` to check `LeafId` separately from `worktree_mark` (two path lookups, duplicating `safe_walk`).
- **Reproduced:** **Yes** for relative paths on `git 2.56.1` in `target/scratch-review-68` (both plain repo and `--separate-git-dir`, and across `git worktree move`: `wt/.git` was `gitdir: ../r3/.git/worktrees/r3-wt\n` and `admin/gitdir` was `../../../../r3-wt/.git\n`).
- **Exact wording suggested:**
  In `S7` **Marks** (`the worktree`):
  > - **the worktree:** a plain UTF-8 file `atrium` (the `WorktreeId`, optional trailing newline) in git's own folder for it (`<common dir>/worktrees/<name>/`), read and written without git using `safe_walk` and `O_NOFOLLOW`. `<path>/.git` must be a regular file whose `gitdir:` target (resolved relative to `<path>` when relative, as under `worktree.useRelativePaths`) canonicalizes to a direct child `<common dir>/worktrees/<name>` of `repo.common_dir`, and `<common dir>/worktrees/<name>/gitdir` (resolved relative to that folder when relative) must name `<path>/.git` back. `mark_worktree` writes it atomically and is idempotent when the same mark is already there (`Precondition` for another mark or an unregistered/unsafe path; `Invalid` for an empty or control-char mark). `worktree_mark` returns `Ok(None)` only when registered for `path` with no `atrium` file, and `Err(Precondition)` when `path` is missing, unregistered, mismatched, or `atrium` is a symlink/unreadable/invalid.
  And in `§3.5`, expose a shared check using `OwnedTree` on one `safe_walk` descriptor:
  ```rust
  pub fn verify_owned_worktree(&self, repo: &Repo, path: &Path, owned: OwnedTree<'_>) -> Result<(), GitError>; // S7. Automatic-safe (no git); Precondition on mismatch
  ```

---

### 11. [Low] Minor omissions in `§8` task dependencies, `§3` runtime-types list, `S7`/`S13` test lists, and `End::NotStarted` cleanup behaviour
- **Section:** `§2` (`docs/contracts/m2-stage1.md:L83`), `§3` (`docs/contracts/m2-stage1.md:L103`), `§8` (`docs/contracts/m2-stage1.md:L971-L972`), `S7` Test (`docs/contracts/m2-stage1.md:L688-L694`), `S13` Test (`docs/contracts/m2-stage1.md:L793-L794`)
- **Concrete scenario:**
  1. `§8`'s task table still lists `M2S1-07a` depending on `02, 03, 04, 05, 06, 08` and `M2S1-07b` depending only on `04, 05`, omitting `#68` (which breaks `ProcessRecorder` and `atrium-git` signatures) and `07a` for `07b` (which uses `07a`'s daemon recorder per `§2` and needs S7's ownership check for `OpenTerminal`).
  2. `§3`'s list of runtime types does not include `OwnedTree`.
  3. `S7` Test and `S13` Test do not name several new promises: relative worktree paths, `git worktree add -f` without prune, `extensions.worktreeConfig`/`[include]`/global config isolation, multivar branch marks, symbolic/detached/same-branch `IfMerged`, gone-folder removal, post-unset branch-delete failure, agent rename + discovery/refresh, `stopping` cleanup vs primary-write refusal, and `Cancelled { cleaned }` when `start` returns `false` (note an existing implementation trap in `crates/atrium-git/src/commit.rs:L330-L355` and `crates/atrium-git/src/merge.rs:L150-L178`: when `git commit`/`git merge` never started (`End::NotStarted`) because `start` returned `false` after work closed, subsequent `cleanup_ctx` calls are also refused, causing `cleaned` to become `false` — and `Merge` to emit a spurious `MergeResidue` block — unless `End::NotStarted` short-circuits when no earlier step wrote).
- **Reproduced:** Verified in `docs/contracts/m2-stage1.md:L83`, `docs/contracts/m2-stage1.md:L971-L972`, `crates/atrium-git/src/commit.rs:L330-L355`, and `crates/atrium-git/src/merge.rs:L150-L178`.
- **Exact wording suggested:**
  - Add `#68` to `M2S1-07a` and `#68, 07a` (or `#68`) to `M2S1-07b` in `§8`, and add `OwnedTree` to the runtime-types list in `§3`.
  - Add the missing test bullets in `S7` **Test** and `S13` **Test** (covering relative worktree paths, `worktree add -f`, `extensions.worktreeConfig`/includes/global config, multivar marks, symbolic/detached/same-branch `IfMerged`, gone-folder removal, failed ref deletion after mark removal, agent rename + refresh, and `stopping` cleanup vs primary-write/read/detached-cleanup refusal).

---

## Short answers to points 1–6

1. **Are (a)–(g) ruled out, and is "Outside this promise" honest?**
   - **(a)** Ruled out once relative paths and `O_NOFOLLOW`/containment are specified (Finding 10). Verified on `git 2.56.1` that `<common_dir>/worktrees/<name>/atrium` survives `worktree move`, `repair`, `gc`, and `lock`, and is removed by `worktree remove` (even without `--force`), `worktree prune`, `worktree add -f`, and locked `worktree add -f -f`.
   - **(b)** Ruled out **only** if branch marks strictly use `--local --no-includes` (Finding 5); plain `config --get` reads global/included/`config.worktree` marks.
   - **(c)** **Not completely ruled out** yet: `]` in branch names silently breaks `git branch -m` and `git branch -D` config cleanup (Finding 3), and mutable `WorktreeRecord.branch` lets discovery/refresh delete a renamed branch (Finding 4). Also, "Outside this promise" omits `git branch -M`/`-C`, `git checkout -B`/`switch -C`/`branch -f`, locked `.git/config.lock` during `branch -D`/`-m`, and case-insensitive FS letter-case mismatch (Finding 6).
   - **(d)** Ruled out in prose, but `IfMerged`'s symbolic-main check fails on git 2.39 with recursive commands (`--no-recurse` is git 2.40+), and `delete_branch` still takes an unconstrained `merged_into: Option<&str>` without `--no-deref` (Finding 7).
   - **(e)** Ruled out for commits/sessions/checks (once S2 `may_start` adds the ownership check), but **terminals** (`OpenTerminal`) are omitted (Finding 9).
   - **(f)** Closed at the `closed` boundary, but the `stopping` cleanup exception is unimplementable with `start(id, spawn)` as written (Finding 1).
   - **(g)** Ruled out: marks and `LeafId` do not use timestamps or file birth times. (One crash-recovery corner case in Finding 8 can adopt a user worktree if `branch_created == false`.)

2. **Normal use, crashes, and stuck records:**
   - Agent rebase works cleanly; branch switch works; branch rename works only after fixing `WorktreeRecord.branch` immutability (Finding 4).
   - Moving the whole repository requires `RemoveRoot` + `AddRoot` (expected, since `roots.path` changes); restoring a worktree from backup, moving it across disks, or remounting a volume whose `st_dev` changes invalidates `LeafId` and breaks the worktree permanently.
   - **Stuck records (Finding 2):** Any replaced folder, pruned-and-re-added worktree, restored/remounted folder, or mid-checkout/mid-removal crash leaving a non-empty unmarked folder leaves the user with a zombie `Owned` record that can neither be used nor removed via `RemoveWorktree`, with no `ForgetWorktree` command to dismiss it.

3. **`ProcessRecorder::start`:**
   - Object-safe and ergonomic with `Option::take()` inside `&mut dyn FnMut()`.
   - Implementable without deadlock for `atrium-git`, `atrium-checks` (which holds `Inner::state` around `spawn`), and terminals **provided** the recorder uses a dedicated leaf lock (never held across calls into `Runner`/`Git`/`Pty`), prefers `RwLock` over `Mutex` (so a 3 s `Pty::spawn` failure doesn't stall `Inner::state`), and runs `Pty::spawn` inside `spawn_blocking` (which retains `Handle::try_current()`).
   - **Does not cleanly close (f) under the stopping exception:** "except for the cleanup of a write that holds its root" is not implementable as written because `ProcessRecorder` sees identical `ProcessOwner` values for primary writes, `cleanup_ctx` processes, and concurrent reads on the same root (Finding 1).

4. **Contradictions and missing details:**
   - `S2` (`may_start` checks "three things") vs `S7` (checks in `Owned` worktrees require ownership) (Finding 9).
   - `§3.5` (`create_branch` marked `automatic-safe` and writing config) vs `S9` (only listing `config --get` and removing a branch's mark) (Finding 5).
   - `§2` vs `§8` task dependencies (`#68`, `07a`/`07b`) and `§3` runtime-types list (Finding 11).
   - Missing details an implementer would have to invent: relative worktree paths, `atrium` file format/`O_NOFOLLOW`/error variants, `delete_branch` check order and `--no-deref`, git 2.39 symbolic-`HEAD` detection, `WorktreeRecord.branch` immutability, `cleanup` signaling in `start`, and record disposition when branch deletion is kept/refused (Findings 1, 2, 4, 5, 7, 10).

5. **Is there something simpler that holds just as well?**
   - The core mark design (`<common_dir>/worktrees/<name>/atrium` + `branch.<name>.atrium-id`) is minimal and aligns well with git's own lifecycle; no simpler alternative survives rebase + same-commit recreation + `worktree move`.
   - Three targeted simplifications make it cleaner and stronger:
     1. Replace `delete_branch`'s `merged_into: Option<&str>` with `if_merged: bool` so `atrium-git` enforces S7's `IfMerged` rule directly (Finding 7).
     2. Add `verify_owned_worktree(&self, repo, path, owned: OwnedTree<'_>)` so the daemon does not re-implement `LeafId` + `safe_walk` separately from `worktree_mark` (Finding 10).
     3. Add `cleanup: bool` to `ProcessRecorder::start` so two-stage shutdown (`stopping` → `closed`) is direct and unambiguous (Finding 1).

6. **Are the named tests enough?**
   - Not yet: they miss relative worktree paths, `git worktree add -f` (unpruned), `extensions.worktreeConfig`/`[include]`/global config isolation, multivar marks, symbolic/detached/same-branch `IfMerged`, gone-folder removal, post-unset branch-delete failure, agent rename + discovery/refresh, `OpenTerminal` on replaced worktrees, queued-check rejection on replaced worktrees, and the `stopping` cleanup exception vs primary-write/read/detached-cleanup refusal (Findings 1, 9, 11).

---

## What I ran and what I only read

- **Ran:**
  - `git status`, `git rev-parse HEAD`, `git log -n 5 --stat`, `git diff -U0 origin/dev...HEAD`, `git log -n 1 -L 655,695:docs/contracts/m2-stage1.md`
  - Three isolated Python/git test scripts under `target/scratch-review-68/` (cleaned up afterwards; `git status` verified clean) using `git version 2.56.1` on Linux with isolated `HOME`, `GIT_CONFIG_GLOBAL`, and `GIT_CONFIG_NOSYSTEM=1`, testing:
    - `<common_dir>/worktrees/<name>/atrium` across `worktree move`, OS move + `worktree repair`, `gc --prune=now`, `worktree remove` (with and without `--force`), `worktree prune`, `worktree add` / `add -f` / `add -f -f` (unpruned, empty dir, present dir, locked), `lock`/`unlock`, `worktree.useRelativePaths=true`, `--separate-git-dir`, repo move + `repair`, and copied `.git` files;
    - `extensions.worktreeConfig = true` (with `repositoryformatversion` 0 and 1), `config.worktree`, global config, `[include]`, `-c` overrides, `--local`, `--local --no-includes`, `--get`/`--get-all`/`--unset`/`--unset-all`/`--fixed-value`;
    - `branch -m`, `branch -M`, `branch -c`, `branch -C`, `branch -D`, `branch -f`, `checkout -B`, `switch -C`, `pack-refs`, `update-ref -d` with and without `--no-deref`;
    - all printable ASCII characters (32–126) plus `.lock`-like, uppercase, dots, quotes, NBSP, and ideographic space in branch names;
    - read-only `.git/config` (`0444`), read-only `.git` (`0555`), and `.git/config.lock` during `branch -D` and `branch -m`;
    - chained symbolic `HEAD -> refs/heads/sym -> refs/heads/main` with `symbolic-ref`, `symbolic-ref --no-recurse`, `branch --show-current`, `worktree list --porcelain`, `rev-parse`, `for-each-ref`, `status --porcelain=v2`, and `--ref-format=reftable`.
  - Codebase scans for all `ProcessRecorder`, `create_branch`, `delete_branch`, and `remove_worktree` references across `crates/`.
- **Only read (not run):**
  - `gh issue view 68 --comments` was blocked by the worker pre-tool allowlist hook (`gh` not allowed); issue context was taken from the prompt and diff.
  - Git 2.39 and macOS APFS behaviors were not executed locally (only `git 2.56.1` on Linux is available here); git 2.39's lack of `symbolic-ref --no-recurse` and APFS case-insensitive loose-ref collision were deduced from git's release history and verified case-sensitive config matching.
  - Read `docs/contracts/m2-stage1.md`, `crates/atrium-host/src/supervise.rs`, `crates/atrium-host/src/pty.rs`, `crates/atrium-git/src/lib.rs`, `crates/atrium-git/src/runner.rs`, `crates/atrium-git/src/worktree.rs`, `crates/atrium-git/src/repository.rs`, `crates/atrium-git/src/push.rs`, `crates/atrium-git/src/commit.rs`, `crates/atrium-git/src/merge.rs`, `crates/atrium-git/src/outcome.rs`, `crates/atrium-git/src/pr.rs`, `crates/atrium-checks/src/lib.rs`, `crates/atrium-checks/src/parser.rs`, `crates/atrium-checks/src/runner.rs`, `crates/atrium-core/src/lib.rs`, `crates/atrium-core/schema/0002_workspaces.sql`, and `crates/atrium-daemon/src/lib.rs`.
