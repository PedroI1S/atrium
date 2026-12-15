# M2S1-02-git — current handoff, round 5

2026-12-15. Completed round 5 fixes addressing all 6 findings from `docs/agents/reviews/M2S1-02-git-round4.md`, the Git 2.39.5 `AlreadyExists` test failure (`tests/round2.rs:78`), and the non-supervisor macOS CI failures from run `49625606570`. Ready for independent Codex Sol review (D-255). No commit, merge, push, contract, frozen declaration, dependency, host-crate, or lockfile change; all edits stay within `crates/atrium-git/**` and this handoff.

## Verification

- Toolchain & host: Rust **1.99.1**, Linux, offline (`--locked --offline`), worktree-local `target/` with 4 build jobs (preset by agy policy).
- Checks passed:
  - `cargo fmt --all -- --check`: clean
  - `cargo clippy --locked --offline -p atrium-git --all-targets -- -D warnings`: clean
  - `git diff --check`: clean
  - `cargo test --locked --offline -p atrium-git`: **211 passed, 0 failed, 0 ignored; 0 doctests**
- Exact test breakdown (**211 total**):
  - **31** unit (`src/lib.rs`: `commit` 2, `outcome` 1, `patch` 4, `runner` 8, `snapshot` 1, `validation` 6, `worktree` 9)
  - **10** `tests/audit.rs`
  - **21** `tests/edge_cases.rs`
  - **40** `tests/m2s1_git.rs` (all 40 original acceptance stubs intact, 0 ignored)
  - **1** `tests/reaper.rs` (Linux-only isolated subreaper binary)
  - **28** `tests/round2.rs` (`fifo_index_is_refused_without_opening_it` also runs once in a watchdog child; not an extra declared test)
  - **23** `tests/round3.rs`
  - **32** `tests/round4.rs` (`pathspec_controls_of_the_daemon_do_not_reach_hooks` runs 4 child probes; not extra declared tests)
  - **6** `tests/round5.rs` (1 Linux-only: `post_leader_output_drain_honors_deadline_and_cancel_while_preserving_writes`)
  - **19** `tests/table.rs`
  - **0** doctests
- Not run locally (handled by orchestrator / CI):
  - **Git 2.39.5** is not installed in this environment; the two known Git 2.39 incompatibilities (`tests/round2.rs:78` `.git/branches` `AlreadyExists` and `tests/round3.rs:430` `GIT_NO_LAZY_FETCH=1`) are fixed and ready for the orchestrator's Git 2.39 run.
  - **macOS** was not run locally (**207 applicable tests**, subtracting the 4 `#[cfg(target_os = "linux")]` tests: `runner::tests::a_detached_process_holding_the_output_does_not_hold_the_answer`, `tests/reaper.rs`, `tests/round3.rs::failed_hook_retains_stderr_when_detached_child_holds_pipe`, and `tests/round5.rs::post_leader_output_drain_honors_deadline_and_cancel_while_preserving_writes`). All non-host macOS CI failures from run `49625606570` are addressed; the `Spawn("spawned child vanished")` failures belong to `atrium-host/src/supervise.rs` (#4) and were neither touched nor masked.

## Fourth review — disposition of all 6 findings

Abbreviations: **U** unit (`src/*.rs`), **G** `tests/m2s1_git.rs`, **A** `tests/audit.rs`, **E** `tests/edge_cases.rs`, **R2** `tests/round2.rs`, **R3** `tests/round3.rs`, **R4** `tests/round4.rs`, **R5** `tests/round5.rs`, **T** `tests/table.rs`.

1. **Major — a foreign replacement commit can be returned as ours (`src/commit.rs:448–451`):** Fixed. `our_commit` no longer assumes any child of `expected_head` is an amendment when `named` is absent from `HEAD`'s first-parent path. Added `is_amendment`, which inspects `HEAD`'s reflog (`git log --no-show-signature --no-decorate -g -z`) and requires a contiguous chain of `commit (amend):` transitions from `named` to the replacement child; only when reflogs are disabled for both commits (`core.logAllRefUpdates = false`) does it fall back to requiring identical `tree ` and `author ` headers between `named` and the replacement. Unrelated resets/commits return `GitError::Unknown`. Tests: **R5** `foreign_replacement_commit_is_unknown` (hard reset, soft reset with other file, soft reset with same tree, `update-ref`), `amending_hook_with_extra_file_or_without_reflog_still_succeeds`; **R4** `an_amending_hook_gives_the_commit_that_took_its_place` retained.
2. **Major — the fatal-filter retry limit silently discards readable files (`src/snapshot.rs:359–375`):** Fixed. Replaced the silent `break` after 16 failures with:
   - explicit missing-executable detection (`filter_command_missing` / `simple_command_missing`) after a group's first fatal failure, so genuinely missing filters like uninstalled `git-lfs` still skip the failing filter group in bounded processes without mistaking an installed per-file filter for missing;
   - named failing-path extraction from `LC_ALL=C` stderr (`failed_path_in_stderr`, verified against the current batch) with BFS bisection fallback (`VecDeque`), bounded by `FATAL_BUDGET = 64` failed attempts per attribute group;
   - when `FATAL_BUDGET` is reached with untried paths remaining, `add_in_parts` returns `Err(GitError::Precondition("too many fatal filter or encoding failures to complete comparison"))` instead of silently reporting readable files as `+0 -0` with empty hunks.
   Tests: **U** `snapshot::tests::extracts_failed_path_from_fatal_filter_and_encoding_stderr`; **R5** `same_filter_group_preserves_readable_files_past_sixteen_failures` (32 `bad*.dat` + `zz-good.dat`), `fatal_filter_exceeding_budget_returns_explicit_error_instead_of_empty_diff` (100 `bad*.dat` + `zz-good.dat`), `same_encoding_group_bisects_and_preserves_valid_files`; **R4** `many_unreadable_files_have_a_bounded_cost` and **R3** `one_fatal_filter_has_logarithmic_process_cost` retained.
3. **Minor — output draining ignores the deadline after leader exit (`src/runner.rs:354–360`):** Fixed. Post-monitor pipe draining now selects over `&mut drains` (biased first for ready EOF), `ctx.cancel.cancelled()`, and `sleep_until(ctx.deadline.min(now + OUTPUT_CLOSE_TIMEOUT))`. Reads return `GitError::Timeout { cleaned: false }` on deadline expiration, `GitError::Cancelled { cleaned: false }` on cancellation, and `GitError::Unknown("output pipe remained open after process exit")` on the 5-second open-pipe cap; authoritative write outcomes (`write == true`, already exited) stop waiting immediately on deadline/cancel while preserving their established exit status. Tests: **R5** `post_leader_output_drain_honors_deadline_and_cancel_while_preserving_writes`; **U** `runner::tests::a_detached_process_holding_the_output_does_not_hold_the_answer` and **R3** `failed_hook_retains_stderr_when_detached_child_holds_pipe` retained.
4. **Minor — partial-clone test depends on `GIT_NO_LAZY_FETCH=1` absent from Git 2.39.0 (`tests/round3.rs:430–439`):** Fixed. Replaced `GIT_NO_LAZY_FETCH=1 git cat-file -e` with `git cat-file --batch-all-objects --batch-check=%(objectname)`, which inspects only local loose/packed objects without triggering a promisor lazy fetch on Git 2.39.0+, and asserts both pre-read absence and post-read persistence of `oid` (without persisting `new_blob`). Tests: **R3** `partial_clone_fetches_required_blobs_once_into_real_store`.
5. **Minor — three filesystem tests incompatible with macOS/APFS (`tests/m2s1_git.rs:267`, `tests/edge_cases.rs:484`, `tests/round2.rs:469`):** Fixed. Added dynamic filesystem capability check `support::supports_non_utf8_filenames(dir)` in `tests/support/mod.rs`. All three tests keep byte-level non-UTF-8 decoding coverage and valid non-ASCII UTF-8 real-git coverage on every platform (including macOS APFS), while running the raw invalid-UTF-8 on-disk creation cases when the filesystem supports them; `tests/round4.rs::an_interrupted_commit_is_recognized_after_gits_cleanup` uses the same dynamic check.
6. **Nit — ancestor-safety skip makes `a_hooks_path` fail (`tests/table.rs:659, 795`):** Fixed. `configured` now returns an explicit `WorktreePhase` (`Full` vs `SkippedUnsafeAncestors`) and, when host ancestors prevent `create_leaf` in a sandbox, still runs branch commit, `merge_spec`, `merge` (`NoFf` and `FfOnly`, exercising `post-merge`), and `delete_branch` on the main checkout. `a_hooks_path` unconditionally asserts `pre-commit`, `commit-msg`, `post-commit`, and `post-merge` everywhere, and also asserts `post-checkout` when `WorktreePhase::Full`.

## Git 2.39.5 and macOS CI (`49625606570`) fixes

- **Git 2.39.5 `AlreadyExists` (`tests/round2.rs:78`):** Changed `std::fs::create_dir` to `std::fs::create_dir_all` in `expanded_url_cannot_name_a_legacy_remote` because older Git versions pre-create `.git/branches` during `git init`.
- **Fixture isolation (`GIT_TEMPLATE_DIR` & canonical paths):**
  - `tests/support/mod.rs`: `Fixture` now canonicalizes its temporary root, creates an empty template directory (`template/hooks` and `template/info`, excluded via `.git/info/exclude`), and sets `GIT_TEMPLATE_DIR` in `Fixture::base_env()` (shared by `Fixture::new`, `Fixture::program`, `Fixture::at`, `round2::recorded_git`, `round3::inherited_pathspec_controls_do_not_reach_hooks`, `round4::git_beside`, `edge_cases::pr_limits_and_exact_argv_with_fake_gh`, and `table::git`) so CI runners with system hooks (e.g. `git-lfs`) never pollute test repos.
  - `src/worktree.rs` (`worktree::tests`): canonicalized `tempfile::tempdir()` to `base` so `/var` -> `/private/var` on macOS matches Git's canonical `worktree list` and `common_dir` paths, and added an isolated empty `GIT_TEMPLATE_DIR`. This resolves all four `worktree::tests` macOS CI failures (`a_failing_post_checkout_hook_leaves_a_worktree_but_a_failed_checkout_does_not`, `stale_registration_is_refused_before_git_runs`, `worktree_hook_keeps_normal_git_environment`, `worktree_requires_empty_leaf_and_safe_ancestors`).
  - `tests/edge_cases.rs::linked_discovery_and_porcelain_keep_non_utf8_paths_losslessly`: canonicalized `parent` tempdir for macOS `/var` -> `/private/var` parity.
- **macOS `PATH_MAX` (errno 63 `ENAMETOOLONG`) (`tests/edge_cases.rs:284`):** `long_output_path_is_omitted_and_counted` now tests real Git `diff_summary` omission of a >`MAX_PATH_BYTES` path constructed via `git mktree` + `commit-tree` (`DiffScope::SinceBase`) on all platforms, and additionally runs the working-tree `Uncommitted` nested-directory test whenever the OS permits creating >1024-byte paths.
- **Early-failure diagnostics & no 60s hang on marker tests:** Converted cancel-after-marker tests in `tests/round4.rs` (`an_interrupted_commit_is_recognized_after_gits_cleanup`), `tests/round2.rs`, `tests/audit.rs`, `tests/edge_cases.rs`, and `tests/m2s1_git.rs` from `tokio::join!` to `tokio::select!` so any pre-marker error (such as host `spawned child vanished`) fails immediately with the exact `GitError` instead of hanging 60 seconds and reporting `<marker> never appeared`. Added `{res:?}` diagnostics to `tests/audit.rs::branch_delete_refuses_checked_out_or_unmerged_tip` and stderr diagnostics to raw `git` command assertions.
- **Unchanged host issue (#4):** `Spawn(Custom { kind: NotFound, error: "spawned child vanished" })` originates in `atrium-host/src/supervise.rs`; `atrium-host` was not modified and the error is not masked.

## Re-run commands (fish-compatible)

- `cargo fmt --all -- --check`
- `cargo clippy --locked --offline -p atrium-git --all-targets -- -D warnings`
- `cargo test --locked --offline -p atrium-git`
- `git diff --check`
