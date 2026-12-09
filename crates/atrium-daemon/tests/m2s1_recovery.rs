//! M2 stage 1 test stubs (contract `docs/contracts/m2-stage1.md`): Daemon: recovery and blocks (S7, S13, S15).
//!
//! The orchestrator wrote these stubs; their bodies are M2S1-07a's, which
//! un-ignores each one as it implements it (contract §8).

/// S13.
#[test]
#[ignore = "M2S1-07a"]
fn s13_killed_between_intent_and_confirm() {
    unimplemented!("M2S1-07a")
}

/// S13.
#[test]
#[ignore = "M2S1-07a"]
fn s13_killed_during_check_commit_and_terminal() {
    unimplemented!("M2S1-07a")
}

/// S13.
#[test]
#[ignore = "M2S1-07a"]
fn s13_each_block_stops_exactly_its_resources() {
    unimplemented!("M2S1-07a")
}

/// S13.
#[test]
#[ignore = "M2S1-07a"]
fn s13_acknowledging_one_block_leaves_the_others() {
    unimplemented!("M2S1-07a")
}

/// S13.
#[test]
#[ignore = "M2S1-07a"]
fn s13_acknowledge_then_restart_doesnt_recreate() {
    unimplemented!("M2S1-07a")
}

/// S13.
#[test]
#[ignore = "M2S1-07a"]
fn s13_two_unverified_processes_give_two_root_blocks() {
    unimplemented!("M2S1-07a")
}

/// S13.
#[test]
#[ignore = "M2S1-07a"]
fn s13_blocks_past_stop_all_are_all_recorded() {
    unimplemented!("M2S1-07a")
}

/// S7: no foreign folder or branch touched.
#[test]
#[ignore = "M2S1-07a"]
fn s7_crash_at_each_create_and_remove_step() {
    unimplemented!("M2S1-07a")
}

/// S15: a crash after the run's rows are deleted and before its log folder is unlinked; the next start sweeps the orphan folder.
#[test]
#[ignore = "M2S1-07a"]
fn s15_crash_between_row_delete_and_unlink_is_swept() {
    unimplemented!("M2S1-07a")
}

/// Requirement 6: processes, operations, worktree intents, lock files, orphan logs, discovery.
#[test]
#[ignore = "M2S1-07a"]
fn req6_recovery_order() {
    unimplemented!("M2S1-07a")
}
