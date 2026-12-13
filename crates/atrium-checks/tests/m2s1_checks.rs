//! M2 stage 1 test stubs (contract `docs/contracts/m2-stage1.md`): atrium-checks: §3.7, S2, S8, S13, S15 and M2S1-03's requirements.
//!
//! The orchestrator wrote these stubs; their bodies are M2S1-03's, which
//! un-ignores each one as it implements it (contract §8).

/// Requirement 1: every `fixtures/valid/*.toml` parses to its `.json` (`notices`: one substring per notice, in order).
#[test]
fn fixtures_valid_parse_as_expected() {
    for entry in std::fs::read_dir("tests/fixtures/valid").unwrap() {
        let path = entry.unwrap().path();
        if path.extension().is_none_or(|e| e != "toml") {
            continue;
        }
        let parsed = atrium_checks::parse(&std::fs::read_to_string(&path).unwrap()).unwrap();
        let actual = serde_json::json!({"checks": parsed.checks, "run_after": parsed.run_after,
            "fail_fast": parsed.fail_fast, "prepare": parsed.prepare, "env": parsed.env,
            "worktree": {"dir": parsed.worktree.dir, "branch_prefix": parsed.worktree.branch_prefix, "base": parsed.worktree.base},
            "merge": parsed.merge, "notices": parsed.notices});
        let expected: serde_json::Value =
            serde_json::from_slice(&std::fs::read(path.with_extension("json")).unwrap()).unwrap();
        assert_eq!(actual, expected, "{}", path.display());
    }
}

/// Requirement 1: every `fixtures/invalid/*.toml` gives its `.json` errors (line, case-insensitive substring). `non_utf8.toml` fails `std::str::from_utf8`.
#[test]
fn fixtures_invalid_report_expected_errors() {
    for entry in std::fs::read_dir("tests/fixtures/invalid").unwrap() {
        let path = entry.unwrap().path();
        if path.extension().is_none_or(|e| e != "toml") {
            continue;
        }
        let bytes = std::fs::read(&path).unwrap();
        if path.file_stem().unwrap() == "non_utf8" {
            assert!(std::str::from_utf8(&bytes).is_err());
            continue;
        }
        let errors = atrium_checks::parse(std::str::from_utf8(&bytes).unwrap()).unwrap_err();
        let expected: serde_json::Value =
            serde_json::from_slice(&std::fs::read(path.with_extension("json")).unwrap()).unwrap();
        for wanted in expected["errors"].as_array().unwrap() {
            assert!(
                errors
                    .iter()
                    .any(|e| serde_json::json!(e.line) == wanted["line"]
                        && e.message
                            .to_lowercase()
                            .contains(&wanted["contains"].as_str().unwrap().to_lowercase())),
                "{}: {:?}",
                path.display(),
                errors
            );
        }
    }
}

/// Requirement 2: `env` values reference only the four allowed variables; `PATH`, `HOME`, `SHELL`, `LD_*`, `DYLD_*`, `ATRIUM_*` keys are refused.
#[test]
fn req2_env_references_and_refused_keys() {
    for key in [
        "PATH",
        "HOME",
        "SHELL",
        "LD_PRELOAD",
        "DYLD_FOO",
        "ATRIUM_FOO",
    ] {
        assert!(atrium_checks::parse(&format!("[checks.env]\n{key} = 'x'\n")).is_err());
    }
    for value in ["${SECRET}", "$SECRET", "${HOME", "$(id)", "${HOME:-x}"] {
        assert!(
            atrium_checks::parse(&format!("[checks.env]\nOK = '{value}'\n")).is_err(),
            "{value}"
        );
    }
    assert!(
        atrium_checks::parse(
            "[checks.env]\nOK = '${HOME}/${ATRIUM_ROOT}/${ATRIUM_WORKTREE}/${ATRIUM_SHARED_DIR}'"
        )
        .is_ok()
    );
}

#[test]
fn parser_defaults_and_strict_tables() {
    let defaults = atrium_checks::parse("").unwrap();
    assert!(defaults.checks.is_empty());
    assert_eq!(defaults.worktree.branch_prefix, "atrium/");
    for input in [
        "checks = 1",
        "[checks]\npolicy = 'x'",
        "[checks]\nenv = 'x'",
        "[checks]\ntest = { command = 'true' }",
        "[checks]\ntest = { command = 1, timeout = '1s' }",
        "[checks]\ntest = { command = 'true', timeout = '+1s' }",
        "[checks]\ntest = { command = 'true', timeout = '9999999999999999h' }",
        "[checks.policy]\nrun_after = 'always'",
        "[merge]\nmode = 'squash'",
        "[worktree]\ndir = '../foreign'",
        "unknown = 1",
    ] {
        assert!(atrium_checks::parse(input).is_err(), "{input}");
    }
}

#[test]
fn parser_bounds_errors_and_environment() {
    let input = (0..100)
        .map(|n| format!("unknown{n} = 1\n"))
        .collect::<String>();
    let errors = atrium_checks::parse(&input).unwrap_err();
    assert_eq!(errors.len(), atrium_protocol::limits::MAX_CONFIG_ERRORS);
    let input = format!("[checks.env]\n{} = '${{SECRET}}'", "é".repeat(500));
    let errors = atrium_checks::parse(&input).unwrap_err();
    assert!(
        errors
            .iter()
            .all(|e| e.message.len() <= atrium_protocol::limits::MAX_CONFIG_ERROR_BYTES)
    );
    let env = (0..33)
        .map(|n| format!("KEY{n} = 'x'\n"))
        .collect::<String>();
    assert!(atrium_checks::parse(&format!("[checks.env]\n{env}")).is_err());
    assert!(atrium_checks::parse(&format!("[checks.env]\nOK = '{}'", "x".repeat(4097))).is_err());
}

#[test]
fn snapshot_and_sha256_are_exact() {
    let parsed = atrium_checks::parse("[checks]\nz = 'true'\na = 'false'\n[checks.prepare]\ncommand = 'true'\ntimeout = '2s'\n[checks.env]\nOK = '${HOME}'\n[checks.policy]\nfail_fast = true").unwrap();
    assert_eq!(
        atrium_checks::sha256_hex(b"abc"),
        "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
    );
    let snapshot = atrium_checks::run_config(&parsed, "frozen");
    assert_eq!(snapshot.sha256, "frozen");
    assert_eq!(snapshot.checks, parsed.checks);
    assert_eq!(snapshot.prepare, parsed.prepare);
    assert_eq!(snapshot.env, parsed.env);
    assert!(snapshot.fail_fast);
}

#[test]
fn parser_bounds_worktree_fields_and_notices() {
    for (key, value) in [
        ("dir", format!("/{}", "x".repeat(1024))),
        ("base", "x".repeat(256)),
        ("branch_prefix", "x".repeat(256)),
    ] {
        assert!(atrium_checks::parse(&format!("[worktree]\n{key} = '{value}'")).is_err());
    }
    let input = format!("['{}']\n", "é".repeat(3000));
    let parsed = atrium_checks::parse(&input).unwrap();
    assert!(parsed.notices[0].len() <= atrium_protocol::limits::MAX_TEXT_BYTES);
    assert!(parsed.notices[0].ends_with('…'));
    let input = (0..30)
        .map(|n| format!("[future{n}]\n"))
        .collect::<String>();
    assert_eq!(
        atrium_checks::parse(&input).unwrap().notices.len(),
        atrium_protocol::limits::MAX_NOTICES
    );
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
