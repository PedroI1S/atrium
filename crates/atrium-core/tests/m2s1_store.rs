//! M2 stage 1 test stubs (contract `docs/contracts/m2-stage1.md`): Store: migration 0002, `WorkspaceStore`, S12, S13, S15 and M2S1-05's requirements.
//!
//! The orchestrator wrote these stubs; their bodies are M2S1-05's, which
//! un-ignores each one as it implements it (contract §8).

/// Requirement 1: from an M1 database with data.
#[test]
#[ignore = "M2S1-05"]
fn req1_migration_0002_from_m1_database() {
    unimplemented!("M2S1-05")
}

/// Requirement 1.
#[test]
#[ignore = "M2S1-05"]
fn req1_migration_0002_rolls_back_on_failure() {
    unimplemented!("M2S1-05")
}

/// Requirement 3: run and terminal ends and `process_clear` work while read-only.
#[test]
#[ignore = "M2S1-05"]
fn req3_closing_writes_while_read_only() {
    unimplemented!("M2S1-05")
}

/// S12.
#[test]
#[ignore = "M2S1-05"]
fn s12_slow_early_failure_after_later_pass_sets_nothing() {
    unimplemented!("M2S1-05")
}

/// S12.
#[test]
#[ignore = "M2S1-05"]
fn s12_late_result_for_old_turn_sets_nothing() {
    unimplemented!("M2S1-05")
}

/// S12: Cancelled, Superseded, Interrupted, Error and incomplete runs.
#[test]
#[ignore = "M2S1-05"]
fn s12_non_verdicts_neither_set_nor_clear() {
    unimplemented!("M2S1-05")
}

/// S12: restart, pruning of the newer verdict, then a slow older failure: nothing set.
#[test]
#[ignore = "M2S1-05"]
fn s12_restart_and_pruning_keep_the_watermark() {
    unimplemented!("M2S1-05")
}

/// S12.
#[test]
#[ignore = "M2S1-05"]
fn s12_pruning_the_referenced_run_clears() {
    unimplemented!("M2S1-05")
}

/// S13: one transaction.
#[test]
#[ignore = "M2S1-05"]
fn s13_retire_unverified_adds_blocks_and_deletes_row() {
    unimplemented!("M2S1-05")
}

/// S13: queued or running run, running op or terminal, process row, block.
#[test]
#[ignore = "M2S1-05"]
fn s13_remove_root_refused_while_active_or_blocked() {
    unimplemented!("M2S1-05")
}

/// S13: deletes the history, archives the threads, returns log dirs.
#[test]
#[ignore = "M2S1-05"]
fn s13_remove_root_with_finished_history_only() {
    unimplemented!("M2S1-05")
}

/// S15: queued and running runs are never pruned; rows go before files.
#[test]
#[ignore = "M2S1-05"]
fn s15_only_finished_runs_are_pruned_rows_first() {
    unimplemented!("M2S1-05")
}

/// §3.6.
#[test]
#[ignore = "M2S1-05"]
fn git_ops_and_terminals_are_pruned_past_their_caps() {
    unimplemented!("M2S1-05")
}

/// §3.6.
#[test]
#[ignore = "M2S1-05"]
fn worktree_paths_are_unique() {
    unimplemented!("M2S1-05")
}
