//! M2 stage 1 test stubs (contract `docs/contracts/m2-stage1.md`): atrium-host pty: S10, S13 and M2S1-04's requirements, on Linux and macOS.
//!
//! The orchestrator wrote these stubs; their bodies are M2S1-04's, which
//! un-ignores each one as it implements it (contract §8).

/// S10: foreground, background and stopped jobs and a pipeline are all killed on close.
#[test]
#[ignore = "M2S1-04"]
fn s10_close_kills_jobs_and_pipeline() {
    unimplemented!("M2S1-04")
}

/// S10: after the shell exits on its own, remaining session members are killed; `Verified` only once empty.
#[test]
#[ignore = "M2S1-04"]
fn s10_natural_exit_kills_remaining_jobs() {
    unimplemented!("M2S1-04")
}

/// S10, S13: recovery with `kill_recorded_session`.
#[test]
#[ignore = "M2S1-04"]
fn s10_kill_recorded_session_after_daemon_kill() {
    unimplemented!("M2S1-04")
}

/// S10.
#[test]
#[ignore = "M2S1-04"]
fn s10_non_reading_shell_doesnt_block_output() {
    unimplemented!("M2S1-04")
}

/// S10.
#[test]
#[ignore = "M2S1-04"]
fn s10_resize() {
    unimplemented!("M2S1-04")
}

/// Requirement 2.
#[test]
#[ignore = "M2S1-04"]
fn req2_no_fd_above_2_leaks_into_the_shell() {
    unimplemented!("M2S1-04")
}
