//! M2 stage 1 test stubs (contract `docs/contracts/m2-stage1.md`): atrium-checks: §3.7, S2, S8, S13, S15 and M2S1-03's requirements.
//!
//! The orchestrator wrote these stubs; their bodies are M2S1-03's, which
//! un-ignores each one as it implements it (contract §8).

/// Requirement 1: every `fixtures/valid/*.toml` parses to its `.json` (`notices`: one substring per notice, in order).
#[test]
#[ignore = "M2S1-03"]
fn fixtures_valid_parse_as_expected() {
    unimplemented!("M2S1-03")
}

/// Requirement 1: every `fixtures/invalid/*.toml` gives its `.json` errors (line, case-insensitive substring). `non_utf8.toml` fails `std::str::from_utf8`.
#[test]
#[ignore = "M2S1-03"]
fn fixtures_invalid_report_expected_errors() {
    unimplemented!("M2S1-03")
}

/// Requirement 2: `env` values reference only the four allowed variables; `PATH`, `HOME`, `SHELL`, `LD_*`, `DYLD_*`, `ATRIUM_*` keys are refused.
#[test]
#[ignore = "M2S1-03"]
fn req2_env_references_and_refused_keys() {
    unimplemented!("M2S1-03")
}

/// Requirement 3: the `RunSink` call order of §3.5.
#[test]
#[ignore = "M2S1-03"]
fn req3_run_sink_order() {
    unimplemented!("M2S1-03")
}

/// Requirement 3: cancel during `prepare`.
#[test]
#[ignore = "M2S1-03"]
fn req3_cancel_during_prepare() {
    unimplemented!("M2S1-03")
}

/// Requirement 3: `updated` failing mid-run stops the run's processes and starts nothing until `wake`.
#[test]
#[ignore = "M2S1-03"]
fn req3_store_failure_mid_run_stops_and_holds() {
    unimplemented!("M2S1-03")
}

/// Requirement 4: FIFO per workspace; a queued AfterTurn run is `Superseded` by a newer AfterTurn run of the same worktree.
#[test]
#[ignore = "M2S1-03"]
fn req4_fifo_and_after_turn_supersede() {
    unimplemented!("M2S1-03")
}

/// Requirement 4.
#[test]
#[ignore = "M2S1-03"]
fn req4_manual_runs_never_superseded() {
    unimplemented!("M2S1-03")
}

/// Requirement 5.
#[test]
#[ignore = "M2S1-03"]
fn req5_prepare_is_result_zero() {
    unimplemented!("M2S1-03")
}

/// Requirement 6: `/bin/sh -c`, stdin `/dev/null`, one output pipe, the daemon's environment without `ATRIUM_*`, plus the run variables and the config's `env`.
#[test]
#[ignore = "M2S1-03"]
fn req6_check_process_environment() {
    unimplemented!("M2S1-03")
}

/// Requirement 7: SIGTERM, then SIGKILL after `CHECK_KILL_GRACE`.
#[test]
#[ignore = "M2S1-03"]
fn req7_timeout_sigterm_then_sigkill() {
    unimplemented!("M2S1-03")
}

/// Requirement 8: `None` when either fingerprint failed.
#[test]
#[ignore = "M2S1-03"]
fn req8_changed_during_run_from_fingerprints() {
    unimplemented!("M2S1-03")
}

/// Requirement 10, S8, S15: logs, slot folders and markers stay apart.
#[test]
#[ignore = "M2S1-03"]
fn req10_two_runners_with_distinct_data_dirs() {
    unimplemented!("M2S1-03")
}

/// S2: a queued run executes its stored `RunConfig`, whatever the file says now.
#[test]
#[ignore = "M2S1-03"]
fn s2_run_executes_its_snapshot() {
    unimplemented!("M2S1-03")
}

/// S2: `Hold` keeps the run queued until `wake`; `Reject` finishes it `Error`.
#[test]
#[ignore = "M2S1-03"]
fn s2_hold_and_reject() {
    unimplemented!("M2S1-03")
}

/// S8.
#[test]
#[ignore = "M2S1-03"]
fn s8_marker_mismatch_is_rejected() {
    unimplemented!("M2S1-03")
}

/// S8.
#[test]
#[ignore = "M2S1-03"]
fn s8_symlinked_or_foreign_slot_is_rejected() {
    unimplemented!("M2S1-03")
}

/// S8: slots past `runner_slots` are no longer assigned and are kept on disk.
#[test]
#[ignore = "M2S1-03"]
fn s8_resize_while_running() {
    unimplemented!("M2S1-03")
}

/// S13: intent, spawn_group, confirm, terminate (natural exit included), clear.
#[test]
#[ignore = "M2S1-03"]
fn s13_check_processes_recorded_and_terminated() {
    unimplemented!("M2S1-03")
}

/// S15: the first 1 MiB and last 7 MiB, `dropped_bytes` counted.
#[test]
#[ignore = "M2S1-03"]
fn s15_head_and_tail_kept_with_dropped_bytes() {
    unimplemented!("M2S1-03")
}

/// S15.
#[test]
#[ignore = "M2S1-03"]
fn s15_log_files_0600_nofollow() {
    unimplemented!("M2S1-03")
}

/// S15: a failed write sets `log_error`; the check continues.
#[test]
#[ignore = "M2S1-03"]
fn s15_full_disk_sets_log_error() {
    unimplemented!("M2S1-03")
}
