# M2S1-02-git — current handoff, round 6

2026-12-15. Completed round 6 fixes addressing both remaining Major findings from `docs/agents/reviews/M2S1-02-git-round5.md` under the amended S5 contract wording and Astra escalation guidance. Ready for independent Codex Sol review. No commit, merge, push, contract, frozen declaration (`src/lib.rs`), dependency, host-crate, or lockfile change; all edits stay within `crates/atrium-git/**` and this handoff.

## Verification

- Toolchain & host: Rust **1.99.1**, Linux, offline (`--locked --offline`), worktree-local `target/` with 4 build jobs (preset by agy policy).
- Checks passed:
  - `cargo fmt --all -- --check`: clean
  - `cargo clippy --locked --offline -p atrium-git --all-targets -- -D warnings`: clean
  - `git diff --check`: clean
  - `cargo test --locked --offline -p atrium-git`: **225 passed, 0 failed, 0 ignored; 0 doctests**
- Exact test breakdown (**225 total**):
  - **35** unit (`src/lib.rs`: `commit` 2, `outcome` 1, `patch` 4, `runner` 8, `snapshot` 5, `validation` 6, `worktree` 9)
  - **10** `tests/audit.rs`
  - **21** `tests/edge_cases.rs`
  - **40** `tests/m2s1_git.rs` (all 40 original acceptance stubs intact, 0 ignored)
  - **1** `tests/reaper.rs` (Linux-only isolated subreaper binary)
  - **28** `tests/round2.rs` (`fifo_index_is_refused_without_opening_it` also runs once in a watchdog child; not an extra declared test)
  - **23** `tests/round3.rs`
  - **32** `tests/round4.rs` (`pathspec_controls_of_the_daemon_do_not_reach_hooks` runs 4 child probes; not extra declared tests)
  - **6** `tests/round5.rs` (1 Linux-only: `post_leader_output_drain_honors_deadline_and_cancel_while_preserving_writes`)
  - **10** `tests/round6.rs`
  - **19** `tests/table.rs`
  - **0** doctests
- Not run locally (handled by orchestrator / CI):
  - **Git 2.39.5** (orchestrator runs Git 2.39.5 verification).
  - **macOS** (**221 applicable tests**, subtracting the 4 `#[cfg(target_os = "linux")]` tests: `runner::tests::a_detached_process_holding_the_output_does_not_hold_the_answer`, `tests/reaper.rs`, `tests/round3.rs::failed_hook_retains_stderr_when_detached_child_holds_pipe`, and `tests/round5.rs::post_leader_output_drain_honors_deadline_and_cancel_while_preserving_writes`).

## Fifth review — disposition of both findings

Abbreviations: **U** unit (`src/*.rs`), **R3** `tests/round3.rs`, **R4** `tests/round4.rs`, **R5** `tests/round5.rs`, **R6** `tests/round6.rs`.

1. **Major — replacement attribution still accepts another operation’s commit (`src/commit.rs:389–465`):** Fixed per amended S5 and Astra resolution.
   - Removed the heuristic `is_amendment` (reflog `commit (amend):` subject check and tree/author header fallback).
   - When Git exits 0 and names a commit on `expected_head` that has disappeared from `HEAD`'s first-parent history without proof of attribution, `our_commit` now returns `GitError::Unknown` with a clear message (`"a commit may have landed, but HEAD moved away from commit <oid> without proof of attribution"`).
   - `commit_impl` returns `Err(unproven)` directly without calling `restore_index` when exit 0 is unproven or when an interrupted commit observes HEAD moved, keeping the replacement commit and the index completely untouched.
   - Preserved ordinary named-commit success, hook commits on top of the named commit, wrong-parent rejection (`"on top of another"`), nonzero-exit rejection, interruption proof rules, `HeadMoved` intent-to-add cleanup, and the frozen API.
   - Tests:
     - **R6** `foreign_amend_removing_requested_change_is_unknown_and_leaves_index_intact`
     - **R6** `disabled_reflogs_fixed_author_foreign_soft_reset_recommit_is_unknown`
     - **R6** `genuine_post_commit_hook_amendments_are_unknown_and_intact_with_reflogs_on_and_off`
     - **R5** `foreign_replacement_commit_is_unknown`, `indistinguishable_amending_hook_returns_unknown_with_or_without_reflog` (updated per amended S5)
     - **R4** `an_amending_hook_returns_unknown_and_leaves_replacement_intact` (updated per amended S5); `a_commit_on_top_of_a_foreign_one_is_unknown`, `a_commit_whose_output_was_lost_needs_the_proof`, `an_interrupted_commit_is_recognized_after_gits_cleanup`, `a_moved_head_leaves_no_intent_to_add_entry`, `hook_stdout_lines_do_not_hide_gits_commit_summary` retained; **R3** `successful_commit_returns_its_child_before_post_hook_commit` retained.

2. **Major — missing-filter detection silently hides readable files with a relative PATH (`src/snapshot.rs:359–575`):** Fixed per Astra escalation guidance.
   - Replaced the shell-character blacklist with a conservative allowlist recognizer (`literal_executable_token`) accepting only a single literal ASCII executable token (`[A-Za-z0-9/._+-]`, excluding `.`, `..`, trailing `/`, and shell builtins/reserved words). Commands with arguments, quoting, expansion (`~`, `$`), shell syntax, or `%f` remain uncertain and use existing retries/bisection.
   - Resolved relative and empty `PATH` components against `wt`, preserved the distinction between unset `PATH` (`None` -> uncertain) and empty `PATH` (`Some("")` -> `wt`), and prepended the same executable's `git --exec-path` result (cached across `add_in_parts`, also resolved against `wt`).
   - Verified `filter.<name>.required` is `true`, preserved Git's `process`-before-`clean` precedence, and treated config-query errors (non-1 exit, overflow, non-UTF-8), unset `PATH`, existing entries, and filesystem metadata errors (non-`NotFound`/`NotADirectory`) as uncertainty rather than missing. Filesystem metadata checks run under `self.blocking(ctx, ...)` so deadlines and cancellation are respected.
   - Shared `FATAL_BUDGET = 64` across `add_in_parts` while caching per-filter absence and `git --exec-path` lookups so truly missing literal executables still skip in bounded processes and exhausted budgets return an explicit `GitError::Precondition`.
   - Tests (all verifying summary counts and real hunk content with daemon cwd != `wt`, isolated temp dirs and per-test env, no process-wide env mutation):
     - **U** `snapshot::tests::literal_executable_token_accepts_only_single_literal_tokens`, `candidate_paths_resolves_exec_path_relative_and_empty_entries_against_wt`, `resolve_effective_path_distinguishes_unset_from_empty_path`, `metadata_errors_and_existing_files_are_not_demonstrably_absent`, `extracts_failed_path_from_fatal_filter_and_encoding_stderr`
     - **R6** `missing_filter_resolves_relative_empty_absolute_and_mixed_path_entries`, `missing_filter_finds_executable_available_only_via_git_exec_path`, `missing_filter_treats_tilde_and_percent_f_commands_as_uncertain`, `missing_filter_preserves_process_precedence_over_clean`, `truly_missing_relative_literal_filter_skips_in_bounded_processes`, `relative_path_mixed_filter_past_sixteen_failures_and_budget_exhaustion`, `relative_path_filter_covers_both_scopes_real_index_deadline_and_cancel`
     - **R5** `same_filter_group_preserves_readable_files_past_sixteen_failures`, `fatal_filter_exceeding_budget_returns_explicit_error_instead_of_empty_diff`, `same_encoding_group_bisects_and_preserves_valid_files`; **R4** `many_unreadable_files_have_a_bounded_cost`; **R3** `one_fatal_filter_has_logarithmic_process_cost` retained.

## Re-run commands (fish-compatible)

- `cargo fmt --all -- --check`
- `cargo clippy --locked --offline -p atrium-git --all-targets -- -D warnings`
- `cargo test --locked --offline -p atrium-git`
- `git diff --check`


---

# M2S1-02-git — round 7 update (sixth review fix)

2026-12-15. Fixed the remaining Major finding from `docs/agents/reviews/M2S1-02-git-round6.md` in `crates/atrium-git/src/snapshot.rs` with tests first in `crates/atrium-git/tests/round7.rs`. No frozen declaration (`src/lib.rs`), contract, dependency, lockfile, or git-state changes.

## Root-cause fix

- **Never drop a file solely on stderr diagnostics (`crates/atrium-git/src/snapshot.rs`):** `add_in_parts` now treats `failed_path_in_stderr` strictly as an advisory hint and verifies the hinted candidate alone with `self.add(ctx, wt, [candidate], env)` before discarding it.
  - If the individual probe succeeds (`Ok(())` or non-fatal exit 1), the hint was a false positive (lossy UTF-8 collision, embedded newline, ambiguous quoted encoding diagnostic, or filter-emitted stderr): the readable candidate is kept staged, `false_hints` is incremented, and the remaining batch is bisected. After `MAX_FALSE_HINTS = 2` false hints in a group, hint prioritization is disabled for that group in favor of bounded bisection.
  - Only a candidate whose individual `git add` fails fatally is discarded, preserving `FATAL_BUDGET = 64` (erroring with `GitError::Precondition` once `attempts > FATAL_BUDGET`) and existing many-failure performance/budget guarantees (`round3`–`round6`).

## Added regressions (`crates/atrium-git/tests/round7.rs`, 3 tests)

1. `mixed_filter_lossy_utf8_filename_collision_preserves_readable_file`: Linux reproducer (`*.dat filter=mixed`, required `./hooks/filter` rejecting `FAIL` and accepting `good line`, failing raw `bad\xff.dat` alongside readable literal `bad\u{FFFD}.dat`, guarded via `supports_non_utf8_filenames` with valid-UTF-8 fallback for APFS/macOS), asserting summary counts (+1 −0 vs +0 −0 by `FileId`), actual hunks (`["good line"]` vs empty), `truncated: false`, both `Uncommitted` and `SinceBase`, and untouched real `.git/index`.
2. `mixed_filter_ambiguous_diagnostics_and_newline_filename_preserve_readable_file`: cross-platform summary + hunk regressions for embedded-newline filename (`x\nfatal: zz-good.dat`) and ambiguous quoted `working-tree-encoding` diagnostic (`a.u16' from x.u16` alongside readable `a.u16`).
3. `mixed_filter_spoofed_filter_stderr_preserves_readable_files_with_bounded_cost`: cross-platform regression with a process filter emitting spoofed `fatal: goodXX.dat: clean filter 'mixed' failed` stderr lines, verifying all 40 readable files keep +1 −0 and real hunks with bounded bisection process count (`< 40`).

## Verification (round 7)

- Host & toolchain: Rust **1.99.1**, Linux, `--locked --offline`, worktree-local `target/`, 4 build jobs.
- `cargo fmt --all -- --check`: clean
- `cargo clippy --locked --offline -p atrium-git --all-targets -- -D warnings`: clean
- `git diff --check`: clean
- `cargo test --locked --offline -p atrium-git`: **228 passed, 0 failed, 0 ignored; 0 doctests**
  - **35** unit (`src/lib.rs`), **10** `tests/audit.rs`, **21** `tests/edge_cases.rs`, **40** `tests/m2s1_git.rs`, **1** `tests/reaper.rs`, **28** `tests/round2.rs`, **23** `tests/round3.rs`, **32** `tests/round4.rs`, **6** `tests/round5.rs`, **10** `tests/round6.rs`, **3** `tests/round7.rs`, **19** `tests/table.rs`, **0** doctests.
- Not run locally: **Git 2.39.5** and **macOS** (**224 applicable tests**, all 3 `round7.rs` tests applicable with non-UTF-8 FS guard).
