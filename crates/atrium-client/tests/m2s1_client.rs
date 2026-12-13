//! M2 stage 1 test stubs (contract `docs/contracts/m2-stage1.md`): Client transport (the bridge's tests are `app/src-tauri/tests/m2s1_bridge.rs`).
//!
//! The orchestrator wrote these stubs; their bodies are M2S1-09's, which
//! un-ignores each one as it implements it (contract §8).

/// §3.4: binary stream frames, `StreamClosed` and `StreamInputDropped` are delivered per stream id.
#[test]
#[ignore = "M2S1-09"]
fn stream_frames_reach_the_subscriber_of_their_stream() {
    unimplemented!("M2S1-09")
}

/// §3.4: `SubscribeWorkspaces`'s snapshot, `WorkspacesSynced`, then updates.
#[test]
#[ignore = "M2S1-09"]
fn workspace_updates_are_delivered() {
    unimplemented!("M2S1-09")
}

/// S16: a `Welcome` or `Incompatible` whose `daemon_pid` differs from the verified peer drops the connection; no command is sent and nothing is signalled.
#[test]
#[cfg_attr(not(target_os = "macos"), ignore = "M2S1-09")]
#[cfg_attr(target_os = "macos", ignore = "M2S1-18")]
fn s16_fabricated_handshake_pid_is_dropped() {
    unimplemented!("M2S1-09; on macOS, M2S1-18")
}

/// S16: the lock file only corroborates; one naming another process never stands in for a failed check.
#[test]
#[cfg_attr(not(target_os = "macos"), ignore = "M2S1-09")]
#[cfg_attr(target_os = "macos", ignore = "M2S1-18")]
fn s16_lock_file_naming_another_process_doesnt_help() {
    unimplemented!("M2S1-09; on macOS, M2S1-18")
}

/// S16: on a failed check no command is sent and `Incompatible` isn't acted on.
#[test]
#[cfg_attr(not(target_os = "macos"), ignore = "M2S1-09")]
#[cfg_attr(target_os = "macos", ignore = "M2S1-18")]
fn s16_unverified_daemon_gets_no_command() {
    unimplemented!("M2S1-09; on macOS, M2S1-18")
}
