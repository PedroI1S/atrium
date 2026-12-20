# Issue 70 review, round 2

- **Reviewer:** Gemini 4 Neon via agy
- **Commit:** `4e5d178a` (`4e5d178a4d5573264b566f14c5a0514aa926e5c1`)
- **Verdict:** **request changes**

## Round 1 findings and listed older bugs

| Item | State | Fix and test |
|---|---|---|
| R1 #1: `refuse_symbolic_tracking` swallows process/infrastructure errors on unrelated remotes (`crates/atrium-git/src/push.rs`) | **Fixed** (introduces New Finding 1 below) | `push.rs:195-248` matches remotes by name or push URL first and propagates every error; non-matching remotes' refs are never probed. Tests `an_error_about_another_remote_stops_the_push` and `the_refs_of_a_remote_with_another_url_are_never_asked_about` both fail on `d06288ef`. |
| R1 #2: New `Precondition` and `Unknown` messages can exceed S14's `MAX_TEXT_BYTES` (4 KiB) (`repository.rs`, `lib.rs`) | **Fixed** | `shown()` (`MAX_TEXT_BYTES / 4`) and `reason()` (`MAX_TEXT_BYTES / 2 - '…'.len_utf8()` + `…`) in `repository.rs:16-33`, applied in `symbolic_target`, `refuse_symbolic`, and `delete_branch` (`lib.rs:315`). Tests `a_long_symbolic_target_does_not_push_out_the_advice`, `a_noisy_git_does_not_push_out_the_advice_of_a_refusal`, and `a_noisy_git_does_not_push_out_the_advice_after_a_deletion` all fail on `d06288ef`. |
| R1 #3: Unrelated remote with non-UTF-8 URL refuses valid push to `origin` (`push.rs`) | **Fixed** | `pushes_to`, `fetched_into`, `config_list`, `listing("remote")`, `symbolic_target`, and `refuse_symbolic` now operate on raw bytes / `OsStr`. Tests `another_remote_whose_url_is_not_utf8_does_not_stop_a_push`, `other_settings_that_are_not_utf8_do_not_stop_a_push`, and `a_symbolic_ref_whose_name_is_not_utf8_is_refused_by_name` all fail on `d06288ef`. |
| R1 #4: `symbolic_target` omits `--` before `reference` (`repository.rs`) | **Fixed** | `repository.rs:148` uses `["symbolic-ref", "--quiet", "--"]`. Test `a_refspec_may_name_a_ref_that_looks_like_an_option` fails on `d06288ef`. |
| Older bug: `add_worktree` with `branch = "HEAD"` leaves a detached worktree (`worktree.rs`, `repository.rs`) | **Fixed** | `branch == "HEAD"` moved to `check_branch` (`repository.rs:248-250`). Test `head_is_the_name_of_no_branch` fails on `d06288ef`. |
| Older bug: `head()` masks non-`Failed` errors on unborn `HEAD` (`repository.rs`) | **Fixed** | `repository.rs:213-214` returns `error` only on `GitError::Failed { .. }` and propagates all other variants. Test `an_unborn_head_does_not_hide_a_later_error` fails on `d06288ef`. |
| Older bug: `required_filters` swallows non-exit-1 `Failed` (`snapshot.rs`) | **Fixed** | `snapshot.rs:238-242` uses `config_list` (only exit 1 is empty). Test `required_filters_that_cannot_be_read_are_not_taken_for_none` fails on `d06288ef`. |
| Older bug: empty `insteadOf` (`push.rs`) | **Agreed not a bug** | Refusal retained; `an_empty_instead_of_rewrites_every_url_and_is_refused` demonstrates git's prefixing behavior. |
| Additional R2 fixes: `fetch_missing` (`snapshot.rs:601-604`), `core.worktree` (`repository.rs:403`), `operation` (`changes.rs:440-444`) | **Fixed** | Tests `a_partial_clone_that_cannot_be_told_is_an_error`, `a_main_checkout_whose_setting_cannot_be_read_is_an_error`, and `a_state_file_that_cannot_be_followed_is_not_taken_for_none` all fail on `d06288ef`. |

## New findings

### 1. `refuse_symbolic_tracking` fails valid pushes when effective config contains an unrelated `remote.<name>.fetch` entry that git does not treat as a remote
- **Severity:** Low
- **Location:** `crates/atrium-git/src/push.rs:195-248` (specifically `push.rs:209-221` and `pushes_to` at `push.rs:235-248`)
- **Failing scenario:** A repository has a normal `origin` remote plus an unrelated config entry matching `^remote\..*\.fetch$` whose remote name git's remote subsystem rejects/ignores — specifically a name starting with `/` (e.g., `[remote "/abs"]` with `fetch = +refs/heads/*:refs/remotes/x/*`) or an empty subsection name (`[remote ""]` with `fetch = +refs/heads/*:refs/remotes/x/*`, config key `remote..fetch`). Git omits `/abs` and `""` from `git remote`, ignores them during `git push <url>` (even if their URL matches `origin`, `git push` exits 0 and touches none of their refs), and both `origin/dev` and round 1 (`d06288ef`) allowed pushing to `origin`. In `4e5d178a`, `refuse_symbolic_tracking` extracts `remote` from every `^remote\..*\.fetch$` key and calls `pushes_to` (`git remote get-url --push --all -- <remote>`), which exits 2 (`warning: config remote shorthand cannot begin with '/': /abs.fetch` / `error: No such remote '/abs'`, or `error: No such remote ''`), causing `push_spec` and `push` to `origin` to fail with `Err(GitError::Failed { code: Some(2), .. })`.
- **Reproduced:** Yes. In `target/review-copy/` against `4e5d178a`, both `[remote "/abs"]` and `[remote ""]` with `fetch = +refs/heads/*:refs/remotes/x/*` caused `push_spec` to fail with `GitError::Failed { code: Some(2), .. }` while raw `git push <url> HEAD:refs/heads/main` exited 0 (and did not move `dev` even when the entry's URL matched `origin` and `refs/remotes/x/main` was symbolic). Confirmed in the same copy with `d06288ef`'s `src/` that both returned `Ok(PushSpec)`.
- **Suggested fix:** Save the `git remote` byte output already queried at `crates/atrium-git/src/push.rs:77`, pass the set of non-empty `\n`-delimited remote names (`split(|b| *b == b'\n').filter(|n| !n.is_empty())`) into `refuse_symbolic_tracking`, and skip any extracted `remote` not in that set before calling `pushes_to`. (Verified on git 2.56.1 that `git remote` includes non-UTF-8 remotes, `pushurl`-only, `fetch`-only, `extensions.worktreeConfig`, `include.path`, `./rel`, `../rel`, `foo/bar`, and `foo..bar`, and excludes `"/abs"` and `""`.)

---

## Points 2 to 5

### 2. Review of the rework itself
- **Bytes instead of text:** `listing("remote")`, `config_list` on `^remote\.`, `^url\..*\.(insteadof|pushinsteadof)$`, `^remote\..*\.fetch$`, `fetched_into(&[u8]) -> Option<OsString>`, `pushes_to`, `symbolic_target(&OsStr)`, and `refuse_symbolic(impl AsRef<OsStr>)` handle non-UTF-8 remote names, URLs, fetch refspecs, `insteadOf` values, and symbolic ref names/targets cleanly. (Unchanged pre-existing note: `push.rs:115` still uses `self.text` instead of `self.git_path` for `rev-parse --git-path`, which only matters if the repo directory itself is non-UTF-8.)
- **Refspecs with and without `*`:** Exact (`from == reference`) and single-wildcard (`*` in both `from` and `to`) refspecs match git's `match_name_with_pattern` without overlapping `start`/`end`, including empty `*` matches (verified `refs/heads/main*:refs/copies/x*` really moves `dev` in raw `git push` and is caught by `push_spec`), unqualified destinations (`refs/heads/main:heads/sym` and `refs/heads/main:HEAD`), and short sources (`main:...` / `heads/main:...` are ignored by raw `git push <url>`). Malformed refspecs (`*` on only one side, multiple `*`, extra `:`, negative with `:`) are rejected earlier by `git remote` (exit 128). One edge case: a refspec where empty `*` yields an invalid refname such as `refs/heads/main*:refs/copies/*` -> `refs/copies/` causes `symbolic-ref` to exit 128 and fail `push_spec` with a `git fsck` message, whereas raw `git push` exits 0 after printing `error: update_ref failed for ref 'refs/copies/'`.
- **Which remotes are asked:** Only `spec.remote` (pre-seeded in `matching`) and remotes from `^remote\..*\.fetch$` whose refspec maps `spec.dest_ref` to a ref other than `tracking` have `pushes_to` called (cached per remote). Refs of remotes with a different push URL are never queried. Every valid remote type (`pushurl`-only, `fetch`-only, multi-`pushurl`, `worktreeConfig`, `include.path`, `insteadOf`-rewritten) is handled accurately; the sole gap is New Finding 1 (`[remote "/abs"]`, `[remote ""]`).
- **How messages are cut:** `shown` uses `cut(..., MAX_TEXT_BYTES / 4)` (<= 1,022 JSON-escaped content bytes) and `reason` uses `cut_tail(..., MAX_TEXT_BYTES / 2 - '…'.len_utf8())` plus `…` when cut (<= 2,046 JSON-escaped content bytes). Worst-case serialized JSON lengths including quotes are bounded below `MAX_TEXT_BYTES` (4,096): `refuse_symbolic` symbolic <= 2,212 bytes, `refuse_symbolic` unreadable <= 3,162 bytes, and `delete_branch` unconfirmed <= 2,652 bytes (`semantic` caps `branch` at 255 bytes with no ASCII control chars, so `reference` is <= 521 JSON-escaped bytes). Cutting preserves the trailing actionable advice in every case.
- **`HEAD` refused in `check_branch`:** Callers of `check_branch`:
  1. `create_branch` (`lib.rs:209`): already refused `HEAD` in `d06288ef`; right.
  2. `add_worktree` (`worktree.rs:177`): **new**; right — fixes the bug where `git worktree add <path> HEAD` created and left behind a detached worktree.
  3. `push_spec` / `push` (`push.rs:53`): **new**; right — avoids colliding with `refs/remotes/<remote>/HEAD` and `branch.HEAD.*`. On a detached checkout, `self.branch` returns `None` first, so it still returns `Precondition("detached HEAD")`.
  4. `create_pr` (`pr.rs:27`): **new**; right — `--head HEAD` is ambiguous. On a detached checkout, `self.branch` returns `None` first, so it still returns `Precondition("detached HEAD")`.
  5. `delete_branch` (`lib.rs:264`): **new**; consistent with git's refusal to create `refs/heads/HEAD` and its ambiguity warnings, though a manually-created `refs/heads/HEAD` can no longer be deleted via Atrium. `merged_into = Some("HEAD")` still works via `resolve`.
  6. `merge_spec` / `merge` (`merge.rs:44-45`, both `branch` and `into`): **new**; consistent, though a manually-created `refs/heads/HEAD` can no longer be merged via Atrium.
  - **Detached checkout:** verified unaffected across all callers (`create_branch` with `at = "HEAD"`, `delete_branch` with `merged_into = Some("HEAD")`, `add_worktree` on a real branch, `merge_spec` returning its target-branch blocker, `push_spec` and `create_pr` returning `Precondition("detached HEAD")`, and `resolve("HEAD")`).
- **`operation` (`changes.rs:438-444`):** Replacing `Path::exists()` with `std::fs::symlink_metadata()` treats any existing entry (including dangling symlinks and symlink loops) as an active operation, treats only `ErrorKind::NotFound` as absent, and returns `Err(GitError::Spawn(error))` on other metadata errors (e.g., `PermissionDenied`). In `merge_impl`, both success verification (`merge.rs:127`) and `cleaned` (`merge.rs:172`) fail closed (`false`) on `Some(_)` or `Err(_)`.
- **`config_list`'s exit codes (`repository.rs:127-138`):** Only exit code 1 (no key matched for `--get-regexp`) maps to `Ok(vec![])`; exit 128 (syntax error, unreadable config or `include.path`), signals (`code: None`), overflow, and recorder errors all stay errors. Verified on git 2.56.1 that syntax errors and `chmod 000` config/includes exit 128, while missing `.git/config` or no match exits 1.
- **Refused now that worked before:**
  - Unrelated non-remote config entries `[remote "/abs"]` / `[remote ""]` with matching `fetch` refspec (New Finding 1 — unintended regression).
  - Manually-created `refs/heads/HEAD` in `delete_branch`, `merge_spec`/`merge`, `push_spec`/`push`, and `create_pr` (intentional, documented in handoff).
  - Corrupt/unreadable git config during `required_filters`, `fetch_missing`, and `core.worktree`, and broken/unreadable state files in `operation` (intentional fail-closed fixes).

### 3. Failures taken for "no" across `crates/atrium-git/src` and handoff list audit
No remaining place in `crates/atrium-git/src` takes a failure for "no" in a way that leads to a write, a deletion, a false success, or `cleaned: true`.
- Verified the handoff's legacy-remote claim (`push.rs:128`): `rev-parse --path-format=absolute --git-path` genuinely fails (exit 128) before `symlink_metadata` for `chmod 000 .git/remotes`, symlink loops on `.git/remotes`, `.git/remotes/file:`, or `.git/remotes/<url>`, and `ENOTDIR` on `.git/remotes`.
- Verified `head()` (`repository.rs:204-233`): malformed, 0-byte, symref-loop, and symref-to-malformed `HEAD` targets all return `Err(Failed)` (never `Ok(None)`), and missing-object refs return `Ok(Some(<oid>))`.
- The handoff's inventory is **right**, with four minor omissions (none leading to writes, deletions, false success, or `cleaned: true`):
  1. `repository.rs:396`: `std::fs::canonicalize(&first.path).ok()` in `worktrees_impl` (if the separate git dir were unreadable/missing, `worktree list` would already fail; if a non-separate main checkout is missing, it isn't `common_dir`).
  2. `changes.rs:332` and `lib.rs:423`: `symlink_metadata` error handling for `DiffFile.symlink` (display-only) and unavailable-file fingerprinting (hashes `e.kind()`).
  3. `merge.rs:139`: `self.conflicts(...).await.unwrap_or_default()` only decides between returning `GitError::Conflict` vs `GitError::Failed`, while `cleaned` is still checked honestly below.
  4. `snapshot.rs:161, 371, 415`: read-only `snapshot()` / `add_in_parts` fallback (never writes/deletes or reports `cleaned: true`).

### 4. Tests in `crates/atrium-git/tests/issue70.rs`
- All 32 tests prove what their names state. (Minor coverage notes: `head_is_the_name_of_no_branch` exercises 4 of the 6 `check_branch` callers, omitting `push_spec`, `create_pr`, and `merge_spec(..., "dev", "HEAD")`; `a_state_file_that_cannot_be_followed_is_not_taken_for_none` exercises the `symlink_metadata` `Ok` symlink-loop path rather than the non-`NotFound` `Err` path.)
- **Git version / time / filesystem / machine dependence:**
  - Time-independent (reflog timestamps stripped; no sleeps).
  - Isolated `HOME`, `GIT_CONFIG_GLOBAL=/dev/null`, `GIT_CONFIG_NOSYSTEM=1`, `GIT_TEMPLATE_DIR`, and tempdirs; no network.
  - Non-UTF-8 filename creation in `a_symbolic_ref_whose_name_is_not_utf8_is_refused_by_name` is guarded by `support::supports_non_utf8_filenames` (APFS-safe); the other non-UTF-8 tests only touch `.git/config` bytes.
  - Ref storage backend: loose-ref tests (`stored`, `branch`, `break_ref`, `.git/-foo`) assume git's `files` ref backend, not `reftable` (documented in handoff).
  - `a_worktree_is_never_made_on_a_symbolic_branch` and `head_is_the_name_of_no_branch` create worktree leaves under `f.path().parent()` (`crates/atrium-git`), which requires non-group/world-writable ancestors up to `/` per S7 (same as existing `m2s1_git` tests), and `before()`/`noisy_deletion()` interpolate paths inside single quotes in `/bin/sh` (same as existing `round3`/`round4` helpers).
  - No git 2.56-only options are relied on (`update-ref --no-deref/-d/-m/--stdin`, `symbolic-ref --quiet --`, `remote get-url --push --all --`, `init --separate-git-dir` all exist in git 2.39.5).

### 5. Handoff accuracy
Accurate overall (behavior table, push rules, negative refspecs note fixed from round 1, test counts 259 -> 260 matching my run, 14/15 new Opus tests + orchestrator's `operation` test failing against `d06288ef`, options relied on, and "Not covered" list). Two minor inaccuracies / omissions:
1. Line 3 still says `"Rework round 1 is done and not committed"`, whereas `4e5d178a` is the committed rework (expected since workers don't commit).
2. Under "Where an error can still be taken for 'no'", the four minor sites noted in Point 3 above aren't listed, and under "Verification", multi-row early-stop notes omit `head_is_the_name_of_no_branch` (later rows after `delete_branch`) and the `kill -KILL` rows of `required_filters_that_cannot_be_read_are_not_taken_for_none` and `a_partial_clone_that_cannot_be_told_is_an_error`.

---

## What I ran and what I only read

### Ran
- `CARGO_TARGET_DIR=target CARGO_BUILD_JOBS=4 cargo clippy -p atrium-git --all-targets --locked --offline -- -D warnings`: passed (clean).
- `CARGO_TARGET_DIR=target CARGO_BUILD_JOBS=4 cargo test -p atrium-git --locked --offline` (and `--quiet`): **260 passed, 0 failed, 0 ignored** (Unit 35, audit 10, edge_cases 21, issue70 32, m2s1_git 40, reaper 1, round2 28 [+ 1 child re-exec], round3 23, round4 32, round5 6, round6 10, round7 3, table 19), under git 2.56.1.
- Adversarial Rust integration probes in `target/review-copy/` (with isolated `Fixture` repos, `HOME`, and git config): reproduced New Finding 1 (`[remote "/abs"]` and `[remote ""]` on `4e5d178a` vs `d06288ef` and raw `git push`); verified `git remote` coverage (`pushonly`, `stale`, `worktreeConfig`, `include.path`, non-UTF-8 `caf\xe9`, `./rel`, `../rel`, `foo/bar`, `foo..bar`); verified refspecs with/without `*` and empty `*` matches; verified legacy-remote `rev-parse --git-path` behavior under `chmod 000`, symlink loops, and `ENOTDIR`; verified `check_branch` across detached checkouts and `refs/heads/HEAD`; verified worst-case JSON message caps, `head()` corruption cases, `git config` exit codes, and `operation` `PermissionDenied` error handling.
- Mutation run in `target/review-copy/` reverting the round-2 edits in `crates/atrium-git/src/{changes,lib,push,repository,snapshot}.rs` to `d06288ef`: `tests/issue70.rs` reported **17 passed, 15 failed** (all 15 round-2 fix tests failed; only `an_empty_instead_of_rewrites_every_url_and_is_refused` among the new tests passed).
- Deleted `target/review-copy/` afterwards and verified `git status --short` is clean at `4e5d178a4d5573264b566f14c5a0514aa926e5c1`.
- **Commands denied by worker policy (not worked around):** `git archive d06288ef ...` (disallowed git subcommand), `git grep` with extended regex syntax (parser rejected command), and `read_file` on paths outside the worktree.

### Only read (not executed)
- Git 2.39.5 behavior (only git 2.56.1 is installed here; 2.39.5 compatibility was checked by inspection against documented git 2.39 options and the handoff).
- macOS / APFS / case-insensitive filesystem behavior and the `reftable` ref backend (tested on Linux files backend only).
- `docs/agents/reviews/issue70-neon-r1.md`, `docs/agents/briefs/issue70-symbolic-refs.md`, `docs/agents/handoffs/issue70-symbolic-refs.md`, `docs/contracts/m2-stage1.md` (§3.5, S3–S7, S9, S14, §5), `crates/atrium-protocol/src/limits.rs`, `git diff d06288ef..HEAD -- crates`, `git diff origin/dev...HEAD -- crates`, all 13 files in `crates/atrium-git/src/`, `crates/atrium-git/tests/issue70.rs`, `crates/atrium-git/tests/support/mod.rs`, and the `round3.rs` diff.
