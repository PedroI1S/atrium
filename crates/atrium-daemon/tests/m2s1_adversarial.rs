//! M2 stage 1 test stubs (contract `docs/contracts/m2-stage1.md`): Hostile versions of every §4 Test the daemon serves.
//!
//! The orchestrator wrote these stubs; their bodies are M2S1-13b's, which
//! un-ignores each one as it implements it (contract §8).

/// S2.
#[test]
#[ignore = "M2S1-13b"]
fn hostile_s2_config_and_trust() {
    unimplemented!("M2S1-13b")
}

/// S3.
#[test]
#[ignore = "M2S1-13b"]
fn hostile_s3_previews() {
    unimplemented!("M2S1-13b")
}

/// S4.
#[test]
#[ignore = "M2S1-13b"]
fn hostile_s4_push_destinations() {
    unimplemented!("M2S1-13b")
}

/// S5.
#[test]
#[ignore = "M2S1-13b"]
fn hostile_s5_commit_selection() {
    unimplemented!("M2S1-13b")
}

/// S6.
#[test]
#[ignore = "M2S1-13b"]
fn hostile_s6_merge() {
    unimplemented!("M2S1-13b")
}

/// S7.
#[test]
#[ignore = "M2S1-13b"]
fn hostile_s7_worktree_paths() {
    unimplemented!("M2S1-13b")
}

/// S8.
#[test]
#[ignore = "M2S1-13b"]
fn hostile_s8_slots() {
    unimplemented!("M2S1-13b")
}

/// S9.
#[test]
#[ignore = "M2S1-13b"]
fn hostile_s9_marker_programs() {
    unimplemented!("M2S1-13b")
}

/// S10.
#[test]
#[ignore = "M2S1-13b"]
fn hostile_s10_terminals() {
    unimplemented!("M2S1-13b")
}

/// S12.
#[test]
#[ignore = "M2S1-13b"]
fn hostile_s12_inbox_ordering() {
    unimplemented!("M2S1-13b")
}

/// S13.
#[test]
#[ignore = "M2S1-13b"]
fn hostile_s13_cleanup_and_blocks() {
    unimplemented!("M2S1-13b")
}

/// S14.
#[test]
#[ignore = "M2S1-13b"]
fn hostile_s14_sizes_and_deadlines() {
    unimplemented!("M2S1-13b")
}

/// S15.
#[test]
#[ignore = "M2S1-13b"]
fn hostile_s15_logs() {
    unimplemented!("M2S1-13b")
}

/// S16. On macOS the hostile rows are M2S1-18's
/// (`atrium-host/tests/m2s1_daemon_peer_hostile_macos.rs`).
#[cfg(not(target_os = "macos"))]
#[test]
#[ignore = "M2S1-13b"]
fn hostile_s16_daemon_identity() {
    unimplemented!("M2S1-13b")
}

/// S18: a base ref that names a tag, a remote ref, an option-shaped or over-long name, or a commit unrelated to HEAD.
#[test]
#[ignore = "M2S1-13b"]
fn hostile_s18_bases() {
    unimplemented!("M2S1-13b")
}
