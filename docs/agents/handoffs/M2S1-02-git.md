# M2S1-02-git — round 2 rework handoff

2026-12-13, round 2. This section supersedes the historical handoff below. Read the round-1 review, its three reproduction files, CR-36, D-252, the changed contract sections and the runner/test notes below before changing the owned crate. No commit, merge or push was performed. Changes are confined to `crates/atrium-git/**`, this handoff, and the explicitly authorized append of CR-37 to change-requests; frozen declarations are unchanged apart from adding CR-36's two leaf methods.

**Not ready for an unconditional conformance/merge claim:** CR-37 requests a decision about unstaged rename pairing versus the prohibition on hashing unselected files. Indexed rename pairing and selected-destination pairing are enforced; detecting an unselected untracked destination's rename similarity without inspecting its contents cannot be implemented from the frozen CommitRequest. The concrete reproduction and proposed contract choices are in CR-37. This is a contract decision, not a request to defer an ordinary implementation fix.

Current verification: Rust 1.99.1, git 2.56.1, offline, four build jobs, `/tmp/atrium-m2s1-02-target-dir`. **116 passed, 0 failed, 0 ignored: 17 unit, 10 audit, 21 edge cases, 40 original acceptance tests, 28 round-2 regressions; 0 doctests.** Final fmt, clippy `--all-targets -- -D warnings`, full suite and `git diff --check` passed. All foreground test/tool sessions ended; no task subprocess is intentionally left running. Two existing tests are Linux-only, so **114 apply to macOS**; the round-1 source count was 83 there, not 84. No git 2.39 or macOS execution is claimed. The owner-safe add/remove and leaf-identity success path still needs its host run: this sandbox maps `/home` to uid 65534 and correctly refuses it. The unit traversal tests exercise safe held directories independently of that mapping.

`R` below means `tests/round2.rs`, `G` means `tests/m2s1_git.rs`, `U` means runner unit tests. Each numbered review finding:

1. Refuse effective config keys whose remote subsection equals the expanded URL, and legacy `remotes/` or `branches/` aliases, in preview and revalidation; R `expanded_url_cannot_name_a_remote`, `expanded_url_cannot_name_a_legacy_remote`. Git's config section/key casing is canonicalized by `config --name-only`; subsection names remain case-sensitive, as remote lookup does.
2. Merge completion reads fresh HEAD/operation/ancestry under an independent cleanup context; R `landed_merge_survives_cancel_at_record_clear`.
3. Verify HEAD before touching added entries; landed direct-child commits succeed even after interruption, unreadable/moved HEAD prevents index cleanup; R `cancel_after_commit_lands_keeps_the_new_index`, `unreadable_postwrite_head_never_triggers_index_cleanup`.
4. Verified group exit and exit status decide writes despite a retained output pipe; reads still require complete output; U `a_detached_process_holding_the_output_does_not_hold_the_answer` now tests both outcomes.
5. Remove the full local-env-vars list plus the legacy internal prefix before applying explicit base/private environment; U `repository_environment_is_removed_before_base_environment`.
6. Snapshots fall back to per-path adds; unavailable content has zero content counts and no hunks, with path plus lstat mode/size/mtime/ctime (nanoseconds included), or error kind, in the fingerprint. Status file/conflict/untracked counts come from porcelain v2. Commit snapshots add only selected existing paths and tracked deletions; R `unrelated_nested_repo_does_not_block_commit_or_status`, `commit_does_not_hash_unselected_files`, `unavailable_filter_content_has_a_metadata_fingerprint`.
7. Snapshot objects and trees go to its temporary object directory; real objects are a quoted, byte-preserving alternate; R `snapshot_does_not_write_user_objects` and the existing split/racy/unborn index regressions.
8. Index opens are nonblocking, require a regular file, enforce the raw-output size limit, and copy in spawn_blocking selected against cancel/deadline; R `fifo_index_is_refused_without_opening_it`. Other direct filesystem operations inspect metadata/directories rather than reading hostile file contents; git's own reads remain supervised.
9. Tracked deletion validation requires an exact entry path; R `deleted_directory_is_not_a_file_id`, strengthened G `s5_directory_and_gitlink_ids_are_refused`.
10. Paths below a replaced non-directory can represent exact tracked deletions; replacing a directory requires selecting its removed indexed children; R `directory_replacement_requires_removed_ids`.
11. Diff disables color and blank-context suppression explicitly; R `diff_ignores_color_and_blank_suppression`.
12. Hook-bearing commands receive none of Atrium's literal-pathspec/optional-lock/locale overrides. Commit operands use `:(top,literal)`; R `hook_receives_normal_git_environment`, existing pathspec/non-UTF-8 acceptance tests.
13. Merge exit zero is checked for no operation and inclusion of the previewed tip, otherwise aborted and verified; R `merge_no_commit_config_cannot_report_old_head_as_merged`.
14. Commit preflight and merge revalidation map cancellation before real writes to cleaned true; R `prewrite_cancel_reports_cleaned`, existing cancellation and conflict tests.
15. Push maps failed confirm, wait, uncertain spawn identification and output errors after spawn to Unknown; U `failed_confirm_terminates_and_clears_the_process` now asserts the push-specific result and both recorded pids disappear. Existing killed/cancelled push tests still assert no upstream.
16. Mirror is read with git's boolean parser, so a valueless setting is true; R `valueless_mirror_is_true`.
17. Each new diff header leaves the previous hunk; R `type_change_does_not_show_patch_headers_as_content`.
18. File diff finds the rename's old path and includes both literal paths; R `rename_diff_matches_summary`.
19. Escaped stderr budget trims from the start, retaining the final reason; U `escaped_stderr_tail_keeps_final_reason`.
20. A started intent future finishes, then a cancelled/expired call clears the returned row without spawning; U `interrupted_intent_finishes_then_clears_without_spawn`.
21. Supervision runs in an owned task; dropping its caller cancels it with grace and closes the row. Commit/merge/push also own their post-write reconciliation; R `dropped_commit_cancels_with_cleanup_and_closes_record`.
22. Every command sets GIT_TERMINAL_PROMPT=0; U `repository_environment_is_removed_before_base_environment` checks it.
23. Worktree add verifies refs/heads/<branch> exists and verifies the returned branch. It uses --no-guess-remote and the short checkout operand because git interprets a fully qualified operand as detached; R `worktree_refuses_remote_dwim_and_hash_operands`, `git_full_branch_ref_worktree_semantics`.
24. CR-36 create_leaf/remove_empty_leaf separate folder ownership from git. Add requires an existing empty user-owned leaf and safe ancestors; R `worktree_leaf_api_and_exact_branch` plus traversal units. The daemon stores the returned dev/ino and owns failure/crash recovery.
25. A non-UTF-8 worktree branch is retained with branch=None; R `non_utf8_worktree_branch_does_not_disable_discovery`.
26. Equal absolute git/common directories make show-toplevel authoritative for the main checkout; R `separate_git_dir_preserves_main_checkout` and existing lossless linked discovery.
27. Commit validates all selected paths with one index listing and one recursive tree listing, and derives intent-to-add candidates from that index set; R `thousand_file_commit_uses_bounded_process_count` asserts fewer than 40 processes for 1,000 files.
28. All four named tests were strengthened and fault-injected individually: bypassing leaf traversal, bypassing removal traversal, accepting prefix-matched deleted directories, and installing upstream after rejection each made its named test fail. Sources restored after each run. G `s7_remove_worktree_validates_path_and_ancestors` now includes an actual registered worktree under a group-writable ancestor; the directory test includes tracked children after deletion; rejected push checks both branch upstream keys.
29. Author ends at the final `>`; R `author_has_no_timestamp`.
30. Corrected the historical macOS count below and recorded the current platform count above.

Red/green evidence: the first five new regressions were all observed failing before their fixes; subsequent runs also observed separate-git-dir, hook environment, private object isolation and empty nested repository failures. The FIFO case was not deliberately allowed to wedge the old runtime: its old-code failure is the supplied reviewer reproduction. The four finding-28 mutations were run sequentially under 90-second outer bounds, and all four failed behaviorally, not at compilation. Other new tests cover the supplied reproductions but were not all individually rerun against a complete round-1 checkout; no stronger tests-first claim is made.

Whole-crate audit: machine consumers use NUL records/full hashes rather than quotePath/core.abbrev/log formatting; diff explicitly overrides color and blank suppression; log.* and i18n.logOutputEncoding have no log parser here. Status counts are porcelain v2, independent of status display config. Commit paths are literal arguments; branch-tip validation uses exact refs, and create/delete reconcile refs in fresh contexts. Merge options that defer completion cannot produce a false success. Push has explicit refspec, follow-tags/submodule/push-option controls and target-alias refusal. User signing, commit cleanup, filters and merge strategies remain git behavior under bounded supervision, with repository-state reconciliation after writes. No automatic command enables hooks, fsmonitor, external diff or textconv.

Runtime shutdown: if the caller future disappears while Tokio remains alive, owned cleanup continues. If the runtime itself is destroyed, async tasks can no longer finish: the existing guard attempts immediate synchronous process termination, and an uncleared durable row is intentionally left for startup recovery. No record is falsely cleared in that case. Atrium never deletes git lock files.

Validation commands (fish-compatible): `cargo fmt -p atrium-git`; `env CARGO_TARGET_DIR=/tmp/atrium-m2s1-02-target-dir CARGO_BUILD_JOBS=4 cargo clippy --offline -p atrium-git --all-targets -- -D warnings`; same environment with `cargo test --offline -p atrium-git`; `git diff --check`. No dependency or lockfile change. All 40 original test names remain and none is ignored.

---

# Historical round-1 handoff

2026-12-13. Implementation, all original acceptance tests, independent audit fixes, and the CR-32 continuation are finished. **CR-32 is accepted under D-226 (D-251); external verification gates below remain.** The crate uses safe rustix 1.1.5 APIs (fs/process) and the permitted tempfile dependency; no unsafe code or unsafe-code lint exceptions remain, including tests.

No commit, merge or push was performed by this continuation. Frozen declarations in lib.rs and shared supervision functions were unchanged. Edits are in the owned crate and handoff, plus the explicitly authorized one-line CR-32 acceptance and only atrium-git's dependency entry in Cargo.lock (libc replaced by rustix). Builds were offline.

## Delivered

- Discovery/version checks, lossless porcelain worktree paths, ref resolution, exclusive branch creation, expected-tip/merged/checked-out branch deletion checks.
- Descriptor-relative no-follow traversal, owner/mode checks, private leaf creation and linked-worktree registration validation now use safe rustix openat/mkdirat/geteuid. Held descriptors and error messages are preserved; stored ownership/LeafId checks remain the daemon's. The Linux descendant test uses safe rustix subreaper/waitpid APIs and restores the previous subreaper setting.
- Status, both diff scopes, private-index working-tree snapshots, unborn HEAD, merge-base refusal, renames, binary files, symlink target text, tracked deletions, ignored-but-tracked files and conflicts without hunks. Raw, line, collection and serialized response budgets.
- Fingerprints leave the real index byte-identical, including split/unborn indexes. The private copy retains the original index mtime so git's racy-entry checks detect same-size edits.
- Selected-file commits, literal FileIds, both rename ids required, intent-to-add, HEAD preconditions and honest post-failure HEAD/index/flags checks. Excluded staged files/deletions/renames stay staged; selected partially staged paths use working-tree content. Hooks run.
- Safe push previews, fixed-point rewriting, exact frozen push argv, locked-caller spec revalidation, success-time tracking installation, Unknown for interrupted/signal-killed pushes, no retry.
- Main-checkout merge preview/blockers, both-tip validation, cleanliness/operation/FF checks, abort and verified cleanup. Bounded supervised gh PR argv/output and input limits.
- Every process follows intent → spawn_recorded (CR-33: a failed spawn clears the record only if no process was started) → confirm → terminate → clear only after verified cleanup; uncertain cleanup calls unverified. Concurrent bounded stdout/stderr drains count omitted patch lines.
- CR-29 shutdown: wait_exited without reaping; request_stop for the whole group; wait_group_exited under a five-second deadline; terminate with zero grace. This is for a cancel or a timeout only: after a natural exit or a failed confirm, the rest of the group is killed at once by `terminate`, as M2S1-03's runner does, so an ordinary git command never waits for a group. The private unsafe waitid probe was removed. Git now has time to remove its own index locks; Atrium never deletes git lock files.
- Complete runtime worktree/conflict lists let the daemon omit oversized wire items and calculate omission counts, without cutting semantic paths.

## Verification and exact counts

Rust **1.99.1**, git **2.56.1**, Linux. Offline builds, four jobs, /tmp/atrium-m2s1-02-target-dir, foreground execution. No main-checkout target use.

| Target | Passed | Failed | Ignored |
|---|---:|---:|---:|
| Unit tests | 14 | 0 | 0 |
| tests/m2s1_git.rs (original stubs) | 40 | 0 | 0 |
| tests/edge_cases.rs | 21 | 0 | 0 |
| tests/audit.rs (this continuation) | 10 | 0 | 0 |
| **Total** | **85** | **0** | **0** |
| Doctests | 0 | 0 | 0 |

CR-32 continuation verification: fmt and offline clippy with `-D warnings` passed; the full suite passed **three consecutive times**, each with **83 passed, 0 failed, 0 ignored** (249 successful test executions total), plus 0 doctests. Counts are unchanged: this continuation replaces syscall bindings without adding or removing tests. Cargo.lock changed only in atrium-git's own entry. Final diff whitespace checks passed; all foreground commands completed with no test process left running.

Afterwards the orchestrator merged host primitives round 6, moved the runner to `spawn_recorded` (CR-33) and limited the grace period to cancels and timeouts. Two new unit tests: 85 in all. Running 24 copies of every test binary at once then showed two more problems, both fixed:
- **In the runner:** the output had 200 ms to close after git ended. A process started elsewhere in the program holds a copy of the pipe until its `exec`, so on a busy machine a git command that had worked was answered `Unknown` (11 of 768 runs). It is five seconds now.
- **In the tests:** they wrote a script and ran it, which fails with `ETXTBSY` if another test forks in between. `support::executable` writes it through a child process. Three tests no longer depend on short fixed times.

After that, 576 of 576 runs passed under the same load.

Passed commands (fish-compatible):

```text
cargo fmt --all
env CARGO_TARGET_DIR=/tmp/atrium-m2s1-02-target-dir CARGO_BUILD_JOBS=4 cargo clippy --offline -p atrium-git --all-targets -- -D warnings
env CARGO_TARGET_DIR=/tmp/atrium-m2s1-02-target-dir CARGO_BUILD_JOBS=4 cargo test --offline -p atrium-git
git diff --check
```

All 40 original test names remain, every body has real behavioral assertions, and none is ignored. No unimplemented!, todo!, or ignored test remains. New regressions ran red for rename selection, oversized enumeration, killed push, conflict omission accounting and racy-index handling, then green. The final full run includes the index fix; an earlier full run caught its intermittent failure.

Fixtures create repositories and fake HOME, fixed identity, GIT_CONFIG_GLOBAL=/dev/null and GIT_CONFIG_NOSYSTEM=1. Pushes use local file repositories; gh is faked. No network, credentials or real user configuration is needed. All launched commands completed and fixtures were removed. Process tests verify recorded pid disappearance, descendant reaping and clear/unverified ordering. No task subprocess is intentionally left running.

## Numbered requirement audit

Exact test names below: **G** = tests/m2s1_git.rs; **E** = tests/edge_cases.rs; **A** = tests/audit.rs. Unit tests name their module.

| §8 requirement | Code checked | Tests |
|---|---|---|
| 1: S4–S7/S9, minimum/current git | push, commit, merge, worktree, repository, runner | All promise rows below; G req1_git_2_39_and_current; E old_git_is_refused_and_non_repository_is_reported. Current git passed; actual 2.39 run outstanding. CR-32 resolved under D-251. |
| 2: every client FileId/literal pathspec | validation; changes validate_file_at; commit; runner execute | G req2_literal_pathspecs_for_client_paths, s5_pathspec_shaped_and_non_utf8_names, s5_directory_and_gitlink_ids_are_refused; E symlink_parent_and_over_limit_context_refused; all six validation unit tests. Commit/file_diff are the only FileId inputs; both decode/check before use. |
| 3a: SinceBase/S18 | changes comparison_commit | G s18_since_base_lists_committed_work_of_external_worktree, s18_no_merge_base_is_precondition. |
| 3b: Uncommitted HEAD/empty tree | changes comparison_commit/diff_args/snapshot | G req3_uncommitted_against_head_or_empty_tree; E staged_deletion_and_committed_deletion_can_be_diffed, tracked_ignored_addition_is_in_the_snapshot; A snapshot_preserves_racy_index_detection. |
| 3c: symlink target | changes file_diff_impl | G req3_symlinks_show_target_text. |
| 3d: capped Full context | changes file_diff_impl; runner drain | G req3_full_context_is_capped, s14_file_diff_cut_by_serialized_size, s14_long_line_is_cut; E display_lines_obey_serialized_limits_with_control_characters. |
| 4: conflicts listed/no hunks | changes conflicts/diff_summary_impl/file_diff_impl | G req4_conflicted_files_listed_without_hunks. |
| 5: real index untouched | changes snapshot; lib tree_fingerprint body | G req5_tree_fingerprint_leaves_index_untouched; A fingerprint_keeps_split_index_and_unborn_index_untouched, snapshot_preserves_racy_index_detection. |
| 6: deadline/cancel/S13 | runner execute/Guard | G req6_deadline_and_cancel_leave_no_process; E read_deadline_cancels_large_repository_work, push_cancel_after_spawn_is_unknown_and_does_not_install_upstream; runner units below; A stop_grace_allows_descendant_cleanup_before_group_kill. |

## §4 promise → Test audit

### S3 — authorization, previews, write domain

The daemon owns App-only dispatch, preview id expiry/single use, root locks and locked recomputation. The crate revalidates push/merge specs and HEAD, and schedules no automatic writes. G s6_moved_tip_is_refused tests both sides. E mirror_remote_and_moved_push_are_refused tests moved push. E commit_head_precondition_and_unborn_head tests two commits with one expected HEAD (second refused) and successful unborn commit. Socket assertions for absent argv on reused/expired previews belong to M2S1-07a; not claimed run here.

### S4 — bounded push effects

- G s4_push_argv_is_bounded: exact argv, commit:refs/heads/branch, no force.
- G s4_two_url_remote_is_refused: multiple push URLs refused.
- G s4_push_insteadof_rewrite_is_previewed_and_contacted: expanded local destination receives the commit; original local destination remains empty.
- G s4_chained_rewrite_is_refused: a→b→c refusal.
- G s4_explicit_pushurl_is_used: actual push reaches only pushurl's local repository, leaving the read repository empty.
- G s4_option_shaped_and_ext_urls_are_refused: dash-shaped, ext, fd and control-character transports.
- G s4_new_branch_gets_its_upstream: remote/merge config and tracking ref match pushed tip.
- G s4_hook_rejected_push_fails_without_upstream: Failed, no tracking installation.
- E mirror_remote_and_moved_push_are_refused, trailing_newline_and_unicode_controls_in_push_urls_are_refused, over_limit_refs_remotes_paths_and_pr_bases_are_invalid, push_cancel_after_spawn_is_unknown_and_does_not_install_upstream; A killed_push_has_unknown_outcome_without_upstream extend these promises. Tracking installation returns false on revalidation/update failure; no retry.

### S5 — exact selected-file commit

- G s5_excluded_prestaged_file_stays_staged.
- G s5_staged_deletion_and_rename_are_excluded.
- G s5_partially_staged_selected_file_commits_worktree_content.
- G s5_pathspec_shaped_and_non_utf8_names: -n, *, :(glob)x, non-UTF-8.
- G s5_directory_and_gitlink_ids_are_refused.
- G s5_hook_failure_reports_cleaned: failed hook removes new intent-to-add entries; HEAD unchanged.
- G s5_cancel_during_hook_reports_cleaned: now asserts cleaned true, no index.lock, no lingering intent-to-add and unchanged HEAD.
- E tracked_deletion_is_committable, hook_index_mutation_is_not_reported_clean, hook_intent_to_add_flag_mutation_is_detected: deletion acceptance and honest false cleanup after hook index/flag mutation.
- A rename_selection_requires_both_ids: either half refused with byte-identical index, then both successfully committed.

### S6 — main checkout merge, verified cleanup

- G s6_conflict_aborts_and_is_cleaned: conflict/abort, starting HEAD, clean status.
- G s6_abort_failure_is_not_cleaned: forced abort failure leaves MERGE_HEAD and cleaned false. Persisting MergeResidue belongs to the daemon.
- G s6_untracked_file_blocks_merge: blocker and execution refusal.
- G s6_moved_tip_is_refused: movement on either side refused.
- E merge_fast_forward_and_no_ff_succeed: both modes and resulting content/tip.
- A non_fast_forward_and_operation_block_merge: FF refusal and in-progress cherry-pick blocker.
- A conflict_paths_are_complete_for_daemon_omission_accounting: all 101 runtime paths survive for the daemon's 100-path wire cap and omitted counter.

### S7 — worktrees and branches

- G s7_unsafe_ancestors_are_refused: symlink, dot-dot and writable ancestry.
- G s7_remove_worktree_validates_path_and_ancestors: main/unregistered removal refused; owner-safe hosts also assert add/remove success.
- G s7_create_branch_fails_if_it_exists.
- G s7_delete_branch_is_bound_to_tip.
- G s7_never_prunes: discovery/ref creation retain a stale worktree registration.
- worktree unit nofollow_walk_creates_private_directories_and_refuses_symlinks: descriptor walk, 0700 creation, symlink/mode rejection from a held owned directory.
- worktree unit foreign_owner_and_writable_modes_are_refused: user/root accepted, other owner and unsafe modes refused.
- A branch_delete_refuses_checked_out_or_unmerged_tip.

**Sandbox qualification:** / and /home map to uid 65534 while the worker is uid 1000. S7 correctly refuses all such absolute ancestry. The removal test makes actual refusal assertions and returns on that condition; it does not weaken owner checks. Full add/remove success must run on an owner-safe host. The directory-walk unit test exercises creation/no-follow behavior here from a held owned directory. CR-32's safe rustix replacement is complete.

The daemon owns Owned/Discovered classification, stored LeafId comparison, live-resource exclusion, intent/branch_created journaling and crash-at-each-step recovery. The frozen remove_worktree API has no ownership record/stored LeafId: the caller must enforce those before entering it. Folder-replacement and crash recovery tests belong to M2S1-07a, not the library's registration test.

### S9 — action-gated reads and suppressed implicit programs

- G s9_automatic_safe_methods_run_no_program: filter clean/smudge, fsmonitor, textconv, external diff and standard applypatch/commit/merge/rebase/receive/index hook markers, reference-transaction included; discovery/worktrees/resolve/create/delete produce no marker.
- G s9_reads_add_no_ext_diff_no_textconv_and_no_optional_locks: actual argv/environment, literal pathspecs included.
- A reads_disable_external_diff_textconv_and_fsmonitor_markers: real status/diff with marker drivers, none run.

Runner suppresses hooks/fsmonitor except frozen hook-enabled verbs. Discovery performs no content scan/status/diff/fingerprint. No event loop, polling or automatic refresh exists here. Daemon startup, 100 agent events, interrupted-operation recovery and App gesture provenance require daemon/UI tests, not simulated library events.

### S13 — recording and verified process cleanup

- runner unit supervised_cancellation_deadline_and_record_order: running cancellation/deadline, pre-spawn expired deadline, intent/confirm/clear ordering.
- runner unit failed_confirm_terminates_and_clears_the_process: Record result and recorded pid gone.
- runner unit leader_exit_still_terminates_descendants_before_clear (Linux): leader exits first; its descendant is killed at once. Prompt reaping gives clear. Delayed zombie reaping gives Unknown/unverified rather than a false verified cleanup. The exact orphan is reaped in both cases.
- runner unit drains_keep_bounded_head_and_tail_while_consuming_every_byte: bounded head/tail drains consume all bytes.
- A stop_grace_allows_descendant_cleanup_before_group_kill: real commit hook delays after TERM to remove its lock, git removes index.lock, result is Cancelled cleaned true, recorder ends clear.
- G req6_deadline_and_cancel_leave_no_process: already-cancelled/expired context spawns nothing.
- E read_deadline_cancels_large_repository_work: real deadline on a 1 GB sparse input ends recorder clear.

Recovery kill_recorded, durable blocks, acknowledgements, resource-removal exclusions and block-count behavior are daemon/store responsibilities and require restart/socket tests. This crate reports unverified rather than persisting/acknowledging blocks. The daemon must budget shutdown grace and host group-drain time as well as useful git work in its outer command deadline.

### S14 — limits and deadlines

- Six validation units: literal_and_non_utf8_names_round_trip; malformed_encodings_are_invalid; escaping_and_git_metadata_paths_are_invalid; path_limit_is_in_decoded_bytes_and_never_truncates; commit_selection_and_message_limits_are_refused; context_limit_is_refused_without_truncation.
- G s14_file_diff_cut_by_serialized_size, s14_long_line_is_cut, s14_status_overflow, s14_diff_summary_omits_and_counts: serialized budgets, cut flags, counted omissions, MAX_DIFF_FILES and MAX_GIT_OUTPUT_BYTES.
- E long_output_path_is_omitted_and_counted, summary_serialized_budget_counts_escaped_paths, display_lines_obey_serialized_limits_with_control_characters: oversized output paths, worst-case JSON escaping and exact collection accounting.
- E over_limit_refs_remotes_paths_and_pr_bases_are_invalid, pr_limits_and_exact_argv_with_fake_gh: oversized semantic inputs never truncated; PR argv/output URL.
- A oversized_worktree_fields_are_preserved_for_daemon_omission_counts, conflict_paths_are_complete_for_daemon_omission_accounting: runtime-to-wire count preservation.
- Deadline/process coverage is under requirement 6/S13; the 1 GB row is E read_deadline_cancels_large_repository_work.

Daemon caps runtime worktrees/conflict paths before recording/sending and fills omitted_worktrees/omitted. Protocol-wide largest-message tests belong to M2S1-13a/13b; control floods/terminal/replay fairness belong to M2S1-07b. Here FileDiff and DiffSummary are checked by actual serialized bytes.

### S18 — external committed changes

G s18_since_base_lists_committed_work_of_external_worktree creates an external linked worktree, commits, chooses a base and asserts exactly the committed file. G s18_no_merge_base_is_precondition covers unrelated history. Base persistence/defaults/re-resolution and UI selection belong to daemon/UI. E linked_discovery_and_porcelain_keep_non_utf8_paths_losslessly checks linked discovery and newline/non-UTF-8 paths.

### Other coverage / §5

E commit_info_reports_local_identity_and_unborn_head covers author/head/branch/operation. E rename_binary_and_missing_newline covers rename ids, binary marking and no-newline markers. The crate uses §5's process/output/line/response constants directly. Performance harnesses/measurements belong to M2S1-14; no benchmark numbers are claimed. S1, S2, S8, S10–S12 and S15–S17 have no implementation in these owned paths.

## Decisions where implementation choices were left open

1. Private git group grace is five seconds, matching M1's inherited S13 shutdown grace; no public declaration/constant changed. Request TERM, wait with a deadline, then zero-grace terminate. The output gets up to five seconds to close once the group is gone (`OUTPUT_CLOSE_TIMEOUT`); if a detached process still holds it, the result is `Unknown`; an unverified group never clears its record.
2. Commit cleanup compares entries and persistent assume-unchanged/skip-worktree/intent-to-add flags, excluding transient stat cache. Fingerprint has the stronger byte-identical index guarantee. Hooks can change files/index; cleanup is measured rather than inferred from exit status.
3. Snapshots copy the current index, preserving mtime, before add -A: ignored-but-tracked and split-index behavior stay intact; untracked ignored files remain excluded. Rename selection uses the complete bounded snapshot name-status result; overflow refuses instead of guessing.
4. Runtime worktree/conflict lists retain items for daemon omission accounting, bounded by subprocess output rather than wire collection caps. File identity is lossless FileId; path labels use lossy UTF-8 for display. Non-UTF-8 branches are refused rather than silently renamed.
5. Default remote is the branch's configured remote, otherwise origin. Mirror config other than explicit false/no/off/0/empty is refused conservatively. Success with failed local tracking installation returns upstream_set false, without retrying the push.
6. gh must return a bounded HTTPS URL. Tests fake gh; no hosting service is contacted.
7. Dropping a running Rust future invokes the synchronous group-kill guard. Application cancellation uses CancelToken for recording callbacks and graceful cleanup. A dropped future may leave its durable row for recovery instead of clearing uncertain cleanup.

S7 check-to-use review (D-251): each component is opened relative to its held parent with NOFOLLOW and DIRECTORY, then checked by descriptor for root/user ownership and no group/world write. Missing directories are created with mode 0700 and reopened with the same flags; all descriptors stay alive through git's call. This prevents symlink substitution during each open and keeps checked directory objects alive. Git nevertheless resolves the absolute path by name again. Holding descriptors does not pin directory names or stop rename/replacement, chmod, or a symlink inserted after a check. The owner/mode policy excludes mutation by other unprivileged users under the checked permissions; same-user/root mutation can still redirect git between validation and use. There is no atomic binding of git's name lookup to these descriptors, nor a final inode comparison in this crate. Registration/discovery checks on removal are additional prechecks, not a closure of that race; stored LeafId checks and operation locks remain daemon duties.

## Remaining external gates

- **Actual git 2.39:** no alternate binary found under git2.39/git-2.39/git239; none downloaded. Run all 85 tests and clippy with that git's bin directory prepended to PATH and the commands above. Wrappers and fixture commands inherit PATH. The minimum-version test's name does not mean two binaries ran here.
- **macOS:** run fmt/clippy/full suite on 1.99.1 with current git and 2.39. The two Linux-only tests are cfg-excluded, leaving **83 applicable tests** in the round-1 sources. Verify CR-29 stop/wait/terminate, hook cancellation/lock removal, non-UTF-8/symlink diffs, no-follow owner/mode traversal, full worktree add/remove and both merge modes. No macOS result is claimed.
- **Owner-safe host:** run G s7_remove_worktree_validates_path_and_ancestors where all absolute ancestors are root/user owned and not writable by group/world, so its success branch executes. Sandbox refusal is not full add/remove success evidence.
- **Cross-task integration:** M2S1-07a verifies App authorization, one-use preview TTL/root locking, stored LeafId/ownership journal/recovery, runtime-list wire omission counters, MergeResidue/CleanupUnverified blocks and outer deadline budgeting. This is the frozen task split, not a replacement for missing library bodies.

No independent implementation item or ignored stub remains for another continuation. CR-32 is closed; the explicitly required external runs remain gates.
