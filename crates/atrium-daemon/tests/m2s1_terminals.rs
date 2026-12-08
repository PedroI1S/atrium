//! M2 stage 1 test stubs (contract `docs/contracts/m2-stage1.md`): Daemon: terminals (S10).
//!
//! The orchestrator wrote these stubs; their bodies are M2S1-07b's, which
//! un-ignores each one as it implements it (contract §8).

/// S10.
#[test]
#[ignore = "M2S1-07b"]
fn s10_open_attach_resize_close() {
    unimplemented!("M2S1-07b")
}

/// S10.
#[test]
#[ignore = "M2S1-07b"]
fn s10_reattach_gets_fresh_screen_and_marker() {
    unimplemented!("M2S1-07b")
}

/// S10: `Lagged`.
#[test]
#[ignore = "M2S1-07b"]
fn s10_lagging_stream_is_closed() {
    unimplemented!("M2S1-07b")
}

/// S10: `StreamInputDropped`, coalesced.
#[test]
#[ignore = "M2S1-07b"]
fn s10_dropped_input_is_reported() {
    unimplemented!("M2S1-07b")
}

/// Requirement 3.
#[test]
#[ignore = "M2S1-07b"]
fn s10_reader_drained_while_detached() {
    unimplemented!("M2S1-07b")
}

/// S10.
#[test]
#[ignore = "M2S1-07b"]
fn s10_shell_environment_without_atrium_vars() {
    unimplemented!("M2S1-07b")
}

/// S10, S13.
#[test]
#[ignore = "M2S1-07b"]
fn s10_recovery_after_daemon_kill() {
    unimplemented!("M2S1-07b")
}
