//! M2 stage 1 test stubs (contract `docs/contracts/m2-stage1.md`): Daemon: worktrees.
//!
//! The orchestrator wrote these stubs; their bodies are M2S1-07a's, which
//! un-ignores each one as it implements it (contract §8).

/// Requirement 2, S18.
#[test]
#[ignore = "M2S1-07a"]
fn req2_discovery_up_to_cap_with_default_base() {
    unimplemented!("M2S1-07a")
}

/// S7.
#[test]
#[ignore = "M2S1-07a"]
fn s7_create_and_remove_owned_worktree() {
    unimplemented!("M2S1-07a")
}

/// S7: a live session, terminal, run or operation there.
#[test]
#[ignore = "M2S1-07a"]
fn s7_removal_refused_while_live() {
    unimplemented!("M2S1-07a")
}

/// S7: a folder whose `LeafId` differs from the stored one isn't removed, and no git command runs on it.
#[test]
#[ignore = "M2S1-07a"]
fn s7_replaced_folder_is_refused_before_removal() {
    unimplemented!("M2S1-07a")
}

/// S9: daemon start, discovery, recovery and 100 agent tool events run no marker program.
#[test]
#[ignore = "M2S1-07a"]
fn s9_no_content_read_without_user_action() {
    unimplemented!("M2S1-07a")
}

/// S18.
#[test]
#[ignore = "M2S1-07a"]
fn s18_set_worktree_base() {
    unimplemented!("M2S1-07a")
}

/// S14: path, ref, `FileId`, message, title, check name, a 257 KiB config.
#[test]
#[ignore = "M2S1-07a"]
fn s14_oversized_inputs_are_refused_not_truncated() {
    unimplemented!("M2S1-07a")
}
