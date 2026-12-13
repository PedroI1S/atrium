//! M2 stage 1 test stubs (contract `docs/contracts/m2-stage1.md`): Bridge, streams and upgrade (`app/src-tauri`).
//!
//! The orchestrator wrote these stubs; their bodies are M2S1-09's, which
//! un-ignores each one as it implements it (contract §8).

/// Requirement 1: output only to the window that attached; input accepted only from it.
#[test]
#[ignore = "M2S1-09"]
fn req1_stream_routed_to_the_attaching_window_only() {
    unimplemented!("M2S1-09")
}

/// Requirement 2.
#[test]
#[ignore = "M2S1-09"]
fn req2_terminal_survives_needs_resync() {
    unimplemented!("M2S1-09")
}

/// Requirement 3: stream bytes over the Tauri channel, not JSON.
#[test]
#[ignore = "M2S1-09"]
fn req3_binary_data_over_the_channel() {
    unimplemented!("M2S1-09")
}

/// Requirement 4: every new bridge command is in `lib.rs`'s handler list and the capability file.
#[test]
#[ignore = "M2S1-09"]
fn req4_commands_are_registered() {
    unimplemented!("M2S1-09")
}

/// §3.4.
#[test]
#[ignore = "M2S1-09"]
fn workspace_updates_reach_every_window() {
    unimplemented!("M2S1-09")
}

/// S16: an older protocol >= 3 daemon is replaced with `Hello { replace }` on a fresh verified connection; the app waits for the lock; no pid signal is sent.
#[test]
#[cfg_attr(not(target_os = "macos"), ignore = "M2S1-09")]
#[cfg_attr(target_os = "macos", ignore = "M2S1-18")]
fn s16_replace_through_upgrade_path() {
    unimplemented!("M2S1-09; on macOS, M2S1-18")
}

/// S16: Linux signals through the pidfd (`VerifiedDaemon::signal`); macOS sends nothing and names the daemon.
#[test]
#[cfg_attr(not(target_os = "macos"), ignore = "M2S1-09")]
#[cfg_attr(target_os = "macos", ignore = "M2S1-18")]
fn s16_protocol_2_daemon_replacement() {
    unimplemented!("M2S1-09; on macOS, M2S1-18")
}

/// S16: the window says "Atrium couldn't verify its daemon (<path>)".
#[test]
#[cfg_attr(not(target_os = "macos"), ignore = "M2S1-09")]
#[cfg_attr(target_os = "macos", ignore = "M2S1-18")]
fn s16_failed_check_names_the_path() {
    unimplemented!("M2S1-09; on macOS, M2S1-18")
}

/// S16, the interim rule: only `Unsupported` connects; any other error is refused. Removed by M2S1-18.
#[cfg(target_os = "macos")]
#[test]
#[ignore = "M2S1-09"]
fn s16_interim_macos_connects_without_a_check() {
    unimplemented!("M2S1-09")
}

/// S16, the interim rule: `Hello { replace }` is sent on a fresh connection. Removed by M2S1-18.
#[cfg(target_os = "macos")]
#[test]
#[ignore = "M2S1-09"]
fn s16_interim_macos_replaces_protocol_3_without_a_check() {
    unimplemented!("M2S1-09")
}

/// S16, the interim rule: no pid signal; the window names the daemon. Removed by M2S1-18.
#[cfg(target_os = "macos")]
#[test]
#[ignore = "M2S1-09"]
fn s16_interim_macos_sends_nothing_to_protocol_2() {
    unimplemented!("M2S1-09")
}

/// S16: the Security page's value is `daemon_check_active()`.
#[test]
#[ignore = "M2S1-09"]
fn s16_bridge_reports_whether_the_check_is_active() {
    unimplemented!("M2S1-09")
}
