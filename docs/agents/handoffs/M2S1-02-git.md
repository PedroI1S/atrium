# M2S1-02-git — current handoff, round 3

2026-12-14. Implemented the second review and CR-38/D-254. No commit, merge, push, contract, dependency or lockfile change. Repository edits stay in the owned crate and this handoff. No further contract request was needed. This document replaces the history.

Verification: Rust **1.99.1**, git **2.56.1**, Linux, offline, four build jobs, target `/tmp/atrium-m2s1-02-target-dir`. Final clippy (`--all-targets -- -D warnings`), fmt check, whitespace check and full suite pass. Final suite used normal test concurrency: **145 passed, 0 failed, 0 ignored; 0 doctests**. Breakdown: **23 unit + 10 audit + 21 edge cases + 40 original acceptance + 28 round-2 + 23 round-3**. The FIFO test also runs itself once in a watchdog child; that is not an additional declared test. All 40 original acceptance names remain, with none ignored.

Not proven here: git 2.39 is unavailable and was not downloaded; macOS was not run (**142 applicable tests**, three Linux-only). The sandbox maps `/` and `/home` to foreign uid 65534, so existing positive absolute-worktree integration tests can return early on that precondition. Five new worktree unit tests inject only a held starting directory into the same production ancestor walk and operation bodies: they execute real Git, removal, stale-registration, killed-checkout and hook checks without skipping. A host rerun is still needed to exercise positive traversal from the real `/`. No dedicated load generator was run; both two-thread and normal-concurrency suites passed on this shared machine. The final normal-concurrency run includes all 145 tests; the preceding two-thread run had 144 before the last unreadable-message regression was added.

Implementation: `runner::run_write` records verified start and actual exit separately from command/output/recorder errors. `outcome::proven` is the shared, table-tested decision for commit, merge, create/delete branch and worktree add: neither a missing verified start nor an ordinary nonzero exit can become success through an observed matching state. Interrupted branch operations conservatively retain their error. Commits verify the expected child (including a post-hook descendant), or the stricter message/path/parent proof after interruption. Merge verifies checkout, exact parents/tip and absence of an operation. Worktree add refuses existing registrations before Git and verifies a complete checkout after it.

Test abbreviations below: **G** `tests/m2s1_git.rs`; **R2** `tests/round2.rs`; **R3** `tests/round3.rs`; **A** `tests/audit.rs`; **E** `tests/edge_cases.rs`; **U** unit tests in the named source module. Each numbered line is the current disposition and its evidence.

## Second review — all 19 findings

1. Commit never reconciles prewrite `HeadMoved` or ordinary nonzero into success; R3 `precommit_head_race_is_not_our_commit`, `failed_commit_cannot_claim_foreign_child`, `interrupted_commit_requires_both_selected_paths_and_message`, `unreadable_message_is_not_proof_of_an_empty_message`.
2. Merge checks the target checkout, exact two parents for NoFf or exact tip for FfOnly, and actual ending; R3 `merge_checks_checkout_and_exact_parents`, `nonzero_merge_is_not_success_even_if_already_merged`.
3. Worktree add refuses stale registration, locked/prunable entries and repository/branch mismatch; U worktree `stale_registration_is_refused_before_git_runs`, `killed_checkout_is_not_a_complete_worktree`, `worktree_requires_empty_leaf_and_safe_ancestors`.
4. Private-index removals use `update-index --force-remove -z --stdin`; selection/intent paths use NUL stdin or a private pathspec file, including cleanup; R3 `directory_replaced_by_symlink_commits_with_deletions`, `large_unselected_deletions_use_stdin`, R2 `thousand_file_commit_uses_bounded_process_count`.
5. Snapshot first uses `add --ignore-errors -A`; fatal failures bisect a NUL-fed path list, rather than retry every good path separately; R3 `one_fatal_filter_has_logarithmic_process_cost` bounds a 1,000-good-file read to fewer than 60 recorded processes.
6. Concurrent same-tip branch creation returns Git's failure; R3 `branch_creation_race_is_failure_even_at_same_tip`. Deletion has the same attribution rule: `branch_deletion_failure_cannot_claim_foreign_deletion`.
7. Exit-zero commit returns the expected child on the first-parent route to HEAD, even with another hook commit on top; R3 `successful_commit_returns_its_child_before_post_hook_commit`, `successful_commit_with_unrelated_head_is_unknown`.
8. Drained stderr remains available in a bounded shared tail if a detached process retains the pipe; R3 `failed_hook_retains_stderr_when_detached_child_holds_pipe`.
9. Intent waits select against deadline/cancel; a separate owned finisher awaits intent and clears its row without spawning; R3 `deadline_and_cancel_answer_while_intent_is_blocked_then_clear`, U runner `interrupted_intent_finishes_then_clears_without_spawn`.
10. Every W method documents holding the root lock through completion, cancelling and awaiting, never dropping its future; matches CR-38 §3.5. Behavior retained; R2 `dropped_commit_cancels_with_cleanup_and_closes_record` remains its lifecycle regression.
11. Status, summary, file diff and fingerprint own their entire read, including the TempDir; R3 `dropped_read_keeps_private_directory_until_child_cleanup` proves the folder exists during termination and disappears afterward.
12. Main-entry correction uses core.worktree for submodules, toplevel when known, otherwise an explanatory Precondition for a linked separate-git-dir checkout; R3 `submodule_linked_discovery_uses_core_worktree`, `linked_separate_git_dir_without_core_worktree_is_explained`.
13. In a promisor repository a content-reading diff uses the real store as primary, private new blobs as an alternate and the private index. Git's lazy fetch persists only required historical objects. R3 `partial_clone_fetches_required_blobs_once_into_real_store` disables the remote before validating persistent blobs/re-reading, checks unchanged real index bytes and absence of new snapshot blobs in the real store.
14. Status passes `--no-show-stash` and ignores `#` records; R3 `stash_headers_are_not_files`.
15. Patch parsing retains only the requested exact path; the streaming omitted-line counter uses the same path selection, so former child files do not become omitted lines; R3 `replaced_directory_patch_contains_only_exact_file`, existing rename/type-change/non-UTF-8 and size-limit tests.
16. Strengthened tests and executed each requested mutation separately; complete results below. R2 filter marker, unreadable-HEAD wrapper, in-flight preflight cancellation and watchdog FIFO assertions replace the weak assertions. Worktree predicate tests run through an injected starting descriptor.
17. Strip all four inherited pathspec controls, including explicit base-env entries, while preserving Atrium's own read-only literal setting; R3 `inherited_pathspec_controls_do_not_reach_hooks`.
18. CR-38 supplies the settled S4/S5/S6/S7/S9/S13 wording; no further contract edit. The new attribution, intent, environment and leaf tests cover the corresponding implementation changes.
19. Existing leaf returns Precondition; branch=None documents detached/non-UTF-8. U worktree `leaf_removal_and_location_are_enforced`, R2 `non_utf8_worktree_branch_does_not_disable_discovery`.

## First review — current coverage of all 30 findings

1. Previewed URL cannot name another effective/legacy remote; R2 `expanded_url_cannot_name_a_remote`, `expanded_url_cannot_name_a_legacy_remote`.
2. Landed merge survives a late cancel, now with strict proof; R2 `landed_merge_survives_cancel_at_record_clear`.
3. Landed/unreadable/moved HEAD prevents destructive index cleanup; R2 `cancel_after_commit_lands_keeps_the_new_index`, `unreadable_postwrite_head_never_triggers_index_cleanup`.
4. Verified exit-zero writes do not depend on pipe closure; U runner `a_detached_process_holding_the_output_does_not_hold_the_answer`.
5. Repository environment is scrubbed, now including pathspec controls; U runner `repository_environment_is_removed_before_base_environment`, R3 inherited-pathspec test.
6. Unavailable content is isolated, good files remain readable, commit never hashes unselected content; R2 `unrelated_nested_repo_does_not_block_commit_or_status`, `commit_does_not_hash_unselected_files`, `unavailable_filter_content_has_a_metadata_fingerprint`, R3 process-bound test.
7. Read-created objects remain private, except persistent promisor fetches; R2 `snapshot_does_not_write_user_objects`, R3 dropped-read/promisor tests.
8. Index open is nonblocking and requires a bounded regular file; R2 `fifo_index_is_refused_without_opening_it` now demands the specific Precondition and has an external watchdog.
9. Deleted directory ids remain invalid; R2 `deleted_directory_is_not_a_file_id`, G `s5_directory_and_gitlink_ids_are_refused`.
10. Exact replacement/deletion selection includes symlink replacements; R2 `directory_replacement_requires_removed_ids`, R3 symlink/deletion tests.
11. Color and blank suppression cannot alter parsed content; R2 `diff_ignores_color_and_blank_suppression`.
12. All four hook-bearing commands preserve the normal locale/pathspec environment; R2 `hook_receives_normal_git_environment`, R3 `push_and_merge_hooks_keep_normal_git_environment`, U worktree `worktree_hook_keeps_normal_git_environment`.
13. Exit zero alone is insufficient for merge; R2 `merge_no_commit_config_cannot_report_old_head_as_merged`, R3 checkout/parent tests.
14. Commit and merge prewrite cancellation maps to cleaned=true; R2 `prewrite_cancel_reports_cleaned` now cancels an actually running preflight in each method.
15. Uncertain post-spawn push outcome stays Unknown; U runner `failed_confirm_terminates_and_clears_the_process`, A `killed_push_has_unknown_outcome_without_upstream`.
16. Valueless mirror is true and refused; R2 `valueless_mirror_is_true`.
17. Type-change headers are not hunk content; R2 `type_change_does_not_show_patch_headers_as_content`.
18. Rename source participates in the exact destination diff; R2 `rename_diff_matches_summary`, E `rename_binary_and_missing_newline`.
19. Escaped stderr retains its final reason; U runner `escaped_stderr_tail_keeps_final_reason`.
20. Interrupted intent eventually closes its row; U runner `interrupted_intent_finishes_then_clears_without_spawn`, R3 gated recorder test.
21. Owned tasks cancel, terminate and clear on caller drop; R2 dropped-commit and R3 dropped-read tests.
22. Git never prompts through the terminal; U runner repository-environment test asserts `GIT_TERMINAL_PROMPT=0`; existing push cancellation/rejection tests.
23. Worktree branches must be existing local branches and use the exact short checkout operand; R2 `worktree_refuses_remote_dwim_and_hash_operands`, `git_full_branch_ref_worktree_semantics`.
24. Leaf ownership is separate from Git registration (CR-36); U worktree `leaf_removal_and_location_are_enforced`, R2 `worktree_leaf_api_and_exact_branch`.
25. Non-UTF-8 branch names do not break discovery; R2 `non_utf8_worktree_branch_does_not_disable_discovery`.
26. Main checkout is corrected for separate git dirs and submodules, or refused when unknowable; R2 `separate_git_dir_preserves_main_checkout`, R3 linked/submodule tests.
27. Validation and staging are batched, including large legal selections; R2 `thousand_file_commit_uses_bounded_process_count` (fewer than 40 processes), existing long-path acceptance tests.
28. Retained strengthened G tests: `s7_unsafe_ancestors_are_refused`, `s7_remove_worktree_validates_path_and_ancestors`, `s5_directory_and_gitlink_ids_are_refused`, `s4_hook_rejected_push_fails_without_upstream`; new descriptor-root safety tests add non-skipping predicate coverage.
29. Author stops after its closing `>`; R2 `author_has_no_timestamp`.
30. Counts above explicitly subtract all three current Linux-only tests for macOS.

## Mutation results

Each mutation was installed alone and source restored in `finally` before the next. Every requested semantic mutation now fails a test, not merely compilation, and no parent test run hangs. **40 individual mutation runs: 37 behavioral failures, 3 diagnostic passes, 0 compiler failures, 0 outer timeouts.** Diagnostics were resolved: removing only one redundant commit cleanup mapping initially passed; redundant mappings were removed and removing the remaining mapping fails. Changing the bisection split to one initially still batched the good suffix, so the actual per-file fallback was then restored and fails. The first promisor test accidentally repopulated the real store while inspecting it; inspection now happens after disabling the remote, and omitting persistent prefetch fails.

| Requested mutation (second review 16) | Final result / failing test |
|---|---|
| Commit snapshots all files | Fail: R2 unselected-content marker |
| LC_ALL reaches hooks | Fail: R2 hook locale assertion |
| Literal controls reach push/merge hooks | Fail: R3 push/merge hook environment |
| Literal controls reach worktree hook | Fail: U worktree hook environment |
| Commit prewrite cleaned mapping removed | Fail: R2 in-flight prewrite cancel |
| Merge prewrite cleaned mapping removed | Fail: same test's merge case |
| Unreadable-HEAD guard removed | Fail: R2 wrapper observes forbidden cleanup attempt while real HEAD remains usable |
| Leaf removal never reports/removes success | Fail: U leaf removal/location success assertion |
| Add ancestor walk bypassed | Fail: U writable-ancestor refusal |
| Add empty-leaf predicate bypassed | Fail: U requires the empty-leaf Precondition rather than Git's later failure |
| Create-leaf location predicate bypassed | Fail: U repository/data location assertions |
| Successful commit parent predicate bypassed | Fail: R3 unrelated post-hook HEAD |
| Index regular-file predicate removed | Fail: R2 demands regular-file Precondition |
| O_NONBLOCK removed | Fail: FIFO watchdog kills and reaps the child after 30 seconds; parent test fails, suite does not hang |

Additional individual failing mutations restored old HeadMoved reconciliation, nonzero commit/branch success, loose merge/worktree success, stale-registration omission, deletion-through-add, actual per-file fallback, returning post-hook HEAD, discarded stderr, blocking intent, unowned reads, git-folder main discovery, temporary-only promisor fetches, stash-header counting, prefix patch parsing/counting, inherited pathspec controls and existing-leaf Spawn classification. Removing the interrupted message predicate and path predicate each fails independently. Treating an unreadable message as an empty message also fails independently. Logs and the sequential drivers remain under `/tmp/round3-mutation-*`, `/tmp/round3-mutations*.json` and `/tmp/round3-mutations*.py` for this session.

Whole-crate pass: matching repository state is no longer enough for a failed write; delete-branch was tightened alongside the four requested mutations. All request/repository-sized staging/removal operands now use NUL stdin or a private file; remaining appended diff operands are the single requested file and its rename source. Snapshot fallback scales with bad-path isolation, not every good file. Promisor prefetch delegates content selection/batching to Git's diff instead of fetching every blob in the repository. Exact-path patch selection also covers streamed omission counts. Tests use markers/recorder gates for race points, fake homes/configuration, local file remotes and executable installation; no network service or short timing window establishes correctness. No process launched by this task remains running.

Re-run (fish-compatible): `cargo fmt -p atrium-git -- --check`; `env CARGO_TARGET_DIR=/tmp/atrium-m2s1-02-target-dir CARGO_BUILD_JOBS=4 cargo clippy --offline -p atrium-git --all-targets -- -D warnings`; same environment with `cargo test --offline -p atrium-git`; `git diff --check`. Crate acceptance covers requirements 1–6 and S3–S7/S9/S13/S14/S18; daemon-owned locking, leaf journaling, recovery blocks and wire omission conversion remain the daemon's responsibilities under the frozen interfaces.

## Partial handoff, 2026-12-14 — round 4 (D-255)

The Opus worker stopped at the provider limit during round 4. The checkpoint includes changes to commit, merge, worktree and runner code, new patch and snapshot modules, and reaper, round 4 and table tests. The results above cover earlier revisions. Resume against docs/agents/reviews/M2S1-02-git-round3.md and CR-39. Check each of the 17 findings against this checkpoint, finish the missing fixes and tests, run the crate checks and integrated Linux verification, then request the Codex Sol review required by D-255.
