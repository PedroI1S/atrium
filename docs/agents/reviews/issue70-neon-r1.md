# Issue 70 review, round 1

- **Reviewer:** Gemini 4 Neon via agy
- **Commit:** `d06288ef` (`d06288efafadce515392d16a5b0cd5f094a3a104`)
- **Verdict:** **request changes**

## Findings

### 1. `refuse_symbolic_tracking` swallows process and infrastructure errors on unrelated remotes
- **Severity:** High
- **Location:** `crates/atrium-git/src/push.rs:198-212`
- **Failing scenario:** A repository has `origin` (`file:///origin.git`) and an unrelated remote `other` (`file:///elsewhere`) with a `remote.other.fetch` refspec. During `push_spec` (and again during `push`'s locked pre-push revalidation), `refuse_symbolic_tracking` runs `self.refuse_symbolic(ctx, wt, "refs/remotes/other/main")` before checking whether `other` matches `spec.remote` or `spec.url`. Line 198 matches `let Err(refusal) = ...` for *every* `GitError` variant, not just `GitError::Precondition(_)`. If that `symbolic-ref` invocation fails with `GitError::Record(_)` (durable `ProcessRecorder::intent`/`confirm` failure, S13), `GitError::Unknown("process cleanup unverified")` (S13), `GitError::Spawn(_)`, or `GitError::Failed { code: None, .. }` (`SIGKILL`), line 206 runs `git remote get-url --push --all -- other`, sees `file:///elsewhere != spec.url`, discards `refusal`, and returns `Ok(())`. When called from `push_impl`, the push then proceeds despite the failed recording, unverified cleanup, or killed check.
- **Reproduced:** Yes. In a temporary copy under `target/review-copy/`, killing `git symbolic-ref --quiet refs/remotes/other/main` with `SIGKILL` and injecting a `ProcessRecorder::intent` failure on that exact call both caused `push_spec` to return `Ok(PushSpec)` instead of failing.
- **Suggested fix:** Match only `Err(refusal @ GitError::Precondition(_))` as a candidate refusal and propagate all other errors immediately (`Err(e) => return Err(e)`). Better still, filter remotes by `remote == spec.remote` or push-URL match first (caching per remote name) so unrelated remotes' refs are never probed at all.

### 2. New `Precondition` and `Unknown` messages can exceed S14's `MAX_TEXT_BYTES` (4 KiB) cap
- **Severity:** Medium
- **Location:** `crates/atrium-git/src/repository.rs:126-140`, `crates/atrium-git/src/lib.rs:315-321`
- **Failing scenario:** S14 caps display `message` fields at `MAX_TEXT_BYTES` (4,096 serialized JSON bytes, cut at a char boundary with `…`), while `GIT_STDERR_TAIL_BYTES` is 16,384 bytes. Three messages added by this change embed up to 16 KiB of `stderr_tail` or an unbounded `symbolic-ref` target directly into `GitError::Precondition` / `GitError::Unknown`:
  1. `repository.rs:135-139` embeds `stderr_tail.trim_end()` into `Precondition`.
  2. `lib.rs:316-320` embeds `{e}` (which formats `GitError::Failed`'s up to 16 KiB `stderr_tail`) into `Unknown`.
  3. `repository.rs:126-130` embeds `target` (up to `PATH_MAX` / `MAX_GIT_OUTPUT_BYTES`) directly into `Precondition`; a long target or one containing JSON-escaped characters such as `"` exceeds 4,096 serialized bytes (and truncating only the end later would drop the `git symbolic-ref --delete` instruction).
- **Reproduced:** Yes. Reproduced a 10,104-byte `Precondition` from `refuse_symbolic` stderr, a 10,123-byte `Unknown` from `delete_branch`/`prove_absent` stderr, and a 2,598-byte raw / 5,000-byte JSON-serialized `Precondition` from a valid loose symbolic ref whose target contained `"` characters.
- **Suggested fix:** Cut `target` first (e.g. `crate::changes::cut(&target, MAX_REF_BYTES)` or similar so the trailing user instructions stay intact) and pass all three formatted messages through `crate::changes::cut(..., atrium_protocol::limits::MAX_TEXT_BYTES)`.

### 3. An unrelated remote with a non-UTF-8 URL refuses a valid push to `origin`
- **Severity:** Medium
- **Location:** `crates/atrium-git/src/push.rs:204-210`
- **Failing scenario:** A repository has a normal `origin` remote and an unrelated remote `other` whose `remote.other.url` contains non-UTF-8 bytes and whose `refs/remotes/other/<branch>` is a symbolic (or unreadable) ref. `refuse_symbolic_tracking` queries `other`'s push URLs with `self.text(ctx, wt, &["remote", "get-url", "--push", "--all", "--", "other"]).await?`. `self.text` fails with `GitError::Precondition("non UTF-8 git response")`, refusing the push to `origin` even though `other`'s non-UTF-8 URL cannot match UTF-8 `spec.url`.
- **Reproduced:** Yes. Adding `other` with byte `0xff` in `remote.other.url` and `refs/remotes/other/main -> refs/heads/dev` caused `push_spec(&ctx, path, None)` to fail with `Err(GitError::Precondition("non UTF-8 git response"))`.
- **Suggested fix:** Run `remote get-url --push --all -- <remote>` via `self.run` (checking `!out.overflow`) and compare each `\n`-delimited byte slice against `spec.url.as_bytes()`, without requiring UTF-8 for unrelated remotes.

### 4. `symbolic_target` omits `--` before `reference`, causing option-shaped fetch refspec destinations to fail with a usage error
- **Severity:** Low
- **Location:** `crates/atrium-git/src/repository.rs:108`
- **Failing scenario:** `symbolic_target` runs `git symbolic-ref --quiet <reference>` without `--`. For `refuse_symbolic_tracking`, `<reference>` comes from `fetched_into(refspec, &spec.dest_ref)` and need not start with `refs/`. Git accepts non-wildcard fetch refspecs whose destination starts with `-` (e.g. `remote.origin.fetch = refs/heads/main:-foo`) and writes `.git/-foo` during `git push`. Even when `.git/-foo` does not exist (not symbolic) and raw `git push` succeeds, `git symbolic-ref --quiet -foo` exits 129 with `error: unknown switch 'f'` and full usage text, which `refuse_symbolic` turns into `Precondition("git can't read -foo; nothing was changed. Check the repository with `git fsck` and try again: ...")`, falsely refusing a valid push with a misleading message. (If `.git/-foo` *is* symbolic, it fails closed with the same misleading usage/fsck error instead of naming the symbolic target.)
- **Reproduced:** Yes. With `remote.origin.fetch = refs/heads/main:-foo` and no `.git/-foo`, raw `git push` succeeded while `push_spec` returned `Err(GitError::Precondition("git can't read -foo ... error: unknown switch 'f' ..."))`. Verified that `git symbolic-ref --quiet -- -foo` exits 1 when absent and exits 0 with `refs/heads/dev` when `.git/-foo` is symbolic.
- **Suggested fix:** Change `repository.rs:108` to `let argv = ["symbolic-ref", "--quiet", "--", reference];`.

---

## Checks 1 to 6

1. **Ref-writing coverage across `crates/atrium-git/src`:**
   - Audited every git command in all 13 files under `crates/atrium-git/src/`. Ref-writing operations are `create_branch`, `delete_branch`, `add_worktree`, `commit`, `merge`, `push` (plus its upstream step). `remove_worktree`, `status`, `diff_summary`, `file_diff`, `tree_fingerprint`, `commit_info`, `create_pr`, `discover`, `worktrees`, and `resolve` write no branch/tracking refs.
   - `create_branch`, `delete_branch`, `add_worktree`, and `push` (pre-check + upstream step) all check `refuse_symbolic` and use `--no-deref` on `update-ref`. Verified on git 2.56.1: symbolic-ref chains (`hop1 -> hop2 -> dev`), symref cycles (`loop1 -> loop1`, `a -> b -> a`), loose symbolic ref shadowing a packed ref, symbolic ref to `HEAD`, packed refs, D/F conflicts (`folder` vs `folder/inside`, `feat/sub` with symbolic `refs/remotes/origin/feat`), slash branch names (`feat/sub/branch`), 0-byte / `chmod 000` / malformed loose refs, and OS symlinks in `.git/refs/` (a symlink to `refs/heads/dev` is caught by `symbolic-ref`; a relative symlink like `../../heads/dev` is not dereferenced by git's lock+rename `update-ref` or `push`, leaving `dev` untouched).
   - `HEAD` through a symbolic branch (`HEAD -> refs/heads/mine -> refs/heads/dev` and unborn `HEAD -> refs/heads/mine -> refs/heads/nowhere`): verified that `branch --show-current`, `worktrees`, `commit_info`, `discover`, `delete_branch`, `merge_spec`, `commit`, and `merge` all agree on the resolved target branch.
   - Case-only differences (`Mine` vs `mine`): distinct on Linux (verified); on case-insensitive filesystems (macOS, not run), `symbolic-ref --quiet` opens the same loose path and refuses a loose symbolic collision.
   - Remaining gaps in ref-writing / ref-checking are Findings 1 and 4 above (plus the pre-existing `add_worktree(..., "HEAD")` bug listed separately below).

2. **Push tracking-ref resolution, upstream installation, and false refusals:**
   - Tested git 2.56.1's `git push <url>` tracking behavior directly: git matches the unique remote whose effective push URL (exact string equality, after `pushurl` / `insteadOf` / `pushInsteadOf`, no trailing-slash or `file://` normalization) equals `<url>`, and applies its fetch refspecs literally (non-`refs/` destinations write under `.git/<dest>`, which `fetched_into` + `symbolic-ref` catches except for Finding 4; non-`refs/` sources do not match `refs/heads/<branch>`).
   - Tested `include.path`, `extensions.worktreeConfig` (`config.worktree`), multiple fetch refspecs per remote, `pushurl`, `pushInsteadOf`, dotted/uppercase remote names, and empty-value `fetch =` (git does not reset previous `fetch` lines, so keeping earlier entries is correct). Legacy `.git/remotes/origin` is already refused earlier by `git remote` ("remote is not configured").
   - Ordinary push, first push of a new branch (including slash branch names), and push after somebody else fetched (both before `push_spec` with or without new commits, and during `push`) all set the upstream when safe and return `upstream_set: false` without touching config when the tracking ref changed or turned symbolic unexpectedly.
   - False refusals: apart from the documented conservative case of two remotes sharing the push URL where the other remote's tracking ref is symbolic, valid pushes *are* falsely refused in Findings 3 and 4. (Note: negative fetch refspecs like `^refs/heads/main` did **not** stop git 2.56.1 from writing through `refs/copies/main`, so refusing them is necessary rather than overly broad.)

3. **Absence and errors (`optional`, `config`, `delete_branch` proof):**
   - Audited every `optional(` call and `GitError::Failed` match in `crates/atrium-git/src/`.
   - All five config queries in `push_spec` now use `self.config` (only exit 1 means unset). Remaining `optional` calls either feed display-only fields (`author`, `ahead_of_base`, `upstream`, `commits`), turn `None` into an error (`merge-base`), are read-only partial-clone hints (`promisor`), or are re-checked by git when writing (`create_branch` pre-check, `push_spec`'s `remote_tip`, `push_impl`'s `now`).
   - `head()` still uses `show-ref`, but malformed, 0-byte, `chmod 000`, and broken-chain targets all fail earlier in `symbolic-ref --quiet HEAD` with exit 128 (verified).
   - `delete_branch`'s proof: requires `End::Zero` (so cancelled, timed-out, signal-killed, or nonzero `update-ref -d` never claim success — verified for cancel, timeout, and `SIGKILL` even after deletion), then runs `prove_absent` (`symbolic-ref --quiet` followed by `update-ref --stdin` with `option no-deref\nverify <reference>\n`). Verified with branches containing `"` and `/` (empty parent dir under `.git/refs/heads/` is cleaned up, allowing subsequent `create_branch` of the parent name), and with 0-byte / `chmod 000` / malformed / dangling-symbolic / re-created refs after deletion. Note: Finding 1 is the one new place where a git/recorder failure is swallowed instead of staying an error.

4. **Behavioral regressions, limits, cancellation, error kinds, message caps:**
   - `create_branch` via `update-ref --no-deref -m`: reflog entry, `core.logAllRefUpdates=false`, `branch.autoSetupMerge=always`, D/F conflicts (`Failed`), refused names (verified `@` is accepted by both `git branch` and `create_branch`), and `runner.rs` `COMMAND_DEADLINE` / `write = true` all match previous behavior.
   - `create_branch(..., "HEAD", ...)` now returns `GitError::Invalid` instead of `GitError::Failed`; this matches other invalid branch names and is documented in the handoff. No other error kind changed for normal callers; `atrium-daemon` on `dev` does not yet reference `GitError`.
   - Cancellation and deadlines work as before on `create_branch` and `delete_branch` (verified).
   - **Message caps:** regressed in Finding 2 (`Precondition` and `Unknown` messages can exceed `MAX_TEXT_BYTES`).

5. **Tests in `crates/atrium-git/tests/issue70.rs`:**
   - All 16 tests prove what their names claim, including `a_checkout_through_a_symbolic_branch_goes_by_the_real_one` (verified `git checkout mine` really writes `ref: refs/heads/mine` to `.git/HEAD`).
   - Mutation check in `target/review-copy/` with `origin/dev`'s `src/` restored: 12 of 16 tests in `issue70.rs` fail (the 4 passing tests are the ordinary/unchanged-behavior tests) and both modified tests in `round3.rs` fail.
   - Version / time / host independence: timestamps are stripped in `a_new_branch_is_as_git_branch_makes_it`; `a_ref_made_during_the_creation_is_not_written_through` accepts both git 2.39 and newer git on the dangling-ref race; all tests use `Fixture` (`HOME`, `GIT_CONFIG_GLOBAL=/dev/null`, `GIT_CONFIG_NOSYSTEM=1`, `GIT_TEMPLATE_DIR`), tempdirs, and no sleeps or network. Minor note: `a_push_that_would_write_through_a_symbolic_ref_is_refused` row 6 has a comment `// Git picks the remote by its URL.` for a 2-remote setup where git 2.56.1 actually picks neither remote, though the test still accurately checks Atrium's conservative refusal.

6. **S9, owned paths, and handoff accuracy:**
   - **S9:** Every command added to automatic-safe methods (`create_branch`, `delete_branch`) is on S9's allowed list (`symbolic-ref`, `update-ref`), and runs with `hooks = false` (`-c core.hooksPath=<empty_hooks> -c core.fsmonitor=false`). `add_worktree` and `push` keep hooks/environment rules intact, and `s9_automatic_safe_methods_run_no_program` passes.
   - **Owned paths:** Only `crates/atrium-git/src/{lib,push,repository,runner,worktree}.rs`, `crates/atrium-git/tests/issue70.rs`, `crates/atrium-git/tests/round3.rs` (agreed with orchestrator), `docs/agents/briefs/issue70-symbolic-refs.md`, and `docs/agents/handoffs/issue70-symbolic-refs.md` differ from `origin/dev`.
   - **Handoff accuracy:** Accurate on behavior table, test counts (244 total matching our run on git 2.56.1; 12/16 failing on old `src/`), options used, and `round3.rs`. One minor inaccuracy: under "Push", the handoff states that with a negative refspec git may write none of these refs, whereas on git 2.56.1 `git push <url>` still followed `refs/copies/main` even with `^refs/heads/main` present.

---

## Pre-existing bugs on `dev` (untouched by this change)

- **`crates/atrium-git/src/worktree.rs:176-240` (`add_worktree` with `branch = "HEAD"`):** `check_branch` accepts `"HEAD"` because `git check-ref-format refs/heads/HEAD` succeeds (`create_branch` added an explicit `branch == "HEAD"` check, but `check_branch` / `add_worktree` did not). If a repo already has `refs/heads/HEAD`, `add_worktree(..., "HEAD")` passes all preconditions and runs `git worktree add --no-guess-remote -- <path> HEAD`, which creates and leaves behind a detached worktree at `HEAD` and then returns `Err(GitError::Unknown("created worktree isn't complete"))`. (Reproduced.)
- **`crates/atrium-git/src/repository.rs:169-175` (`head()`):** If `rev-parse --verify HEAD` fails (e.g. unborn `HEAD`) and the follow-up `symbolic-ref --quiet HEAD` fails with `Cancelled`, `Timeout`, `Deadline`, `Record`, `Spawn`, or `Unknown`, `Err(_) => return Err(error)` masks that error with the earlier `Failed` error.
- **`crates/atrium-git/src/push.rs:129-136` (`push_spec_impl` empty `insteadOf`):** An empty `url.<base>.insteadOf = ""` config entry satisfies `url.starts_with("")` and refuses every push as not a fixed point.
- **`crates/atrium-git/src/snapshot.rs:243` (`required_filters`):** Converts any `GitError::Failed` (not just exit 1) to `Ok(vec![])` during read-only snapshot preparation.

---

## What I ran and what I only read

### Ran
- `CARGO_TARGET_DIR=target CARGO_BUILD_JOBS=4 cargo clippy -p atrium-git --all-targets --locked --offline -- -D warnings`: passed (clean).
- `CARGO_TARGET_DIR=target CARGO_BUILD_JOBS=4 cargo test -p atrium-git --locked --offline` (and `--quiet`): **244 passed, 0 failed, 0 ignored** (Unit 35, audit 10, edge_cases 21, issue70 16, m2s1_git 40, reaper 1, round2 28, round3 23, round4 32, round5 6, round6 10, round7 3, table 19), under git 2.56.1 (as reported by `Fixture` inside the test run).
- Mutation check in `target/review-copy/` with `origin/dev`'s `crates/atrium-git/src/{lib,push,repository,runner,worktree}.rs` restored: `tests/issue70.rs` failed 12/16 (4 passed) and the two modified tests in `tests/round3.rs` failed 2/2.
- Custom adversarial Rust integration tests run inside `target/review-copy/` (with isolated `Fixture` repos, `HOME`, and git config) reproducing Findings 1–4 and verifying refspecs, `HEAD` symref chains, OS symlinks, malformed/0-byte/`chmod 000` loose refs, packed refs, slash branches, D/F conflicts, cancellation/timeout/`SIGKILL` in `delete_branch`, `include.path`, and `extensions.worktreeConfig`. Deleted `target/review-copy/` afterwards and verified `git status --short` is clean at `d06288ef`.
- **Commands denied by worker policy (not worked around):** `git --version`, `git -C ... init`, and `du`.

### Only read (not executed)
- Git 2.39.5 behavior (only git 2.56.1 is installed here; git 2.39.5 options/behaviors were checked by code inspection against documented git 2.39 behavior and the handoff).
- macOS / case-insensitive filesystem behavior and the reftable ref backend (tested on Linux ext4/files backend only).
- `docs/agents/briefs/issue70-symbolic-refs.md`, `docs/agents/handoffs/issue70-symbolic-refs.md`, `docs/contracts/m2-stage1.md` (§3.5, S3–S7, S9, S14, §5, §8), `crates/atrium-protocol/src/limits.rs`, all 13 files in `crates/atrium-git/src/`, `crates/atrium-git/tests/{issue70,round3,audit,edge_cases,m2s1_git}.rs`, and `crates/atrium-git/tests/support/mod.rs`.
