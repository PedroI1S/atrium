//! M2 stage 1 test stubs (contract `docs/contracts/m2-stage1.md`): atrium-host peer: S16 (Linux and macOS).
//!
//! The orchestrator wrote these stubs; their bodies are M2S1-09's, which
//! un-ignores each one as it implements it (contract §8). On macOS they
//! are M2S1-18's, except the interim rule's (D-245).

/// S16.
#[test]
#[cfg_attr(not(target_os = "macos"), ignore = "M2S1-09")]
#[cfg_attr(target_os = "macos", ignore = "M2S1-18")]
fn s16_sibling_daemon_is_accepted() {
    unimplemented!("M2S1-09; on macOS, M2S1-18")
}

/// S16.
#[test]
#[cfg_attr(not(target_os = "macos"), ignore = "M2S1-09")]
#[cfg_attr(target_os = "macos", ignore = "M2S1-18")]
fn s16_older_stable_daemon_in_another_commit_folder_is_accepted() {
    unimplemented!("M2S1-09; on macOS, M2S1-18")
}

/// S16: a copy outside the root and `<stable root>/foo/atriumd`; nothing killed.
#[test]
#[cfg_attr(not(target_os = "macos"), ignore = "M2S1-09")]
#[cfg_attr(target_os = "macos", ignore = "M2S1-18")]
fn s16_copy_outside_root_and_wrong_shape_are_refused() {
    unimplemented!("M2S1-09; on macOS, M2S1-18")
}

/// S16.
#[test]
#[cfg_attr(not(target_os = "macos"), ignore = "M2S1-09")]
#[cfg_attr(target_os = "macos", ignore = "M2S1-18")]
fn s16_group_writable_root_is_refused() {
    unimplemented!("M2S1-09; on macOS, M2S1-18")
}

/// S16: group-writable, world-writable and foreign-owned `atriumd` in an otherwise valid tree.
#[test]
#[cfg_attr(not(target_os = "macos"), ignore = "M2S1-09")]
#[cfg_attr(target_os = "macos", ignore = "M2S1-18")]
fn s16_writable_or_foreign_executable_is_refused() {
    unimplemented!("M2S1-09; on macOS, M2S1-18")
}

/// S16: accepted on Linux (` (deleted)`), refused on macOS.
#[test]
#[cfg_attr(not(target_os = "macos"), ignore = "M2S1-09")]
#[cfg_attr(target_os = "macos", ignore = "M2S1-18")]
fn s16_rebuilt_dev_daemon() {
    unimplemented!("M2S1-09; on macOS, M2S1-18")
}

/// S16: pid reused between accept and inspection.
#[test]
#[cfg_attr(not(target_os = "macos"), ignore = "M2S1-09")]
#[cfg_attr(target_os = "macos", ignore = "M2S1-18")]
fn s16_peer_exiting_before_inspection_is_refused() {
    unimplemented!("M2S1-09; on macOS, M2S1-18")
}

/// S16 (macOS): steps 2 and 6 bracket the bare-pid inspections.
#[cfg(target_os = "macos")]
#[test]
#[ignore = "M2S1-18"]
fn s16_macos_pid_reuse_between_security_lookup_and_region_is_refused() {
    unimplemented!("M2S1-18")
}

/// S16 (macOS).
#[cfg(target_os = "macos")]
#[test]
#[ignore = "M2S1-18"]
fn s16_macos_missing_or_wrong_region_is_refused() {
    unimplemented!("M2S1-18")
}

/// S16: `pidfd_send_signal` after exit and pid reuse gives `ESRCH`; the reused process is untouched.
#[cfg(target_os = "linux")]
#[test]
#[ignore = "M2S1-09"]
fn s16_linux_signal_after_exit_is_esrch() {
    unimplemented!("M2S1-09")
}

/// S16, the interim rule: `Unsupported` and nothing else. Removed by M2S1-18.
#[cfg(target_os = "macos")]
#[test]
#[ignore = "M2S1-09"]
fn s16_interim_macos_check_is_unsupported() {
    unimplemented!("M2S1-09")
}
