//! M2 stage 1 test stubs (contract `docs/contracts/m2-stage1.md`): Daemon: git operations (S3-S6, S14).
//!
//! The orchestrator wrote these stubs; their bodies are M2S1-07a's, which
//! un-ignores each one as it implements it (contract §8).

/// S3: argv asserted absent.
#[test]
#[ignore = "M2S1-07a"]
fn s3_reused_expired_or_changed_preview_is_refused() {
    unimplemented!("M2S1-07a")
}

/// S3: `PreviewChanged`.
#[test]
#[ignore = "M2S1-07a"]
fn s3_commit_between_prepare_merge_and_merge() {
    unimplemented!("M2S1-07a")
}

/// S3: the second is refused.
#[test]
#[ignore = "M2S1-07a"]
fn s3_two_commits_with_the_same_expected_head() {
    unimplemented!("M2S1-07a")
}

/// S3.
#[test]
#[ignore = "M2S1-07a"]
fn s3_unborn_head() {
    unimplemented!("M2S1-07a")
}

/// S6.
#[test]
#[ignore = "M2S1-07a"]
fn s6_merge_residue_block_when_not_cleaned() {
    unimplemented!("M2S1-07a")
}

/// S14: outcomes through `GitOpUpdated`.
#[test]
#[ignore = "M2S1-07a"]
fn s14_long_writes_answer_at_once() {
    unimplemented!("M2S1-07a")
}

/// S14: a 1 GB repository gives `DeadlineExceeded`.
#[test]
#[ignore = "M2S1-07a"]
fn s14_get_diff_hits_the_deadline() {
    unimplemented!("M2S1-07a")
}

/// Requirement 5: socket tests for every command and error code.
#[test]
#[ignore = "M2S1-07a"]
fn every_command_and_error_code() {
    unimplemented!("M2S1-07a")
}
