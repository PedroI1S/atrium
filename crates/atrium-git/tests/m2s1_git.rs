//! M2 stage 1 test stubs (contract `docs/contracts/m2-stage1.md`): atrium-git: S4-S7, S9, S14, S18 and M2S1-02's requirements, under git 2.39 and the current git.
//!
//! The orchestrator wrote these stubs; their bodies are M2S1-02's, which
//! un-ignores each one as it implements it (contract §8).

/// S4: the exact argv (`-c push.pushOption=`, `--porcelain --no-follow-tags --recurse-submodules=no -- <url> <commit>:refs/heads/<branch>`).
#[test]
#[ignore = "M2S1-02"]
fn s4_push_argv_is_bounded() {
    unimplemented!("M2S1-02")
}

/// S4: a remote with two push URLs gives `Precondition`.
#[test]
#[ignore = "M2S1-02"]
fn s4_two_url_remote_is_refused() {
    unimplemented!("M2S1-02")
}

/// S4: one `pushInsteadOf` rewrite shows in the preview, and the commit lands in that file:// repository and no other.
#[test]
#[ignore = "M2S1-02"]
fn s4_push_insteadof_rewrite_is_previewed_and_contacted() {
    unimplemented!("M2S1-02")
}

/// S4: `a:` -> `b:` -> `c:` (the expanded URL isn't a fixed point) is refused.
#[test]
#[ignore = "M2S1-02"]
fn s4_chained_rewrite_is_refused() {
    unimplemented!("M2S1-02")
}

/// S4: `remote.<r>.pushurl` is the URL pushed to.
#[test]
#[ignore = "M2S1-02"]
fn s4_explicit_pushurl_is_used() {
    unimplemented!("M2S1-02")
}

/// S4: `-oProxyCommand=...`, control characters, `ext::` and `fd::` URLs are refused.
#[test]
#[ignore = "M2S1-02"]
fn s4_option_shaped_and_ext_urls_are_refused() {
    unimplemented!("M2S1-02")
}

/// S4: after a confirmed push, `branch.<b>.remote`/`merge` and the remote-tracking ref are set; `upstream_set` true.
#[test]
#[ignore = "M2S1-02"]
fn s4_new_branch_gets_its_upstream() {
    unimplemented!("M2S1-02")
}

/// S4: a pre-push hook rejection gives `Failed` and no upstream.
#[test]
#[ignore = "M2S1-02"]
fn s4_hook_rejected_push_fails_without_upstream() {
    unimplemented!("M2S1-02")
}

/// S5: an excluded pre-staged file stays staged and uncommitted.
#[test]
#[ignore = "M2S1-02"]
fn s5_excluded_prestaged_file_stays_staged() {
    unimplemented!("M2S1-02")
}

/// S5: unselected staged deletions and renames aren't committed.
#[test]
#[ignore = "M2S1-02"]
fn s5_staged_deletion_and_rename_are_excluded() {
    unimplemented!("M2S1-02")
}

/// S5: a selected partially staged file commits its working-tree content.
#[test]
#[ignore = "M2S1-02"]
fn s5_partially_staged_selected_file_commits_worktree_content() {
    unimplemented!("M2S1-02")
}

/// S5: files named `-n`, `*`, `:(glob)x` and a non-UTF-8 name commit exactly.
#[test]
#[ignore = "M2S1-02"]
fn s5_pathspec_shaped_and_non_utf8_names() {
    unimplemented!("M2S1-02")
}

/// S5: a directory or gitlink `FileId` is refused.
#[test]
#[ignore = "M2S1-02"]
fn s5_directory_and_gitlink_ids_are_refused() {
    unimplemented!("M2S1-02")
}

/// S5: a failing pre-commit hook: intent-to-add entries removed, `cleaned` true only if HEAD and the index are as before.
#[test]
#[ignore = "M2S1-02"]
fn s5_hook_failure_reports_cleaned() {
    unimplemented!("M2S1-02")
}

/// S5: a cancel during a hook reports `cleaned` correctly.
#[test]
#[ignore = "M2S1-02"]
fn s5_cancel_during_hook_reports_cleaned() {
    unimplemented!("M2S1-02")
}

/// S6: a conflict aborts the merge; `cleaned` true.
#[test]
#[ignore = "M2S1-02"]
fn s6_conflict_aborts_and_is_cleaned() {
    unimplemented!("M2S1-02")
}

/// S6: a forced abort failure gives `cleaned` false.
#[test]
#[ignore = "M2S1-02"]
fn s6_abort_failure_is_not_cleaned() {
    unimplemented!("M2S1-02")
}

/// S6: an untracked (not ignored) file in the main checkout is a blocker.
#[test]
#[ignore = "M2S1-02"]
fn s6_untracked_file_blocks_merge() {
    unimplemented!("M2S1-02")
}

/// S6: a moved `branch` or `into` tip is refused.
#[test]
#[ignore = "M2S1-02"]
fn s6_moved_tip_is_refused() {
    unimplemented!("M2S1-02")
}

/// S7: symlink, `..`, other-owner and group-writable ancestors are refused.
#[test]
#[ignore = "M2S1-02"]
fn s7_unsafe_ancestors_are_refused() {
    unimplemented!("M2S1-02")
}

/// S7: `remove_worktree` refuses a path that isn't a registered linked worktree of the repository, or has an unsafe ancestor. (The stored-`LeafId` comparison is the daemon's: `m2s1_worktrees.rs`.)
#[test]
#[ignore = "M2S1-02"]
fn s7_remove_worktree_validates_path_and_ancestors() {
    unimplemented!("M2S1-02")
}

/// S7: `create_branch` never reuses an existing branch.
#[test]
#[ignore = "M2S1-02"]
fn s7_create_branch_fails_if_it_exists() {
    unimplemented!("M2S1-02")
}

/// S7: `delete_branch` refuses when the tip isn't `expected_tip`.
#[test]
#[ignore = "M2S1-02"]
fn s7_delete_branch_is_bound_to_tip() {
    unimplemented!("M2S1-02")
}

/// S7: no method runs `git worktree prune`.
#[test]
#[ignore = "M2S1-02"]
fn s7_never_prunes() {
    unimplemented!("M2S1-02")
}

/// S9: marker programs as filter, fsmonitor, textconv, external diff and every hook (`reference-transaction` included): `discover`, `worktrees`, `resolve`, `create_branch`, `delete_branch` run none.
#[test]
#[ignore = "M2S1-02"]
fn s9_automatic_safe_methods_run_no_program() {
    unimplemented!("M2S1-02")
}

/// S9: read flags.
#[test]
#[ignore = "M2S1-02"]
fn s9_reads_add_no_ext_diff_no_textconv_and_no_optional_locks() {
    unimplemented!("M2S1-02")
}

/// S14: `FileDiff` stops before `MAX_FILE_DIFF_RESPONSE_BYTES` serialized, with `truncated` and `truncated_lines`.
#[test]
#[ignore = "M2S1-02"]
fn s14_file_diff_cut_by_serialized_size() {
    unimplemented!("M2S1-02")
}

/// S14: a line over `MAX_DIFF_LINE_BYTES` is cut with `cut: true`.
#[test]
#[ignore = "M2S1-02"]
fn s14_long_line_is_cut() {
    unimplemented!("M2S1-02")
}

/// S14: status output over `MAX_GIT_OUTPUT_BYTES` gives `overflow: true`.
#[test]
#[ignore = "M2S1-02"]
fn s14_status_overflow() {
    unimplemented!("M2S1-02")
}

/// S14: `DiffSummary` past `MAX_DIFF_FILES` or `MAX_DIFF_SUMMARY_BYTES`, or with a path over `MAX_PATH_BYTES`, counts `omitted_files`.
#[test]
#[ignore = "M2S1-02"]
fn s14_diff_summary_omits_and_counts() {
    unimplemented!("M2S1-02")
}

/// S18: an external worker's worktree commits; `SinceBase` against `dev` lists exactly the committed files.
#[test]
#[ignore = "M2S1-02"]
fn s18_since_base_lists_committed_work_of_external_worktree() {
    unimplemented!("M2S1-02")
}

/// S18: a base with no merge-base gives `Precondition`.
#[test]
#[ignore = "M2S1-02"]
fn s18_no_merge_base_is_precondition() {
    unimplemented!("M2S1-02")
}

/// Requirement 1: the suite passes under git 2.39 and the current git; older git is `VersionTooOld`.
#[test]
#[ignore = "M2S1-02"]
fn req1_git_2_39_and_current() {
    unimplemented!("M2S1-02")
}

/// Requirement 2: `GIT_LITERAL_PATHSPECS=1` and the `FileId` checks on every client path.
#[test]
#[ignore = "M2S1-02"]
fn req2_literal_pathspecs_for_client_paths() {
    unimplemented!("M2S1-02")
}

/// Requirement 3: `Uncommitted` against HEAD, or the empty tree when HEAD is unborn.
#[test]
#[ignore = "M2S1-02"]
fn req3_uncommitted_against_head_or_empty_tree() {
    unimplemented!("M2S1-02")
}

/// Requirement 3: symlinks show their target text.
#[test]
#[ignore = "M2S1-02"]
fn req3_symlinks_show_target_text() {
    unimplemented!("M2S1-02")
}

/// Requirement 3: `Full` context is capped by `MAX_FILE_DIFF_BYTES` with `truncated`.
#[test]
#[ignore = "M2S1-02"]
fn req3_full_context_is_capped() {
    unimplemented!("M2S1-02")
}

/// Requirement 4.
#[test]
#[ignore = "M2S1-02"]
fn req4_conflicted_files_listed_without_hunks() {
    unimplemented!("M2S1-02")
}

/// Requirement 5.
#[test]
#[ignore = "M2S1-02"]
fn req5_tree_fingerprint_leaves_index_untouched() {
    unimplemented!("M2S1-02")
}

/// Requirement 6, S13: every deadline and cancel token honoured; no process left; every process recorded.
#[test]
#[ignore = "M2S1-02"]
fn req6_deadline_and_cancel_leave_no_process() {
    unimplemented!("M2S1-02")
}
