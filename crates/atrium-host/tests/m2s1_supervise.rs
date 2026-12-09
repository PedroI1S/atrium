//! M2 stage 1 test stubs (contract `docs/contracts/m2-stage1.md`): atrium-host supervise (M2 items): S13.
//!
//! The orchestrator wrote these stubs; their bodies are M2S1-04's, which
//! un-ignores each one as it implements it (contract §8).

/// S13: a leader that exits while children remain: `terminate` kills the group before reaping.
#[test]
#[ignore = "M2S1-04"]
fn s13_leader_exiting_with_children_is_terminated() {
    unimplemented!("M2S1-04")
}

/// `CancelToken`: `cancel` is seen by every clone; `cancelled` completes.
#[test]
#[ignore = "M2S1-04"]
fn cancel_token_is_shared_by_clones() {
    unimplemented!("M2S1-04")
}
