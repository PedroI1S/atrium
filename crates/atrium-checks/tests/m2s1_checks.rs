//! M2 stage 1 test stubs (contract `docs/contracts/m2-stage1.md`): atrium-checks: §3.7, S2, S8, S13, S15 and M2S1-03's requirements.
//!
//! The orchestrator wrote these stubs; their bodies are M2S1-03's, which
//! un-ignores each one as it implements it (contract §8).

include!("support/limits.rs");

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
fn parser_rejects_invalid_process_strings() {
    for input in [
        "[checks.env]\n\"PATH=/evil\" = 'x'",
        "[checks.env]\n\"HOME=/evil\" = 'x'",
        "[checks.env]\n\"\" = 'x'",
        "[checks.env]\n\"A\\u0000B\" = 'x'",
        "[checks.env]\nOK = \"a\\u0000b\"",
        "[checks]\ntest = \"a\\u0000b\"",
    ] {
        assert!(atrium_checks::parse(input).is_err(), "{input}");
    }
}

#[test]
fn parser_error_lines_follow_toml_spans() {
    for (input, line) in [
        ("[checks]\nbase = 'true'\n\n[worktree]\nbase = 5", 5),
        ("[checks]\ntest = 'true'\n[checks.env]\ntest = '${BAD}'", 4),
        ("[checks.prepare]\ncommand = 'true'\ntimeout = 'bad'", 3),
        ("[checks.test]\ncommand = 5\ntimeout = '1s'", 2),
        (
            "[checks.test]\ncommand = 'true'\ntimeout = '1s'\nextra = 1",
            4,
        ),
    ] {
        let errors = atrium_checks::parse(input).unwrap_err();
        assert_eq!(errors[0].line, Some(line), "{input}: {errors:?}");
    }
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
fn req3_run_sink_order() {
    scenario("order");
}

/// Requirement 3: cancel during `prepare`.
#[test]
fn req3_cancel_during_prepare() {
    scenario("cancel");
}

/// Requirement 3: `updated` failing mid-run stops the run's processes and starts nothing until `wake`.
#[test]
fn req3_store_failure_mid_run_stops_and_holds() {
    scenario("store");
}

/// Requirement 4: FIFO per workspace; a queued AfterTurn run is `Superseded` by a newer AfterTurn run of the same worktree.
#[test]
fn req4_fifo_and_after_turn_supersede() {
    scenario("supersede");
}

/// Requirement 4.
#[test]
fn req4_manual_runs_never_superseded() {
    scenario("manual");
}

/// Requirement 5.
#[test]
fn req5_prepare_is_result_zero() {
    scenario("prepare");
}

/// Requirement 6: `/bin/sh -c`, stdin `/dev/null`, one output pipe, the daemon's environment without `ATRIUM_*`, plus the run variables and the config's `env`.
#[test]
fn req6_check_process_environment() {
    scenario("environment");
}

/// Requirement 7: SIGTERM, then SIGKILL after `CHECK_KILL_GRACE`.
#[test]
fn req7_timeout_sigterm_then_sigkill() {
    scenario("timeout");
}

#[tokio::test]
async fn timeout_allows_descendant_cleanup_after_shell_exit() {
    descendant_stop(false, false).await;
}

#[tokio::test]
async fn cancel_allows_descendant_cleanup_after_shell_exit() {
    descendant_stop(true, false).await;
}

#[tokio::test]
async fn timeout_gives_sigterm_ignoring_descendant_full_grace() {
    descendant_stop(false, true).await;
}

#[tokio::test]
async fn cancel_gives_sigterm_ignoring_descendant_full_grace() {
    descendant_stop(true, true).await;
}

/// How long a test tries again where a slow machine can use up a time that the
/// product, or the test's own check, gives a process.
const TRYING: Duration = Duration::from_secs(60);

/// A check's timeout for the next try, in seconds: long enough that a slow
/// machine starts the check's shell in that time, and short enough that the
/// whole run fits into `EVENT_WAIT`.
fn longer(timeout_s: u32) -> u32 {
    (timeout_s * 2).min(12)
}

async fn descendant_stop(cancel: bool, ignore_term: bool) {
    let trying = tokio::time::Instant::now();
    let mut timeout_s = 3;
    while let Err(slow) = descendant_stopped(cancel, ignore_term, timeout_s).await {
        assert!(trying.elapsed() < TRYING, "{slow}");
        timeout_s = longer(timeout_s);
    }
}

/// One try. `Err` says what a slow machine had no time for.
async fn descendant_stopped(cancel: bool, ignore_term: bool, timeout_s: u32) -> Result<(), String> {
    let h = Harness::new();
    let trap = if ignore_term {
        "trap '' TERM"
    } else {
        // More than a pipe buffer proves output is drained during the grace.
        "trap 'sleep 0.5; head -c 131072 /dev/zero; printf done > cleaned; printf cleanup-last; exit 0' TERM"
    };
    std::fs::write(
        h.temp.0.join("descendant.sh"),
        format!("printf '%s' $$ > descendant.pid\n{trap}\nprintf ready > ready\nwhile :; do sleep 0.1; done\n"),
    )
    .unwrap();
    let mut req = h.req(1, "trap 'exit 0' TERM; /bin/sh descendant.sh & wait");
    // A cancel comes when the test says so: only the other runs need a timeout.
    let timeout = Duration::from_secs(timeout_s.into());
    if !cancel {
        req.config.checks[0].timeout_s = timeout_s;
    }
    let id = req.run_id.clone();
    let started = tokio::time::Instant::now();
    h.runner.enqueue(req).unwrap();
    let ready = || h.temp.0.join("ready").exists();
    wait_until(|| ready() || (!cancel && started.elapsed() >= timeout)).await;
    // The check's own time began later than `started`, so a descendant that is
    // ready by now was ready for the signal.
    let in_time = cancel || (ready() && started.elapsed() < timeout);
    let stopped = tokio::time::Instant::now();
    if cancel {
        assert!(h.runner.cancel(&id));
    }
    let row = h.done(1).await;
    assert_eq!(
        row.results[0].status,
        if cancel {
            CheckStatus::Cancelled
        } else {
            CheckStatus::TimedOut
        }
    );
    tokio::time::timeout(EVENT_WAIT, h.runner.shutdown(Duration::ZERO))
        .await
        .expect("shutdown must finish");
    if !in_time {
        return Err(format!("the descendant wasn't ready within {timeout:?}"));
    }
    let pid = std::fs::read_to_string(h.temp.0.join("descendant.pid")).unwrap();
    assert!(!h.still_runs(&pid), "the descendant is still there");
    // At least the time from the signal to the end, never less.
    let grace = if cancel {
        h.recorder.ended().duration_since(stopped)
    } else {
        h.recorder
            .grace_after(timeout)
            .ok_or("the check's start took too long to tell its grace")?
    };
    if ignore_term {
        assert!(
            grace >= CHECK_KILL_GRACE,
            "descendant killed after {grace:?}"
        );
        return Ok(());
    }
    let cleaned = std::fs::read(h.temp.0.join("cleaned")).is_ok_and(|text| text == b"done");
    let log = std::fs::read(h.config.data_dir.join("checks/run_0000000000000001/0.log")).unwrap();
    let kept =
        log.ends_with(b"cleanup-last") && h.sink.output.lock().unwrap().ends_with(b"cleanup-last");
    if cleaned && kept {
        return Ok(());
    }
    // A descendant that had its whole grace, and was too slow for it, shows
    // nothing. Nor does an output whose last part came too late: the runner
    // reads for 100 ms once the group has gone.
    assert!(
        cleaned || grace >= CHECK_KILL_GRACE,
        "descendant killed after {grace:?}, before it had cleaned up"
    );
    Err(format!(
        "in {grace:?} the descendant had cleaned up: {cleaned}, its last output was kept: {kept}"
    ))
}

/// Requirement 8: `None` when either fingerprint failed.
#[test]
fn req8_changed_during_run_from_fingerprints() {
    scenario("fingerprint");
}

/// Requirement 10, S8, S15: logs, slot folders and markers stay apart.
#[test]
fn req10_two_runners_with_distinct_data_dirs() {
    scenario("two");
}

/// S2: a queued run executes its stored `RunConfig`, whatever the file says now.
#[test]
fn s2_run_executes_its_snapshot() {
    scenario("snapshot");
}

/// S2: `Hold` keeps the run queued until `wake`; `Reject` finishes it `Error`.
#[test]
fn s2_hold_and_reject() {
    scenario("gate");
}

/// S8.
#[test]
fn s8_marker_mismatch_is_rejected() {
    scenario("marker");
}

/// S8.
#[test]
fn s8_symlinked_or_foreign_slot_is_rejected() {
    scenario("symlink");
}

/// S8: slots past `runner_slots` are no longer assigned and are kept on disk.
#[test]
fn s8_resize_while_running() {
    scenario("resize");
}

/// S13: intent, spawn_recorded, confirm, terminate (natural exit included), clear.
#[test]
fn s13_check_processes_recorded_and_terminated() {
    scenario("recorder");
}

/// S15: the first 1 MiB and last 7 MiB, `dropped_bytes` counted.
#[test]
fn s15_head_and_tail_kept_with_dropped_bytes() {
    scenario("headtail");
}

/// S15.
#[test]
fn s15_log_files_0600_nofollow() {
    scenario("logmode");
}

/// S15: a failed write sets `log_error`; the check continues.
#[test]
fn s15_full_disk_sets_log_error() {
    scenario("disk");
}

use atrium_checks::{RunRequest, RunSink, Runner, RunnerConfig, StartDecision};
use atrium_host::{BoxFuture, supervise::*};
use atrium_protocol::limits::CHECK_KILL_GRACE;
use atrium_protocol::{checks::*, thread::*, workspace::*};
use std::{
    collections::VecDeque,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::Duration,
};

#[derive(Default)]
struct Sink {
    failed: std::sync::atomic::AtomicBool,
    fingerprint_entered: std::sync::atomic::AtomicBool,
    events: Mutex<Vec<String>>,
    rows: Mutex<Vec<CheckRunSummary>>,
    output: Mutex<Vec<u8>>,
    decision: Mutex<Option<StartDecision>>,
    fingerprints: Mutex<VecDeque<Result<String, String>>>,
    fail: Mutex<Option<usize>>,
    block_fingerprint: Mutex<bool>,
    fail_run_once: Mutex<Option<u64>>,
    yield_gate: Mutex<bool>,
    slow_output: Mutex<bool>,
    cleanup_complete: Arc<std::sync::atomic::AtomicBool>,
    drained_bytes: std::sync::atomic::AtomicUsize,
}
impl RunSink for Sink {
    fn may_start(
        &self,
        _: &CheckRunId,
        _: &WorktreeId,
        _: u32,
        _: &str,
    ) -> BoxFuture<'_, StartDecision> {
        Box::pin(async {
            let yield_gate = *self.yield_gate.lock().unwrap();
            if yield_gate {
                tokio::task::yield_now().await;
            }
            let decision = self
                .decision
                .lock()
                .unwrap()
                .clone()
                .unwrap_or(StartDecision::Start);
            self.events.lock().unwrap().push("gate".into());
            decision
        })
    }
    fn updated(&self, row: &CheckRunSummary) -> BoxFuture<'_, Result<(), String>> {
        let row = row.clone();
        Box::pin(async move {
            let mut rows = self.rows.lock().unwrap();
            let mut fail_run = self.fail_run_once.lock().unwrap();
            if *fail_run == Some(row.seq)
                && row.results.iter().any(|r| r.status == CheckStatus::Passed)
            {
                *fail_run = None;
                return Err("single run write failed".into());
            }
            if *self.fail.lock().unwrap() == Some(rows.len()) {
                self.failed.store(true, std::sync::atomic::Ordering::SeqCst);
                return Err("store unavailable".into());
            }
            self.events.lock().unwrap().push(
                match &row.state {
                    CheckRunState::Running { .. }
                        if row.results.iter().any(|r| r.status == CheckStatus::Running) =>
                    {
                        "check-running"
                    }
                    CheckRunState::Running { .. }
                        if row.results.iter().all(|r| r.status == CheckStatus::Pending) =>
                    {
                        "running"
                    }
                    CheckRunState::Running { .. } => "check-done",
                    CheckRunState::Finished { .. } => "finished",
                    _ => "queued",
                }
                .into(),
            );
            rows.push(row);
            Ok(())
        })
    }
    fn output(&self, _: &CheckRunId, _: u32, bytes: &[u8]) {
        if self
            .cleanup_complete
            .load(std::sync::atomic::Ordering::SeqCst)
        {
            self.drained_bytes
                .fetch_add(bytes.len(), std::sync::atomic::Ordering::SeqCst);
        }
        if *self.slow_output.lock().unwrap() {
            std::thread::sleep(Duration::from_millis(2));
        }
        self.events.lock().unwrap().push("output".into());
        self.output.lock().unwrap().extend(bytes);
    }
    fn fingerprint(&self, _: &WorktreeId, _: &Path) -> BoxFuture<'_, Result<String, String>> {
        Box::pin(async {
            let unanswered = Unanswered(self);
            self.fingerprint_entered
                .store(true, std::sync::atomic::Ordering::SeqCst);
            wait_until(|| !*self.block_fingerprint.lock().unwrap()).await;
            std::mem::forget(unanswered);
            self.events.lock().unwrap().push("fingerprint".into());
            self.fingerprints
                .lock()
                .unwrap()
                .pop_front()
                .unwrap_or(Ok("same".into()))
        })
    }
}
/// Notes a fingerprint that was begun, and dropped before its answer.
struct Unanswered<'a>(&'a Sink);
impl Drop for Unanswered<'_> {
    fn drop(&mut self) {
        // Also dropped by a test that fails, maybe with the lock poisoned.
        if let Ok(mut events) = self.0.events.lock() {
            events.push("fingerprint-cut".into());
        }
    }
}
/// Whether the child that `identity` was recorded for still has its pid: it
/// lives, is exiting or is a zombie. Another process with that pid by now
/// started at another time.
fn is_unreaped(identity: &ProcessIdentity) -> bool {
    process_state(identity.pid)
        .is_some_and(|(_, started)| started == identity.start_time / START_TIME_UNIT)
}

/// What [`process_state`]'s start time counts, in units of
/// [`ProcessIdentity::start_time`].
#[cfg(target_os = "linux")]
const START_TIME_UNIT: u64 = 1;
/// `ps` shows whole seconds, and the identity has microseconds. That is enough:
/// a pid comes back only after all the others were used, not within a second.
#[cfg(target_os = "macos")]
const START_TIME_UNIT: u64 = 1_000_000;

/// The state of the process that has `pid` now, zombies included, and when it
/// started. `None` only if there is none, or if it is another user's and hidden
/// from us; panics if that can't be told.
#[cfg(target_os = "linux")]
fn process_state(pid: u32) -> Option<(u8, u64)> {
    use std::io::{Error, ErrorKind};
    let gone = |e: &Error| e.kind() == ErrorKind::NotFound || e.raw_os_error() == Some(libc::ESRCH);
    let owner = |who: &str| {
        std::fs::metadata(format!("/proc/{who}"))
            .map(|folder| std::os::unix::fs::MetadataExt::uid(&folder))
    };
    match std::fs::read(format!("/proc/{pid}/stat")) {
        Ok(stat) => {
            // From field 3, the state, on; the start time is field 22. The name
            // before them may be any bytes.
            let name_end = stat.iter().rposition(|&b| b == b')').unwrap();
            let fields = std::str::from_utf8(&stat[name_end + 1..]).unwrap();
            let fields = fields.trim_start();
            let started = fields.split_whitespace().nth(19).unwrap();
            Some((fields.as_bytes()[0], started.parse().unwrap()))
        }
        Err(e) if gone(&e) => None,
        // A `/proc` with `hidepid=1` refuses it for other users' processes, but
        // still shows whose they are.
        Err(e) if e.kind() == ErrorKind::PermissionDenied => {
            match (owner(&pid.to_string()), owner("self")) {
                (Ok(theirs), Ok(ours)) if theirs != ours => None,
                (Err(ended), _) if gone(&ended) => process_state(pid),
                _ => panic!("could not inspect process {pid}: {e}"),
            }
        }
        Err(e) => panic!("could not inspect process {pid}: {e}"),
    }
}

#[cfg(target_os = "macos")]
fn process_state(pid: u32) -> Option<(u8, u64)> {
    let run = |program: &str, args: &[&str]| {
        std::process::Command::new(program)
            .args(args)
            .env("LC_ALL", "C")
            .env("TZ", "UTC0")
            .output()
            .unwrap()
    };
    let output = run(
        "/bin/ps",
        &["-o", "stat=", "-o", "lstart=", "-p", &pid.to_string()],
    );
    let shown = std::str::from_utf8(&output.stdout).unwrap().trim();
    if output.status.success() {
        let (state, started) = shown
            .split_once(' ')
            .expect("ps must report the process state and its start");
        let seconds = run(
            "/bin/date",
            &["-j", "-f", "%a %b %d %T %Y", started.trim(), "+%s"],
        );
        assert!(
            seconds.status.success() && seconds.stderr.is_empty(),
            "no start time in {output:?}: {seconds:?}"
        );
        let seconds = std::str::from_utf8(&seconds.stdout).unwrap().trim();
        Some((state.as_bytes()[0], seconds.parse().unwrap()))
    } else {
        assert_eq!(output.status.code(), Some(1));
        assert!(
            shown.is_empty() && output.stderr.is_empty(),
            "ps failed: {output:?}"
        );
        None
    }
}

#[tokio::test]
async fn a_child_is_unreaped_until_it_is_waited_for() {
    /// Leaves neither a process nor a zombie, also when the test fails.
    struct Child(std::process::Child);
    impl Drop for Child {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
    // It waits for input that never comes.
    let mut child = Child(
        std::process::Command::new("/bin/cat")
            .stdin(std::process::Stdio::piped())
            .spawn()
            .unwrap(),
    );
    let identity = identify(child.0.id()).unwrap().expect("the child runs");
    // Recorded for a process that had the same pid and started at another time.
    let mut other = identity.clone();
    other.start_time += 10_000_000;

    assert!(is_unreaped(&identity), "it lives");
    assert!(!is_unreaped(&other), "the pid is another process's");

    child.0.kill().unwrap();
    wait_until(|| matches!(process_state(identity.pid), Some((b'Z', _)))).await;
    assert!(is_unreaped(&identity), "it is a zombie");
    assert!(!is_unreaped(&other), "the pid is another process's zombie");

    child.0.wait().unwrap();
    assert!(!is_unreaped(&identity), "it was reaped");
}

#[derive(Default)]
struct Recorder {
    intent_returned: std::sync::atomic::AtomicUsize,
    confirm_ready: Mutex<Option<PathBuf>>,
    events: Mutex<Vec<String>>,
    identities: Mutex<Vec<ProcessIdentity>>,
    fail_confirm: Mutex<bool>,
    by_id: Mutex<std::collections::HashMap<i64, ProcessIdentity>>,
    fail_intent: Mutex<bool>,
    /// `start` answers no: before the spawn, or although it spawned (`true`).
    refuse_start: Mutex<Option<bool>>,
    long_errors: Mutex<bool>,
    confirm_delay: Mutex<bool>,
    blocked_intent: Mutex<Option<CheckRunId>>,
    intent_waiting: std::sync::atomic::AtomicBool,
    /// This folder is replaced by an empty one while `intent` runs.
    replace_folder: Mutex<Option<PathBuf>>,
    cleanup_complete: Arc<std::sync::atomic::AtomicBool>,
    /// Of the last check: just before its spawn, just after it, and just after
    /// the end of its processes.
    intent_at: Mutex<Option<tokio::time::Instant>>,
    confirm_at: Mutex<Option<tokio::time::Instant>>,
    ended_at: Mutex<Option<tokio::time::Instant>>,
}
impl Recorder {
    fn ended(&self) -> tokio::time::Instant {
        self.ended_at.lock().unwrap().expect("a check ended")
    }
    /// How long after its `timeout` the last check ended, or a little more: the
    /// timeout runs from the spawn, and this counts from just before it. `None`
    /// if the spawn itself took so long that a missing grace could look whole.
    fn grace_after(&self, timeout: Duration) -> Option<Duration> {
        let before = self.intent_at.lock().unwrap().expect("a check began");
        let after = self.confirm_at.lock().unwrap().expect("a check began");
        (after.duration_since(before) < CHECK_KILL_GRACE / 2)
            .then(|| self.ended().duration_since(before).saturating_sub(timeout))
    }
}
impl ProcessRecorder for Recorder {
    fn intent(&self, owner: &ProcessOwner) -> BoxFuture<'_, Result<ProcessId, String>> {
        let owner = owner.clone();
        Box::pin(async move {
            if let ProcessOwner::CheckRun { run, .. } = owner
                && self.blocked_intent.lock().unwrap().as_ref() == Some(&run)
            {
                self.intent_waiting
                    .store(true, std::sync::atomic::Ordering::SeqCst);
                wait_until(|| self.blocked_intent.lock().unwrap().as_ref() != Some(&run)).await;
            }
            if let Some(folder) = self.replace_folder.lock().unwrap().take() {
                std::fs::rename(&folder, folder.with_extension("moved")).unwrap();
                std::fs::create_dir(folder).unwrap();
            }
            let mut events = self.events.lock().unwrap();
            events.push("intent".into());
            self.intent_returned
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            *self.intent_at.lock().unwrap() = Some(tokio::time::Instant::now());
            if *self.fail_intent.lock().unwrap() {
                Err(if *self.long_errors.lock().unwrap() {
                    "é".repeat(300)
                } else {
                    "intent failed".into()
                })
            } else {
                Ok(ProcessId(events.len() as i64))
            }
        })
    }
    fn start(&self, _: ProcessId, cleanup: bool, spawn: &mut dyn FnMut()) -> bool {
        assert!(!cleanup, "a check undoes nothing");
        let refused = *self.refuse_start.lock().unwrap();
        if refused != Some(false) {
            spawn();
        }
        refused.is_none()
    }
    fn confirm(
        &self,
        id: ProcessId,
        identity: &ProcessIdentity,
    ) -> BoxFuture<'_, Result<(), String>> {
        *self.confirm_at.lock().unwrap() = Some(tokio::time::Instant::now());
        self.identities.lock().unwrap().push(identity.clone());
        self.by_id.lock().unwrap().insert(id.0, identity.clone());
        Box::pin(async {
            let delayed = *self.confirm_delay.lock().unwrap();
            if delayed {
                let ready = self.confirm_ready.lock().unwrap().clone().unwrap();
                wait_until(|| ready.exists()).await;
            }
            self.events.lock().unwrap().push("confirm".into());
            if *self.fail_confirm.lock().unwrap() {
                Err(if *self.long_errors.lock().unwrap() {
                    "é".repeat(300)
                } else {
                    "confirm failed".into()
                })
            } else {
                Ok(())
            }
        })
    }
    fn clear(&self, id: ProcessId) -> BoxFuture<'_, ()> {
        Box::pin(async move {
            *self.ended_at.lock().unwrap() = Some(tokio::time::Instant::now());
            if let Some(identity) = self.by_id.lock().unwrap().remove(&id.0) {
                assert!(!is_unreaped(&identity), "child must be reaped");
            }
            self.events.lock().unwrap().push("clear".into());
            self.cleanup_complete
                .store(true, std::sync::atomic::Ordering::SeqCst);
        })
    }
    fn unverified(&self, _: ProcessId, _: &str) -> BoxFuture<'_, ()> {
        Box::pin(async {
            *self.ended_at.lock().unwrap() = Some(tokio::time::Instant::now());
            self.events.lock().unwrap().push("unverified".into());
        })
    }
}
struct Temp(PathBuf);
impl Temp {
    fn new() -> Self {
        static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let path = std::env::temp_dir().join(format!(
            "atrium-M2S1-03-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        ));
        std::fs::create_dir(&path).unwrap();
        Self(path)
    }
}
impl Drop for Temp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}
struct Harness {
    temp: Temp,
    runner: Arc<Runner>,
    sink: Arc<Sink>,
    recorder: Arc<Recorder>,
    config: RunnerConfig,
}
impl Harness {
    fn new() -> Self {
        let temp = Temp::new();
        let config = RunnerConfig {
            data_dir: temp.0.join("data"),
            slots_root: temp.0.join("slots"),
        };
        std::fs::create_dir(&config.data_dir).unwrap();
        let cleanup_complete = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let sink = Arc::new(Sink {
            cleanup_complete: cleanup_complete.clone(),
            ..Sink::default()
        });
        let recorder = Arc::new(Recorder {
            cleanup_complete,
            ..Recorder::default()
        });
        let runner = Arc::new(Runner::new(config.clone(), sink.clone(), recorder.clone()));
        Self {
            temp,
            runner,
            sink,
            recorder,
            config,
        }
    }
    fn req(&self, id: u64, command: &str) -> RunRequest {
        RunRequest {
            run_id: CheckRunId(format!("run_{id:016x}")),
            seq: id,
            workspace_id: WorkspaceId("ws_test".into()),
            worktree_id: WorktreeId("wt_test".into()),
            thread_id: None,
            worktree_path: self.temp.0.clone(),
            root_path: self.temp.0.clone(),
            trigger: CheckTrigger::Manual,
            selected: vec![],
            complete: true,
            config: RunConfig {
                sha256: "snapshot".into(),
                checks: vec![CheckDef {
                    name: "test".into(),
                    command: command.into(),
                    timeout_s: 60,
                }],
                prepare: None,
                env: vec![],
                fail_fast: false,
            },
        }
    }
    async fn done(&self, id: u64) -> CheckRunSummary {
        tokio::time::timeout(EVENT_WAIT, async {
            loop {
                if let Some(row) = self
                    .sink
                    .rows
                    .lock()
                    .unwrap()
                    .iter()
                    .rev()
                    .find(|r| r.seq == id && matches!(r.state, CheckRunState::Finished { .. }))
                    .cloned()
                {
                    return row;
                }
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .expect("run finished")
    }
    async fn running(&self, n: usize) {
        tokio::time::timeout(EVENT_WAIT, async {
            while self.recorder.identities.lock().unwrap().len() < n {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .unwrap();
    }
    /// Whether `pid`, a process of the last check, still runs; a zombie doesn't.
    /// The pid may be another program's by now, which isn't in the check's
    /// group, or which can't be looked at because it is another user's. Panics
    /// if no check was confirmed: "no" would then be a guess.
    fn still_runs(&self, pid: &str) -> bool {
        let pid = pid.trim().parse().unwrap();
        let group = self
            .recorder
            .identities
            .lock()
            .unwrap()
            .last()
            .expect("the recorder has the check's identity")
            .pgid;
        matches!(identify(pid), Ok(Some(process)) if process.pgid == group)
    }
    fn slot(&self, n: u32) -> PathBuf {
        let data_dir = std::fs::canonicalize(&self.config.data_dir).unwrap();
        let hash = atrium_checks::sha256_hex(
            &[data_dir.as_os_str().as_encoded_bytes(), b"ws_test"].concat(),
        );
        self.config.slots_root.join(&hash[..12]).join(n.to_string())
    }
}
fn passed(row: &CheckRunSummary) {
    assert_eq!(
        row.state,
        CheckRunState::Finished {
            outcome: RunOutcome::Passed
        }
    );
}

async fn wait_until(mut condition: impl FnMut() -> bool) {
    tokio::time::timeout(EVENT_WAIT, async {
        while !condition() {
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    })
    .await
    .expect("event did not arrive");
}

#[tokio::test]
async fn shutdown_failed_store_does_not_repause_queued_runs() {
    let h = Harness::new();
    *h.sink.decision.lock().unwrap() = Some(StartDecision::Hold);
    for id in 1..=5 {
        h.runner.enqueue(h.req(id, "touch MUST_NOT_RUN")).unwrap();
    }
    wait_until(|| h.sink.events.lock().unwrap().iter().any(|e| e == "gate")).await;
    *h.sink.fail.lock().unwrap() = Some(0);
    tokio::time::timeout(EVENT_WAIT, h.runner.shutdown(Duration::ZERO))
        .await
        .unwrap();
    assert!(h.sink.failed.load(std::sync::atomic::Ordering::SeqCst));
    assert!(!h.temp.0.join("MUST_NOT_RUN").exists());
}

#[tokio::test]
async fn selection_file_order_fail_fast_and_prepare_failure() {
    let h = Harness::new();
    let mut req = h.req(1, "printf first; exit 7");
    req.config.checks.push(CheckDef {
        name: "second".into(),
        command: "printf second".into(),
        timeout_s: 60,
    });
    req.config.checks.push(CheckDef {
        name: "third".into(),
        command: "printf third".into(),
        timeout_s: 60,
    });
    req.selected = vec!["third".into(), "test".into()];
    h.runner.enqueue(req.clone()).unwrap();
    let row = h.done(1).await;
    assert_eq!(
        row.results
            .iter()
            .map(|r| r.name.as_str())
            .collect::<Vec<_>>(),
        vec!["test", "third"]
    );
    assert_eq!(
        row.results[0].status,
        CheckStatus::Failed {
            exit_code: Some(7),
            signal: None
        }
    );
    assert_eq!(row.results[1].status, CheckStatus::Passed);
    req.seq = 2;
    req.run_id = CheckRunId("run_0000000000000002".into());
    req.config.fail_fast = true;
    h.runner.enqueue(req.clone()).unwrap();
    assert_eq!(h.done(2).await.results[1].status, CheckStatus::Skipped);
    req.seq = 3;
    req.run_id = CheckRunId("run_0000000000000003".into());
    req.config.fail_fast = false;
    req.config.prepare = Some(CheckDef {
        name: "prepare".into(),
        command: "exit 8".into(),
        timeout_s: 60,
    });
    h.runner.enqueue(req).unwrap();
    let row = h.done(3).await;
    assert_eq!(row.results[0].name, "prepare");
    assert!(
        row.results[1..]
            .iter()
            .all(|r| r.status == CheckStatus::Skipped)
    );
    tokio::time::timeout(EVENT_WAIT, h.runner.shutdown(Duration::ZERO))
        .await
        .expect("shutdown must finish");
}

#[tokio::test]
async fn queue_capacity_and_queued_cancel() {
    let h = Harness::new();
    *h.sink.decision.lock().unwrap() = Some(StartDecision::Hold);
    h.runner.enqueue(h.req(1, "true")).unwrap();
    wait_until(|| h.sink.events.lock().unwrap().iter().any(|e| e == "gate")).await;
    for id in 2..=32 {
        h.runner.enqueue(h.req(id, "true")).unwrap();
    }
    assert_eq!(
        h.runner.enqueue(h.req(33, "true")),
        Err(atrium_checks::RunError::QueueFull)
    );
    assert!(h.runner.cancel(&CheckRunId("run_0000000000000002".into())));
    assert_eq!(
        h.done(2).await.state,
        CheckRunState::Finished {
            outcome: RunOutcome::Cancelled
        }
    );
    tokio::time::timeout(EVENT_WAIT, h.runner.shutdown(Duration::ZERO))
        .await
        .expect("shutdown must finish");
}

/// Error messages, in a check result and in the run outcome, are cut at 256 bytes on a char boundary.
#[tokio::test]
async fn check_error_messages_are_bounded() {
    for failure in ["intent", "confirm"] {
        let h = Harness::new();
        *h.recorder.long_errors.lock().unwrap() = true;
        *h.recorder.fail_intent.lock().unwrap() = failure == "intent";
        *h.recorder.fail_confirm.lock().unwrap() = failure == "confirm";
        h.runner.enqueue(h.req(1, "true")).unwrap();
        let row = h.done(1).await;
        let CheckStatus::Error { message } = &row.results[0].status else {
            panic!("{:?}", row.results[0].status)
        };
        let CheckRunState::Finished {
            outcome: RunOutcome::Error { message: outcome },
        } = &row.state
        else {
            panic!("{:?}", row.state)
        };
        for text in [message, outcome] {
            assert!(text.len() <= 256, "{failure}: {}", text.len());
            assert!(text.ends_with('…'));
            assert!(text.is_char_boundary(text.len() - '…'.len_utf8()));
        }
        tokio::time::timeout(EVENT_WAIT, h.runner.shutdown(Duration::ZERO))
            .await
            .expect("shutdown must finish");
    }
}

/// A refused run must not supersede the run it would have replaced.
#[tokio::test]
async fn refused_after_turn_run_supersedes_nothing() {
    let h = Harness::new();
    let after_turn = |id: u64| {
        let mut req = h.req(id, "true");
        req.trigger = CheckTrigger::AfterTurn {
            thread_id: ThreadId("th_test".into()),
            incarnation: 0,
            turn: id as u32,
        };
        req
    };
    *h.sink.block_fingerprint.lock().unwrap() = true;
    h.runner.enqueue(after_turn(1)).unwrap();
    wait_until(|| {
        h.sink
            .fingerprint_entered
            .load(std::sync::atomic::Ordering::SeqCst)
    })
    .await;
    // Run 2 supersedes run 1, which is stuck in its fingerprint; then it is cancelled.
    h.runner.enqueue(after_turn(2)).unwrap();
    assert!(h.runner.cancel(&CheckRunId("run_0000000000000002".into())));
    for id in 3..=34 {
        h.runner.enqueue(h.req(id, "true")).unwrap();
    }
    assert_eq!(
        h.runner.enqueue(after_turn(40)),
        Err(atrium_checks::RunError::QueueFull)
    );
    *h.sink.block_fingerprint.lock().unwrap() = false;
    assert_eq!(
        h.done(1).await.state,
        CheckRunState::Finished {
            outcome: RunOutcome::Superseded {
                by: CheckRunId("run_0000000000000002".into())
            }
        }
    );
    tokio::time::timeout(EVENT_WAIT, h.runner.shutdown(Duration::ZERO))
        .await
        .expect("shutdown must finish");
}

#[tokio::test]
async fn recorder_intent_confirm_and_spawn_failures() {
    for failure in ["intent", "confirm", "spawn"] {
        let h = Harness::new();
        let mut req = h.req(1, "while :; do :; done");
        if failure == "intent" {
            *h.recorder.fail_intent.lock().unwrap() = true;
        }
        if failure == "confirm" {
            *h.recorder.fail_confirm.lock().unwrap() = true;
        }
        if failure == "spawn" {
            req.worktree_path = h.temp.0.join("absent");
        }
        h.runner.enqueue(req).unwrap();
        let row = h.done(1).await;
        assert!(matches!(
            row.state,
            CheckRunState::Finished {
                outcome: RunOutcome::Error { .. }
            }
        ));
        assert!(matches!(row.results[0].status, CheckStatus::Error { .. }));
        assert!(h.recorder.by_id.lock().unwrap().is_empty());
        let events = h.recorder.events.lock().unwrap().clone();
        assert_eq!(
            events,
            match failure {
                "intent" => vec!["intent"],
                "spawn" => vec!["intent", "clear"],
                _ => vec!["intent", "confirm", "clear"],
            }
        );
        tokio::time::timeout(EVENT_WAIT, h.runner.shutdown(Duration::ZERO))
            .await
            .expect("shutdown must finish");
    }
}

#[tokio::test]
async fn failed_write_preserves_other_active_run_until_wake_cancel_or_shutdown() {
    for action in ["wake", "cancel", "shutdown"] {
        let h = Harness::new();
        h.runner.set_slots(&WorkspaceId("ws_test".into()), 2);
        *h.sink.fail_run_once.lock().unwrap() = Some(1);
        let mut req = h.req(2, "while [ ! -e release ]; do sleep 0.01; done");
        req.config.checks.push(CheckDef {
            name: "second".into(),
            command: "touch second".into(),
            timeout_s: 60,
        });
        h.runner.enqueue(req).unwrap();
        h.running(1).await;
        h.runner.enqueue(h.req(1, "true")).unwrap();
        h.running(2).await;
        tokio::time::timeout(EVENT_WAIT, async {
            while h.sink.fail_run_once.lock().unwrap().is_some() {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        std::fs::write(h.temp.0.join("release"), "").unwrap();
        wait_until(|| {
            h.sink
                .rows
                .lock()
                .unwrap()
                .iter()
                .any(|r| r.seq == 2 && r.results[0].status == CheckStatus::Passed)
        })
        .await;
        assert!(!h.temp.0.join("second").exists());
        if action != "wake" {
            if action == "cancel" {
                assert!(h.runner.cancel(&h.req(2, "").run_id));
            } else {
                tokio::time::timeout(EVENT_WAIT, h.runner.shutdown(Duration::ZERO))
                    .await
                    .expect("shutdown must finish");
            }
            assert_eq!(
                h.done(2).await.state,
                CheckRunState::Finished {
                    outcome: RunOutcome::Cancelled
                }
            );
        } else {
            h.runner.wake();
            passed(&h.done(2).await);
            assert!(h.temp.0.join("second").exists());
        }
        tokio::time::timeout(EVENT_WAIT, h.runner.shutdown(Duration::ZERO))
            .await
            .expect("shutdown must finish");
    }
}

#[tokio::test]
async fn pause_during_recorder_intent_prevents_spawn_until_wake() {
    let h = Harness::new();
    h.runner.set_slots(&WorkspaceId("ws_test".into()), 2);
    *h.recorder.blocked_intent.lock().unwrap() = Some(h.req(2, "").run_id);
    h.runner.enqueue(h.req(2, "touch second")).unwrap();
    tokio::time::timeout(EVENT_WAIT, async {
        while !h
            .recorder
            .intent_waiting
            .load(std::sync::atomic::Ordering::SeqCst)
        {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    *h.sink.fail_run_once.lock().unwrap() = Some(1);
    h.runner.enqueue(h.req(1, "true")).unwrap();
    h.running(1).await;
    wait_until(|| h.sink.fail_run_once.lock().unwrap().is_none()).await;
    *h.recorder.blocked_intent.lock().unwrap() = None;
    wait_until(|| {
        h.recorder
            .intent_returned
            .load(std::sync::atomic::Ordering::SeqCst)
            == 2
    })
    .await;
    assert!(!h.temp.0.join("second").exists());
    assert_eq!(h.recorder.identities.lock().unwrap().len(), 1);
    h.runner.wake();
    passed(&h.done(2).await);
    tokio::time::timeout(EVENT_WAIT, h.runner.shutdown(Duration::ZERO))
        .await
        .expect("shutdown must finish");
}

/// Run 2 is paused between its `intent` and its process. After the `wake` it
/// asks `may_start` again, and only a `Start` starts the process.
#[tokio::test]
async fn pause_after_intent_asks_again_before_the_spawn() {
    let count = |events: &Mutex<Vec<String>>, wanted: &str| {
        let events = events.lock().unwrap();
        events.iter().filter(|e| e.as_str() == wanted).count()
    };
    for answer in ["start", "reject", "hold", "hold-cancel", "hold-shutdown"] {
        let h = Harness::new();
        h.runner.set_slots(&WorkspaceId("ws_test".into()), 2);
        let id = h.req(2, "").run_id;
        *h.recorder.blocked_intent.lock().unwrap() = Some(id.clone());
        h.runner.enqueue(h.req(2, "touch second")).unwrap();
        wait_until(|| {
            h.recorder
                .intent_waiting
                .load(std::sync::atomic::Ordering::SeqCst)
        })
        .await;
        // Run 1's last check can't be stored: that pauses the runner.
        *h.sink.fail_run_once.lock().unwrap() = Some(1);
        h.runner.enqueue(h.req(1, "true")).unwrap();
        wait_until(|| h.sink.fail_run_once.lock().unwrap().is_none()).await;
        assert_eq!(count(&h.sink.events, "gate"), 2);
        *h.sink.decision.lock().unwrap() = match answer {
            "start" => None,
            "reject" => Some(StartDecision::Reject {
                message: "configuration changed".into(),
            }),
            _ => Some(StartDecision::Hold),
        };
        *h.recorder.blocked_intent.lock().unwrap() = None;
        wait_until(|| count(&h.recorder.events, "intent") == 2).await;
        h.runner.wake();
        if answer.starts_with("hold") {
            // Held: no process, no record and no end, until something happens.
            wait_until(|| count(&h.recorder.events, "clear") == 2).await;
            assert_eq!(count(&h.sink.events, "gate"), 3);
            assert_eq!(h.recorder.identities.lock().unwrap().len(), 1);
            assert_eq!(count(&h.sink.events, "finished"), 0);
        }
        match answer {
            "hold" => {
                *h.sink.decision.lock().unwrap() = None;
                h.runner.wake();
            }
            "hold-cancel" => assert!(h.runner.cancel(&id)),
            "hold-shutdown" => tokio::time::timeout(EVENT_WAIT, h.runner.shutdown(Duration::ZERO))
                .await
                .expect("shutdown must finish"),
            _ => {}
        }
        let row = h.done(2).await;
        let mut events = vec!["intent", "confirm", "clear", "intent"];
        match answer {
            "start" => {
                passed(&row);
                events.extend(["confirm", "clear"]);
            }
            "hold" => {
                passed(&row);
                events.extend(["clear", "intent", "confirm", "clear"]);
            }
            "reject" => {
                let message = "configuration changed".to_owned();
                assert_eq!(
                    row.results[0].status,
                    CheckStatus::Error {
                        message: message.clone()
                    }
                );
                assert_eq!(
                    row.state,
                    CheckRunState::Finished {
                        outcome: RunOutcome::Error { message }
                    }
                );
                events.push("clear");
            }
            _ => {
                assert_eq!(row.results[0].status, CheckStatus::Cancelled);
                assert_eq!(
                    row.state,
                    CheckRunState::Finished {
                        outcome: RunOutcome::Cancelled
                    }
                );
                events.push("clear");
            }
        }
        assert_eq!(*h.recorder.events.lock().unwrap(), events, "{answer}");
        assert_eq!(
            count(&h.sink.events, "gate"),
            if answer == "hold" { 4 } else { 3 },
            "{answer}"
        );
        assert_eq!(
            h.temp.0.join("second").exists(),
            matches!(answer, "start" | "hold")
        );
        tokio::time::timeout(EVENT_WAIT, h.runner.shutdown(Duration::ZERO))
            .await
            .expect("shutdown must finish");
    }
}

/// Run 2 may start, and then the runner is paused before its process: during
/// the opening fingerprint, or between its two checks. It asks again, before
/// it takes a record.
#[tokio::test]
async fn pause_before_or_between_checks_asks_again() {
    for between in [false, true] {
        for refused in [false, true] {
            let h = Harness::new();
            h.runner.set_slots(&WorkspaceId("ws_test".into()), 2);
            let wait_for = |file: &str| format!("while [ ! -e {file} ]; do sleep 0.01; done");
            let release = |file: &str| std::fs::write(h.temp.0.join(file), "").unwrap();
            // Run 1 pauses the runner when its check has passed.
            h.runner.enqueue(h.req(1, &wait_for("pause"))).unwrap();
            h.running(1).await;
            *h.sink.block_fingerprint.lock().unwrap() = !between;
            h.sink
                .fingerprint_entered
                .store(false, std::sync::atomic::Ordering::SeqCst);
            let mut req = h.req(2, &wait_for("first"));
            if !between {
                req.config.checks.clear();
            }
            req.config.checks.push(CheckDef {
                name: "last".into(),
                command: "touch last".into(),
                timeout_s: 60,
            });
            h.runner.enqueue(req).unwrap();
            if between {
                h.running(2).await;
            } else {
                wait_until(|| {
                    h.sink
                        .fingerprint_entered
                        .load(std::sync::atomic::Ordering::SeqCst)
                })
                .await;
            }
            *h.sink.fail_run_once.lock().unwrap() = Some(1);
            release("pause");
            wait_until(|| h.sink.fail_run_once.lock().unwrap().is_none()).await;
            *h.sink.decision.lock().unwrap() = refused.then(|| StartDecision::Reject {
                message: "configuration changed".into(),
            });
            *h.sink.block_fingerprint.lock().unwrap() = false;
            release("first");
            if between {
                wait_until(|| {
                    let rows = h.sink.rows.lock().unwrap();
                    rows.iter()
                        .any(|r| r.seq == 2 && r.results[0].status == CheckStatus::Passed)
                })
                .await;
            }
            h.runner.wake();
            let row = h.done(2).await;
            if refused {
                let message = "configuration changed".to_owned();
                assert_eq!(
                    row.results.last().unwrap().status,
                    if between {
                        CheckStatus::Error {
                            message: message.clone(),
                        }
                    } else {
                        // The run was still a queued one.
                        CheckStatus::Skipped
                    }
                );
                assert_eq!(
                    row.state,
                    CheckRunState::Finished {
                        outcome: RunOutcome::Error { message }
                    }
                );
            } else {
                passed(&row);
            }
            assert_eq!(h.temp.0.join("last").exists(), !refused);
            let count = |events: &Mutex<Vec<String>>, wanted: &str| {
                let events = events.lock().unwrap();
                events.iter().filter(|e| e.as_str() == wanted).count()
            };
            assert_eq!(count(&h.sink.events, "gate"), 3);
            assert_eq!(
                count(&h.recorder.events, "intent"),
                1 + usize::from(between) + usize::from(!refused),
                "a refused check takes no record"
            );
            tokio::time::timeout(EVENT_WAIT, h.runner.shutdown(Duration::ZERO))
                .await
                .expect("shutdown must finish");
        }
    }
}

/// `chdir` needs no permission to read a folder, and neither does a check.
#[tokio::test]
async fn check_runs_in_an_execute_only_folder() {
    use std::os::unix::fs::PermissionsExt;
    struct Mode(PathBuf);
    impl Mode {
        fn set(&self, mode: u32) {
            let _ = std::fs::set_permissions(&self.0, std::fs::Permissions::from_mode(mode));
        }
    }
    impl Drop for Mode {
        fn drop(&mut self) {
            // Or the folder can't be removed.
            self.set(0o700);
        }
    }
    let h = Harness::new();
    let tree = Mode(h.temp.0.join("tree"));
    std::fs::create_dir(&tree.0).unwrap();
    std::fs::write(tree.0.join("inside"), "").unwrap();
    tree.set(0o111);
    if std::fs::read_dir(&tree.0).is_ok() {
        // Root reads it all the same.
        return;
    }
    let mut req = h.req(1, "test -e inside && touch \"$ATRIUM_ROOT/ran\"");
    req.worktree_path = tree.0.clone();
    h.runner.enqueue(req).unwrap();
    passed(&h.done(1).await);
    assert!(h.temp.0.join("ran").exists());
    tokio::time::timeout(EVENT_WAIT, h.runner.shutdown(Duration::ZERO))
        .await
        .expect("shutdown must finish");
}

/// `confirm` never returns here: the timeout ends the process all the same,
/// and its record goes once the group has gone.
#[tokio::test]
async fn timeout_runs_while_confirm_hangs() {
    let h = Harness::new();
    *h.recorder.confirm_delay.lock().unwrap() = true;
    *h.recorder.confirm_ready.lock().unwrap() = Some(h.temp.0.join("never"));
    let mut req = h.req(1, "while :; do sleep 0.02; done");
    req.config.checks[0].timeout_s = 1;
    h.runner.enqueue(req).unwrap();
    let row = h.done(1).await;
    assert_eq!(row.results[0].status, CheckStatus::TimedOut);
    assert_eq!(row.cleanup, Some(Cleanup::Verified));
    assert_eq!(h.recorder.identities.lock().unwrap().len(), 1);
    assert_eq!(*h.recorder.events.lock().unwrap(), ["intent", "clear"]);
    tokio::time::timeout(EVENT_WAIT, h.runner.shutdown(Duration::ZERO))
        .await
        .expect("shutdown must finish");
}

/// Ends run 1. A shutdown returns once nothing of it is left.
async fn end_run(h: &Harness, how: &str) {
    if how == "cancel" {
        assert!(h.runner.cancel(&h.req(1, "").run_id));
    } else {
        tokio::time::timeout(EVENT_WAIT, h.runner.shutdown(Duration::ZERO))
            .await
            .expect("shutdown must finish");
    }
}

/// `confirm` never returns here either: a cancel or a stop ends the whole
/// group all the same, then the record goes, and then the slot is free.
#[tokio::test]
async fn cancel_and_shutdown_run_while_confirm_hangs() {
    for how in ["cancel", "shutdown"] {
        let h = Harness::new();
        *h.recorder.confirm_delay.lock().unwrap() = true;
        *h.recorder.confirm_ready.lock().unwrap() = Some(h.temp.0.join("never"));
        let command = "sleep 60 & printf '%s' $! > child; touch ready; wait";
        h.runner.enqueue(h.req(1, command)).unwrap();
        wait_until(|| h.temp.0.join("ready").exists()).await;
        assert_eq!(*h.recorder.events.lock().unwrap(), ["intent"]);
        let child = std::fs::read_to_string(h.temp.0.join("child")).unwrap();
        // So that `still_runs` is known to see such a process while it lives.
        // It needs the check's identity, which comes with `confirm`.
        h.running(1).await;
        wait_until(|| h.still_runs(&child)).await;
        end_run(&h, how).await;
        let row = h.done(1).await;
        assert_eq!(row.results[0].status, CheckStatus::Cancelled, "{how}");
        assert_eq!(
            row.state,
            CheckRunState::Finished {
                outcome: RunOutcome::Cancelled
            }
        );
        assert_eq!(row.cleanup, Some(Cleanup::Verified));
        assert_eq!(*h.recorder.events.lock().unwrap(), ["intent", "clear"]);
        assert!(!h.still_runs(&child), "the check's child is still there");
        if how == "cancel" {
            *h.recorder.confirm_delay.lock().unwrap() = false;
            h.runner.enqueue(h.req(2, "true")).unwrap();
            let next = h.done(2).await;
            passed(&next);
            assert_eq!(next.slot, Some(0));
        }
        tokio::time::timeout(EVENT_WAIT, h.runner.shutdown(Duration::ZERO))
            .await
            .expect("shutdown must finish");
    }
}

/// The fingerprint never returns here: a cancel or a stop drops it. The
/// opening one is dropped before the run is reported as running.
#[tokio::test]
async fn cancel_and_shutdown_end_a_hanging_fingerprint() {
    for closing in [false, true] {
        for how in ["cancel", "shutdown"] {
            let h = Harness::new();
            *h.sink.block_fingerprint.lock().unwrap() = !closing;
            let command = "while [ ! -e release ]; do sleep 0.01; done";
            h.runner.enqueue(h.req(1, command)).unwrap();
            if closing {
                h.running(1).await;
                h.sink
                    .fingerprint_entered
                    .store(false, std::sync::atomic::Ordering::SeqCst);
                *h.sink.block_fingerprint.lock().unwrap() = true;
                std::fs::write(h.temp.0.join("release"), "").unwrap();
            }
            wait_until(|| {
                h.sink
                    .fingerprint_entered
                    .load(std::sync::atomic::Ordering::SeqCst)
            })
            .await;
            end_run(&h, how).await;
            let row = h.done(1).await;
            assert_eq!(row.changed_during_run, None);
            let (events, records) = if closing {
                // Every check had passed when the cancel came.
                passed(&row);
                (
                    vec![
                        "gate",
                        "fingerprint",
                        "running",
                        "check-running",
                        "check-done",
                        "fingerprint-cut",
                        "finished",
                    ],
                    vec!["intent", "confirm", "clear"],
                )
            } else {
                assert_eq!(
                    row.state,
                    CheckRunState::Finished {
                        outcome: RunOutcome::Cancelled
                    }
                );
                (vec!["gate", "fingerprint-cut", "finished"], vec![])
            };
            assert_eq!(*h.sink.events.lock().unwrap(), events, "{how}");
            assert_eq!(*h.recorder.events.lock().unwrap(), records, "{how}");
            tokio::time::timeout(EVENT_WAIT, h.runner.shutdown(Duration::ZERO))
                .await
                .expect("shutdown must finish");
        }
    }
}

/// Run 2 is in its opening fingerprint when the runner is paused. It isn't
/// reported as running before the `wake`, nor before a new `Start`.
#[tokio::test]
async fn pause_during_the_opening_fingerprint_keeps_the_run_queued() {
    for then in ["start", "reject", "hold", "cancel"] {
        let h = Harness::new();
        h.runner.set_slots(&WorkspaceId("ws_test".into()), 2);
        let count = |wanted: &str| {
            let events = h.sink.events.lock().unwrap();
            events.iter().filter(|e| e.as_str() == wanted).count()
        };
        let reported = || h.sink.rows.lock().unwrap().iter().any(|r| r.seq == 2);
        h.runner
            .enqueue(h.req(1, "while [ ! -e pause ]; do sleep 0.01; done"))
            .unwrap();
        h.running(1).await;
        *h.sink.block_fingerprint.lock().unwrap() = true;
        h.sink
            .fingerprint_entered
            .store(false, std::sync::atomic::Ordering::SeqCst);
        h.runner.enqueue(h.req(2, "touch ran")).unwrap();
        wait_until(|| {
            h.sink
                .fingerprint_entered
                .load(std::sync::atomic::Ordering::SeqCst)
        })
        .await;
        // Run 1's check can't be stored: that pauses the runner.
        *h.sink.fail_run_once.lock().unwrap() = Some(1);
        std::fs::write(h.temp.0.join("pause"), "").unwrap();
        wait_until(|| h.sink.fail_run_once.lock().unwrap().is_none()).await;
        *h.sink.decision.lock().unwrap() = match then {
            "reject" => Some(StartDecision::Reject {
                message: "configuration changed".into(),
            }),
            "hold" => Some(StartDecision::Hold),
            _ => None,
        };
        *h.sink.block_fingerprint.lock().unwrap() = false;
        // Nothing is waited for between the fingerprint and the report, so
        // the report would be there too.
        wait_until(|| count("fingerprint") == 2).await;
        assert!(!reported(), "{then}: reported while paused");
        let before = h.sink.events.lock().unwrap().len();
        if then == "cancel" {
            assert!(h.runner.cancel(&h.req(2, "").run_id));
        } else {
            h.runner.wake();
        }
        if then == "hold" {
            // Asked for each of the two slots.
            wait_until(|| count("gate") == 4).await;
            assert!(!reported(), "reported while held");
            *h.sink.decision.lock().unwrap() = None;
            h.runner.wake();
        }
        let row = h.done(2).await;
        let ran = matches!(then, "start" | "hold");
        let mut events = match then {
            "hold" => vec!["gate", "gate", "gate"],
            "cancel" => vec![],
            _ => vec!["gate"],
        };
        if ran {
            passed(&row);
            events.extend([
                "fingerprint",
                "running",
                "check-running",
                "check-done",
                "fingerprint",
            ]);
        } else {
            let outcome = if then == "cancel" {
                RunOutcome::Cancelled
            } else {
                RunOutcome::Error {
                    message: "configuration changed".into(),
                }
            };
            assert_eq!(row.state, CheckRunState::Finished { outcome });
            assert_eq!(row.results[0].status, CheckStatus::Skipped);
        }
        events.push("finished");
        assert_eq!(h.sink.events.lock().unwrap()[before..], events, "{then}");
        assert_eq!(h.temp.0.join("ran").exists(), ran);
        assert_eq!(
            h.recorder.identities.lock().unwrap().len(),
            1 + usize::from(ran)
        );
        assert!(h.recorder.by_id.lock().unwrap().is_empty());
        tokio::time::timeout(EVENT_WAIT, h.runner.shutdown(Duration::ZERO))
            .await
            .expect("shutdown must finish");
    }
}

/// Only a run that started a check, and wasn't cancelled, gets the closing
/// fingerprint.
#[tokio::test]
async fn closing_fingerprint_needs_a_started_check() {
    for (end, wanted) in [
        ("cancel-before", 0),
        ("refuse", 1),
        ("cancel-during", 1),
        ("refuse-second", 2),
    ] {
        let h = Harness::new();
        *h.sink.block_fingerprint.lock().unwrap() = true;
        *h.recorder.fail_intent.lock().unwrap() = end == "refuse";
        let mut req = h.req(1, "while [ ! -e release ]; do sleep 0.01; done");
        req.config.checks.push(CheckDef {
            name: "second".into(),
            command: "touch MUST_NOT_RUN".into(),
            timeout_s: 60,
        });
        let id = req.run_id.clone();
        h.runner.enqueue(req).unwrap();
        wait_until(|| {
            h.sink
                .fingerprint_entered
                .load(std::sync::atomic::Ordering::SeqCst)
        })
        .await;
        if end == "cancel-before" {
            assert!(h.runner.cancel(&id));
        }
        *h.sink.block_fingerprint.lock().unwrap() = false;
        if matches!(end, "cancel-during" | "refuse-second") {
            h.running(1).await;
        }
        if end == "cancel-during" {
            assert!(h.runner.cancel(&id));
        }
        if end == "refuse-second" {
            *h.recorder.fail_intent.lock().unwrap() = true;
            std::fs::write(h.temp.0.join("release"), "").unwrap();
        }
        let row = h.done(1).await;
        let events = h.sink.events.lock().unwrap().clone();
        assert_eq!(
            events.iter().filter(|e| *e == "fingerprint").count(),
            wanted,
            "{end}"
        );
        assert_eq!(
            row.changed_during_run,
            (wanted == 2).then_some(false),
            "{end}"
        );
        assert!(!h.temp.0.join("MUST_NOT_RUN").exists());
        tokio::time::timeout(EVENT_WAIT, h.runner.shutdown(Duration::ZERO))
            .await
            .expect("shutdown must finish");
    }
}

/// S13: a stopping daemon answers no. Then no command runs, no row stays, and
/// the run ends as a stop would have ended it.
#[tokio::test]
async fn a_check_that_the_recorder_refuses_never_runs() {
    let h = Harness::new();
    *h.recorder.refuse_start.lock().unwrap() = Some(false);
    let mut req = h.req(1, "touch ran");
    req.config.checks.push(CheckDef {
        name: "second".into(),
        command: "touch ran".into(),
        timeout_s: 60,
    });
    h.runner.enqueue(req).unwrap();
    let row = h.done(1).await;
    let outcome = RunOutcome::Cancelled;
    assert_eq!(row.state, CheckRunState::Finished { outcome });
    assert_eq!(row.results[0].status, CheckStatus::Cancelled);
    assert_eq!(*h.recorder.events.lock().unwrap(), ["intent", "clear"]);
    assert!(!h.temp.0.join("ran").exists());

    // The next one isn't held up. And a no doesn't hide a command that runs.
    *h.recorder.refuse_start.lock().unwrap() = Some(true);
    h.runner.enqueue(h.req(2, "touch ran")).unwrap();
    passed(&h.done(2).await);
    assert!(h.temp.0.join("ran").exists());
    let events = h.recorder.events.lock().unwrap().clone();
    assert_eq!(events[2..], ["intent", "confirm", "clear"]);
    tokio::time::timeout(EVENT_WAIT, h.runner.shutdown(Duration::ZERO))
        .await
        .expect("shutdown must finish");
}

/// The folder that the recorder looked at isn't the one the runner holds.
#[tokio::test]
async fn folder_replaced_during_intent_starts_nothing() {
    let h = Harness::new();
    let tree = h.temp.0.join("tree");
    std::fs::create_dir(&tree).unwrap();
    *h.recorder.replace_folder.lock().unwrap() = Some(tree.clone());
    let mut req = h.req(1, "touch ran");
    req.worktree_path = tree.clone();
    h.runner.enqueue(req).unwrap();
    let row = h.done(1).await;
    assert!(matches!(row.results[0].status, CheckStatus::Error { .. }));
    assert!(matches!(
        row.state,
        CheckRunState::Finished {
            outcome: RunOutcome::Error { .. }
        }
    ));
    assert_eq!(*h.recorder.events.lock().unwrap(), ["intent", "clear"]);
    assert!(!tree.join("ran").exists());
    assert!(!tree.with_extension("moved").join("ran").exists());
    tokio::time::timeout(EVENT_WAIT, h.runner.shutdown(Duration::ZERO))
        .await
        .expect("shutdown must finish");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn hold_cancel_shutdown_supersede_and_wake_stress() {
    for iteration in 0..256 {
        let h = Harness::new();
        *h.sink.decision.lock().unwrap() = Some(StartDecision::Hold);
        *h.sink.yield_gate.lock().unwrap() = true;
        let mut req = h.req(1, "touch MUST_NOT_RUN");
        req.trigger = CheckTrigger::AfterTurn {
            thread_id: ThreadId("th_test".into()),
            incarnation: 0,
            turn: 1,
        };
        h.runner.enqueue(req.clone()).unwrap();
        if iteration % 2 == 0 {
            tokio::task::yield_now().await;
        }
        if iteration % 3 == 0 {
            req.run_id = h.req(2, "").run_id;
            req.seq = 2;
            h.runner.enqueue(req).unwrap();
        }
        let runner = h.runner.clone();
        let id = h.req(if iteration % 3 == 0 { 2 } else { 1 }, "").run_id;
        let canceller = tokio::spawn(async move { runner.cancel(&id) });
        if iteration % 4 == 0 {
            h.runner.wake();
        }
        tokio::time::timeout(EVENT_WAIT, h.runner.shutdown(Duration::ZERO))
            .await
            .expect("shutdown must finish every reserved/queued run");
        {
            let rows = h.sink.rows.lock().unwrap();
            for seq in 1..=if iteration % 3 == 0 { 2 } else { 1 } {
                assert!(
                    rows.iter()
                        .any(|r| r.seq == seq && matches!(r.state, CheckRunState::Finished { .. })),
                    "iteration {iteration}, run {seq}"
                );
            }
        }
        tokio::time::timeout(EVENT_WAIT, canceller)
            .await
            .expect("canceller must finish")
            .unwrap();
        assert!(!h.temp.0.join("MUST_NOT_RUN").exists());
    }
}

#[tokio::test]
async fn shutdown_shortens_existing_stop() {
    stop_failure_scenario(false).await;
}

#[tokio::test]
async fn confirm_failure_skips_grace_for_sigterm_ignoring_command() {
    stop_failure_scenario(true).await;
}

/// The command ignores `SIGTERM`, so a stop with the full grace takes at least
/// `CHECK_KILL_GRACE`, on any machine. A quicker one shows that the grace was
/// cut short; a slow machine tries again.
async fn stop_failure_scenario(confirm: bool) {
    let trying = tokio::time::Instant::now();
    loop {
        let took = stop_without_full_grace(confirm).await;
        if took < CHECK_KILL_GRACE {
            return;
        }
        assert!(
            trying.elapsed() < TRYING,
            "the command got its full grace: it ended after {took:?}"
        );
    }
}

/// How long the stop took, or a little more.
async fn stop_without_full_grace(confirm: bool) -> Duration {
    let h = Harness::new();
    *h.recorder.fail_confirm.lock().unwrap() = confirm;
    *h.recorder.confirm_delay.lock().unwrap() = confirm;
    *h.recorder.confirm_ready.lock().unwrap() = Some(h.temp.0.join("ready"));
    // The last moment that is known to be before the stop.
    let mut stopped = tokio::time::Instant::now();
    h.runner
        .enqueue(h.req(
            1,
            "trap 'touch stopping' TERM; touch ready; while :; do sleep 0.02; done",
        ))
        .unwrap();
    h.running(1).await;
    if !confirm {
        wait_until(|| h.temp.0.join("ready").exists()).await;
        stopped = tokio::time::Instant::now();
        h.runner.cancel(&h.req(1, "").run_id);
        wait_until(|| h.temp.0.join("stopping").exists()).await;
    } else {
        // The stop comes with the confirm callback, after the readiness
        // handshake: so child startup isn't timed.
        wait_until(|| {
            let now = tokio::time::Instant::now();
            let events = h.recorder.events.lock().unwrap();
            let confirmed = events.iter().any(|e| e == "confirm");
            if !confirmed {
                stopped = now;
            }
            confirmed
        })
        .await;
        h.done(1).await;
    }
    let mut took = stopped.elapsed();
    tokio::time::timeout(EVENT_WAIT, h.runner.shutdown(Duration::ZERO))
        .await
        .expect("shutdown must finish");
    if !confirm {
        // Here the shutdown is what cuts the grace short.
        took = stopped.elapsed();
    }
    assert!(h.recorder.by_id.lock().unwrap().is_empty());
    took
}

#[tokio::test]
async fn missing_slot_parents_are_private_and_existing_parents_are_accepted() {
    use std::os::unix::fs::{PermissionsExt, symlink};
    let h = Harness::new();
    let root = h.temp.0.join("fresh/cache/Atrium/atrium");
    let runner = Runner::new(
        RunnerConfig {
            data_dir: h.config.data_dir.clone(),
            slots_root: root.clone(),
        },
        h.sink.clone(),
        h.recorder.clone(),
    );
    runner.enqueue(h.req(1, "true")).unwrap();
    passed(&h.done(1).await);
    for path in [
        h.temp.0.join("fresh"),
        h.temp.0.join("fresh/cache"),
        root.parent().unwrap().to_owned(),
        root,
    ] {
        assert_eq!(
            std::fs::metadata(path).unwrap().permissions().mode() & 0o777,
            0o700
        );
    }
    tokio::time::timeout(EVENT_WAIT, runner.shutdown(Duration::ZERO))
        .await
        .expect("shutdown must finish");
    symlink(h.temp.0.join("fresh"), h.temp.0.join("link")).unwrap();
    let runner = Runner::new(
        RunnerConfig {
            data_dir: h.config.data_dir.clone(),
            slots_root: h.temp.0.join("link/unsafe/slots"),
        },
        h.sink.clone(),
        h.recorder.clone(),
    );
    runner.enqueue(h.req(2, "true")).unwrap();
    passed(&h.done(2).await);
    assert!(h.temp.0.join("fresh/unsafe").exists());
    std::fs::set_permissions(
        h.temp.0.join("fresh"),
        std::fs::Permissions::from_mode(0o775),
    )
    .unwrap();
    runner.enqueue(h.req(3, "true")).unwrap();
    passed(&h.done(3).await);
    use std::os::unix::fs::MetadataExt;
    let parent = h.temp.0.join("fresh");
    let owner = std::fs::metadata(&parent).unwrap().uid();
    if std::os::unix::fs::chown(&parent, Some(owner.wrapping_add(1)), None).is_ok() {
        runner.enqueue(h.req(4, "true")).unwrap();
        let row = h.done(4).await;
        std::os::unix::fs::chown(&parent, Some(owner), None).unwrap();
        passed(&row);
    }
    tokio::time::timeout(EVENT_WAIT, runner.shutdown(Duration::ZERO))
        .await
        .expect("shutdown must finish");
}

#[tokio::test]
async fn non_utf8_shared_directory_is_passed_without_loss() {
    use std::os::unix::ffi::OsStringExt;
    let h = Harness::new();
    let root = h
        .temp
        .0
        .join(std::ffi::OsString::from_vec(b"cache-\xff".to_vec()));
    use std::os::unix::fs::DirBuilderExt;
    // Some filesystems reject this name. The runner must then report an
    // error before starting the command.
    let supported = match std::fs::DirBuilder::new().mode(0o700).create(&root) {
        Ok(()) => true,
        Err(e) if e.raw_os_error() == Some(libc::EILSEQ) => false,
        Err(e) => panic!("unexpected error creating the slot root: {e}"),
    };
    let runner = Runner::new(
        RunnerConfig {
            data_dir: h.config.data_dir.clone(),
            slots_root: root.clone(),
        },
        h.sink.clone(),
        h.recorder.clone(),
    );
    let mut req = h.req(
        1,
        "test -d \"$ATRIUM_SHARED_DIR\" && test \"$EXPANDED\" = \"$ATRIUM_SHARED_DIR/x\"",
    );
    req.config
        .env
        .push(("EXPANDED".into(), "${ATRIUM_SHARED_DIR}/x".into()));
    runner.enqueue(req).unwrap();
    let row = h.done(1).await;
    if supported {
        passed(&row);
        assert!(root.is_dir());
    } else {
        assert!(matches!(
            row.state,
            CheckRunState::Finished {
                outcome: RunOutcome::Error { .. }
            }
        ));
        assert!(h.recorder.identities.lock().unwrap().is_empty());
    }
    tokio::time::timeout(EVENT_WAIT, runner.shutdown(Duration::ZERO))
        .await
        .expect("shutdown must finish");
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn detached_continuous_output_has_bounded_final_drain() {
    let trying = tokio::time::Instant::now();
    while !finished_before_its_writers().await {
        assert!(
            trying.elapsed() < TRYING,
            "detached ready writers must not keep a run active"
        );
    }
}

/// How long a run may take while its detached writers write. They live much
/// longer by themselves (the command's `60s`), so their own end can't be what
/// lets the run finish.
#[cfg(target_os = "linux")]
const WRITERS: Duration = Duration::from_secs(20);

/// The processes of a test's run, which all have the test's own folder as
/// theirs; no other process has. Kills them when it drops.
#[cfg(target_os = "linux")]
struct InFolder(PathBuf);
#[cfg(target_os = "linux")]
impl InFolder {
    fn pids(&self) -> Vec<String> {
        let ours = |entry: &std::fs::DirEntry| {
            std::fs::read_link(entry.path().join("cwd")).is_ok_and(|cwd| cwd == self.0)
        };
        std::fs::read_dir("/proc")
            .into_iter()
            .flatten()
            .flatten()
            .filter(ours)
            .filter_map(|entry| entry.file_name().into_string().ok())
            .filter(|name| name.parse::<u32>().is_ok())
            .collect()
    }
    /// Again until none is left: one of them may just have started another.
    fn kill(&self) {
        let end = std::time::Instant::now() + EVENT_WAIT;
        loop {
            let pids = self.pids();
            if pids.is_empty() || std::time::Instant::now() >= end {
                return;
            }
            let _ = std::process::Command::new("kill")
                .args(["-KILL", "--"])
                .args(pids)
                .status();
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}
#[cfg(target_os = "linux")]
impl Drop for InFolder {
    fn drop(&mut self) {
        self.kill();
    }
}

/// Whether a run finished while its detached writers were still writing. A run
/// that waits for them never does, and one on a slow machine may not.
#[cfg(target_os = "linux")]
async fn finished_before_its_writers() -> bool {
    let h = Harness::new();
    // Dropped before the folder goes, also when the test fails.
    let processes = InFolder(std::fs::canonicalize(&h.temp.0).unwrap());
    *h.sink.slow_output.lock().unwrap() = true;
    let started = tokio::time::Instant::now();
    // Each writer leaves the supervised group, deliberately retaining the
    // output pipe. Its own timeout ends it if even the test's process is killed.
    let command = "for n in 1 2 3 4; do setsid timeout -s KILL 60s sh -c 'echo ready > writer-$1; exec cat /dev/zero' sh $n & done; while [ ! -e writer-1 ] || [ ! -e writer-2 ] || [ ! -e writer-3 ] || [ ! -e writer-4 ]; do sleep 0.01; done; touch writers-ready";
    h.runner.enqueue(h.req(1, command)).unwrap();
    wait_until(|| h.temp.0.join("writers-ready").exists()).await;
    let finished = tokio::time::timeout_at(started + WRITERS, h.done(1)).await;
    processes.kill();
    assert!(processes.pids().is_empty(), "a writer is still there");
    let Ok(row) = finished else {
        tokio::time::timeout(EVENT_WAIT, h.runner.shutdown(Duration::ZERO))
            .await
            .expect("shutdown must finish");
        return false;
    };
    passed(&row);
    assert!(
        h.sink
            .drained_bytes
            .load(std::sync::atomic::Ordering::SeqCst)
            <= 65536
    );
    tokio::time::timeout(EVENT_WAIT, h.runner.shutdown(Duration::ZERO))
        .await
        .expect("shutdown must finish");
    true
}

#[tokio::test]
async fn closed_output_does_not_mean_exit_and_signals_are_reported() {
    let h = Harness::new();
    h.runner
        .enqueue(h.req(1, "exec 1>&- 2>&-; sleep 0.2"))
        .unwrap();
    let row = h.done(1).await;
    passed(&row);
    assert!(row.results[0].duration_ms.unwrap() >= 190);
    h.runner.enqueue(h.req(2, "kill -TERM $$")).unwrap();
    let row = h.done(2).await;
    assert_eq!(
        row.results[0].status,
        CheckStatus::Failed {
            exit_code: None,
            signal: Some(15)
        }
    );
    tokio::time::timeout(EVENT_WAIT, h.runner.shutdown(Duration::ZERO))
        .await
        .expect("shutdown must finish");
}

#[tokio::test]
async fn shutdown_stops_active_checks_and_finishes_queued_runs() {
    let h = Harness::new();
    h.runner
        .enqueue(h.req(1, "trap '' TERM; while :; do :; done"))
        .unwrap();
    h.running(1).await;
    h.runner.enqueue(h.req(2, "touch MUST_NOT_RUN")).unwrap();
    tokio::time::timeout(EVENT_WAIT, h.runner.shutdown(Duration::ZERO))
        .await
        .unwrap();
    assert_eq!(
        h.done(1).await.state,
        CheckRunState::Finished {
            outcome: RunOutcome::Cancelled
        }
    );
    assert_eq!(
        h.done(2).await.state,
        CheckRunState::Finished {
            outcome: RunOutcome::Cancelled
        }
    );
    assert!(!h.temp.0.join("MUST_NOT_RUN").exists());
    assert!(!h.runner.cancel(&CheckRunId("run_absent".into())));
}

#[tokio::test]
async fn workspace_queues_have_independent_slots() {
    let h = Harness::new();
    h.runner
        .enqueue(h.req(1, "while [ ! -e release ]; do sleep 0.01; done"))
        .unwrap();
    let mut req = h.req(2, "while [ ! -e release ]; do sleep 0.01; done");
    req.workspace_id = WorkspaceId("ws_other".into());
    h.runner.enqueue(req).unwrap();
    h.running(2).await;
    assert_eq!(h.recorder.by_id.lock().unwrap().len(), 2);
    std::fs::write(h.temp.0.join("release"), b"").unwrap();
    passed(&h.done(1).await);
    passed(&h.done(2).await);
    assert_eq!(h.done(1).await.slot, Some(0));
    assert_eq!(h.done(2).await.slot, Some(0));
    tokio::time::timeout(EVENT_WAIT, h.runner.shutdown(Duration::ZERO))
        .await
        .expect("shutdown must finish");
}

#[test]
fn inherited_environment_is_filtered_in_an_isolated_process() {
    const CHILD: &str = "ATRIUM_CHECKS_ENV_TEST_CHILD";
    if std::env::var_os(CHILD).is_none() {
        let temp = Temp::new();
        let home = temp.0.join("fake-home");
        std::fs::create_dir(&home).unwrap();
        let output_path = temp.0.join("child-output.log");
        let output = std::fs::File::create(&output_path).unwrap();
        let mut child = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "inherited_environment_is_filtered_in_an_isolated_process",
            ])
            .env(CHILD, "yes")
            .env("HOME", &home)
            .env("FAKE_HOME", &home)
            .env("INHERITED_TEST_VALUE", "kept")
            .stdout(output.try_clone().unwrap())
            .stderr(output)
            .spawn()
            .unwrap();
        let deadline = std::time::Instant::now() + EVENT_WAIT;
        let status = loop {
            if let Some(status) = child.try_wait().unwrap() {
                break status;
            }
            if std::time::Instant::now() >= deadline {
                child.kill().unwrap();
                let reap_deadline = std::time::Instant::now() + EVENT_WAIT;
                while child.try_wait().unwrap().is_none() {
                    assert!(
                        std::time::Instant::now() < reap_deadline,
                        "killed child must exit"
                    );
                    std::thread::sleep(Duration::from_millis(5));
                }
                panic!(
                    "isolated environment child did not exit within 30 seconds: {}",
                    std::fs::read_to_string(&output_path).unwrap()
                );
            }
            std::thread::sleep(Duration::from_millis(5));
        };
        assert!(
            status.success(),
            "isolated child failed: {}",
            std::fs::read_to_string(&output_path).unwrap()
        );
        return;
    }
    tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap().block_on(async {
        let h = Harness::new();
        let mut req = h.req(1,"test -z \"$ATRIUM_CHECKS_ENV_TEST_CHILD\" && test \"$INHERITED_TEST_VALUE\" = kept && test \"$HOME\" = \"$FAKE_HOME\" && test \"$EXPANDED_HOME\" = \"$HOME\"");
        req.config.env.push(("EXPANDED_HOME".into(),"${HOME}".into()));
        h.runner.enqueue(req).unwrap(); passed(&h.done(1).await); tokio::time::timeout(EVENT_WAIT, h.runner.shutdown(Duration::ZERO)).await.expect("shutdown must finish");
    });
}

#[cfg(target_os = "linux")]
#[test]
fn dropped_runtime_terminates_child_and_keeps_recovery_record() {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
    let h = Harness::new();
    runtime.block_on(async {
        h.runner.enqueue(h.req(1, "while :; do :; done")).unwrap();
        h.running(1).await;
    });
    drop(runtime);
    for identity in h.recorder.identities.lock().unwrap().iter() {
        assert!(!is_unreaped(identity), "child must be reaped");
    }
    assert_eq!(
        *h.recorder.events.lock().unwrap(),
        vec!["intent", "confirm"]
    );
    assert_eq!(h.recorder.by_id.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn held_runs_need_wake_and_supersede_even_before_gate_runs() {
    let h = Harness::new();
    *h.sink.decision.lock().unwrap() = Some(StartDecision::Hold);
    for id in [1, 2] {
        let mut req = h.req(id, "true");
        req.trigger = CheckTrigger::AfterTurn {
            thread_id: ThreadId("th_test".into()),
            incarnation: 0,
            turn: id as u32,
        };
        h.runner.enqueue(req).unwrap();
    }
    assert_eq!(
        h.done(1).await.state,
        CheckRunState::Finished {
            outcome: RunOutcome::Superseded {
                by: CheckRunId("run_0000000000000002".into())
            }
        }
    );
    wait_until(|| h.sink.events.lock().unwrap().iter().any(|e| e == "gate")).await;
    let calls = h
        .sink
        .events
        .lock()
        .unwrap()
        .iter()
        .filter(|e| e.as_str() == "gate")
        .count();
    h.runner.enqueue(h.req(3, "true")).unwrap();
    wait_until(|| {
        h.sink
            .events
            .lock()
            .unwrap()
            .iter()
            .filter(|e| e.as_str() == "gate")
            .count()
            > calls
    })
    .await;
    assert_eq!(
        h.sink
            .events
            .lock()
            .unwrap()
            .iter()
            .filter(|e| e.as_str() == "gate")
            .count(),
        calls + 1
    );
    *h.sink.decision.lock().unwrap() = None;
    h.runner.wake();
    passed(&h.done(2).await);
    passed(&h.done(3).await);
    tokio::time::timeout(EVENT_WAIT, h.runner.shutdown(Duration::ZERO))
        .await
        .expect("shutdown must finish");
}

#[tokio::test]
async fn natural_leader_exit_kills_remaining_group_members() {
    let h = Harness::new();
    h.runner
        .enqueue(h.req(1, "sleep 30 & printf '%s' $!"))
        .unwrap();
    let row = h.done(1).await;
    let pid = String::from_utf8(h.sink.output.lock().unwrap().clone()).unwrap();
    assert!(!h.still_runs(&pid), "descendant still running");
    match row.cleanup.unwrap() {
        Cleanup::Verified => assert_eq!(h.recorder.events.lock().unwrap().last().unwrap(), "clear"),
        Cleanup::Unverified => assert_eq!(
            h.recorder.events.lock().unwrap().last().unwrap(),
            "unverified"
        ),
    }
    tokio::time::timeout(EVENT_WAIT, h.runner.shutdown(Duration::ZERO))
        .await
        .expect("shutdown must finish");
}

#[tokio::test]
async fn slot_modes_marker_symlinks_and_foreign_ownership() {
    use std::os::unix::fs::{MetadataExt, PermissionsExt, symlink};
    let h = Harness::new();
    h.runner.enqueue(h.req(1, "true")).unwrap();
    passed(&h.done(1).await);
    let slot = h.slot(0);
    assert_eq!(
        std::fs::metadata(&slot).unwrap().permissions().mode() & 0o777,
        0o700
    );
    let marker = slot.join(".atrium-slot");
    let target = h.temp.0.join("marker-target");
    std::fs::rename(&marker, &target).unwrap();
    symlink(&target, &marker).unwrap();
    h.runner.enqueue(h.req(2, "touch MUST_NOT_RUN")).unwrap();
    assert!(matches!(
        h.done(2).await.state,
        CheckRunState::Finished {
            outcome: RunOutcome::Error { .. }
        }
    ));
    std::fs::remove_file(&marker).unwrap();
    std::fs::rename(&target, &marker).unwrap();
    // Exercise a real foreign owner when running with chown authority. The
    // portable metadata validation also has a deterministic unit test.
    let uid = std::fs::metadata(&slot).unwrap().uid();
    if std::os::unix::fs::chown(&slot, Some(uid.wrapping_add(1)), None).is_ok() {
        h.runner.enqueue(h.req(3, "touch MUST_NOT_RUN")).unwrap();
        assert!(matches!(
            h.done(3).await.state,
            CheckRunState::Finished {
                outcome: RunOutcome::Error { .. }
            }
        ));
        std::os::unix::fs::chown(&slot, Some(uid), None).unwrap();
    }
    assert!(!h.temp.0.join("MUST_NOT_RUN").exists());
    tokio::time::timeout(EVENT_WAIT, h.runner.shutdown(Duration::ZERO))
        .await
        .expect("shutdown must finish");
}
fn scenario(which: &str) {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap()
        .block_on(scenario_async(which));
}
async fn scenario_async(which: &str) {
    let h = Harness::new();
    match which {
        "environment" => {
            let mut req = h.req(1,"test -z \"$(cat)\" && test \"$OK\" = \"$ATRIUM_ROOT/$ATRIUM_WORKTREE/$ATRIUM_SHARED_DIR\" && test -d \"$ATRIUM_SHARED_DIR\" && printf out && printf err >&2");
            req.config.env.push((
                "OK".into(),
                "${ATRIUM_ROOT}/${ATRIUM_WORKTREE}/${ATRIUM_SHARED_DIR}".into(),
            ));
            h.runner.enqueue(req).unwrap();
            passed(&h.done(1).await);
            assert_eq!(*h.sink.output.lock().unwrap(), b"outerr");
        }
        "cancel" => {
            let mut req = h.req(1, "trap '' TERM; printf ready; while :; do :; done");
            req.config.prepare = Some(req.config.checks[0].clone());
            let id = req.run_id.clone();
            h.runner.enqueue(req).unwrap();
            h.running(1).await;
            assert!(h.runner.cancel(&id));
            let row = h.done(1).await;
            assert_eq!(row.results[0].status, CheckStatus::Cancelled);
            assert_eq!(row.results[1].status, CheckStatus::Skipped);
            assert_eq!(row.cleanup, Some(Cleanup::Verified));
        }
        "timeout" => {
            let trying = tokio::time::Instant::now();
            let mut timeout_s = 3;
            for id in 1.. {
                h.sink.output.lock().unwrap().clear();
                let mut req = h.req(
                    id,
                    "trap 'printf term-received' TERM; printf ready; while :; do :; done",
                );
                req.config.checks[0].timeout_s = timeout_s;
                h.runner.enqueue(req).unwrap();
                let row = h.done(id).await;
                assert_eq!(row.results[0].status, CheckStatus::TimedOut);
                assert_eq!(row.cleanup, Some(Cleanup::Verified));
                let output = String::from_utf8(h.sink.output.lock().unwrap().clone()).unwrap();
                let grace = h
                    .recorder
                    .grace_after(Duration::from_secs(timeout_s.into()));
                // A slow machine may not have got the shell to its trap, or
                // not started it soon enough: such a run shows nothing.
                if output.starts_with("ready")
                    && let Some(grace) = grace
                {
                    assert!(
                        grace >= CHECK_KILL_GRACE,
                        "killed {grace:?} after its timeout"
                    );
                    assert!(
                        output.contains("term-received"),
                        "no SIGTERM came: {output}"
                    );
                    break;
                }
                assert!(
                    trying.elapsed() < TRYING,
                    "no shell was started quickly and ready within {timeout_s} s: {output:?}, \
                     {grace:?}"
                );
                timeout_s = longer(timeout_s);
            }
        }
        "headtail" => {
            h.runner
                .enqueue(h.req(1, "printf HEAD; head -c 10000000 /dev/zero; printf TAIL"))
                .unwrap();
            let row = h.done(1).await;
            passed(&row);
            assert_eq!(row.results[0].output_bytes, 10_000_008);
            assert_eq!(row.results[0].dropped_bytes, 10_000_008 - 8 * 1024 * 1024);
            let bytes =
                std::fs::read(h.config.data_dir.join("checks/run_0000000000000001/0.log")).unwrap();
            assert_eq!(bytes.len(), 8 * 1024 * 1024);
            assert!(bytes.starts_with(b"HEAD"));
            assert!(bytes.ends_with(b"TAIL"));
        }
        "logmode" | "disk" => {
            use std::os::unix::fs::{PermissionsExt, symlink};
            if which == "disk" {
                let dir = h.config.data_dir.join("checks/run_0000000000000001");
                std::fs::create_dir_all(&dir).unwrap();
                symlink("/dev/full", dir.join("0.log")).unwrap();
            }
            h.runner.enqueue(h.req(1, "printf output")).unwrap();
            let row = h.done(1).await;
            passed(&row);
            assert_eq!(row.results[0].log_error, which == "disk");
            if which == "logmode" {
                assert_eq!(
                    std::fs::metadata(h.config.data_dir.join("checks/run_0000000000000001/0.log"))
                        .unwrap()
                        .permissions()
                        .mode()
                        & 0o777,
                    0o600
                );
            }
        }
        "prepare" | "snapshot" | "order" | "recorder" => {
            let mut req = h.req(1, "printf check");
            if which == "prepare" {
                req.config.prepare = Some(CheckDef {
                    name: "prepare".into(),
                    command: "printf prepare".into(),
                    timeout_s: 60,
                });
            }
            if which == "snapshot" {
                std::fs::write(h.temp.0.join("atrium.toml"), "[checks]\ntest = 'exit 99'").unwrap();
            }
            h.runner.enqueue(req).unwrap();
            let row = h.done(1).await;
            passed(&row);
            if which == "prepare" {
                assert_eq!(row.results[0].name, "prepare");
                assert_eq!(*h.sink.output.lock().unwrap(), b"preparecheck");
            }
            if which == "order" {
                assert_eq!(
                    *h.sink.events.lock().unwrap(),
                    [
                        "gate",
                        "fingerprint",
                        "running",
                        "check-running",
                        "output",
                        "check-done",
                        "fingerprint",
                        "finished"
                    ]
                );
            }
            if which == "recorder" {
                assert_eq!(
                    *h.recorder.events.lock().unwrap(),
                    ["intent", "confirm", "clear"]
                );
                assert_eq!(row.cleanup, Some(Cleanup::Verified));
            }
        }
        "marker" | "symlink" => {
            let slot = h.slot(0);
            std::fs::create_dir_all(slot.parent().unwrap()).unwrap();
            if which == "marker" {
                std::fs::create_dir(&slot).unwrap();
                std::fs::write(slot.join(".atrium-slot"), "wrong").unwrap();
            } else {
                std::os::unix::fs::symlink(&h.temp.0, &slot).unwrap();
            }
            h.runner.enqueue(h.req(1, "touch MUST_NOT_RUN")).unwrap();
            let row = h.done(1).await;
            assert!(matches!(
                row.state,
                CheckRunState::Finished {
                    outcome: RunOutcome::Error { .. }
                }
            ));
            assert!(!h.temp.0.join("MUST_NOT_RUN").exists());
        }
        "gate" => {
            *h.sink.decision.lock().unwrap() = Some(StartDecision::Hold);
            h.runner.enqueue(h.req(1, "true")).unwrap();
            wait_until(|| h.sink.events.lock().unwrap().iter().any(|e| e == "gate")).await;
            assert!(h.sink.rows.lock().unwrap().is_empty());
            *h.sink.decision.lock().unwrap() = Some(StartDecision::Reject {
                message: "é".repeat(300),
            });
            h.runner.wake();
            let row = h.done(1).await;
            let CheckRunState::Finished {
                outcome: RunOutcome::Error { message },
            } = row.state
            else {
                panic!()
            };
            assert!(message.len() <= 256);
            assert!(message.ends_with('…'));
        }
        "fingerprint" => {
            for (id, before, after, wanted) in [
                (1, Ok("a".into()), Ok("b".into()), Some(true)),
                (2, Err("fail".into()), Ok("b".into()), None),
                (3, Ok("a".into()), Err("fail".into()), None),
                (4, Ok("a".into()), Ok("a".into()), Some(false)),
            ] {
                *h.sink.fingerprints.lock().unwrap() = VecDeque::from([before, after]);
                h.runner.enqueue(h.req(id, "true")).unwrap();
                assert_eq!(h.done(id).await.changed_during_run, wanted);
            }
        }
        "store" => {
            *h.sink.fail.lock().unwrap() = Some(2);
            let mut req = h.req(1, "true");
            req.config.checks.push(CheckDef {
                name: "later".into(),
                command: "touch MUST_NOT_RUN".into(),
                timeout_s: 60,
            });
            h.runner.enqueue(req).unwrap();
            h.running(1).await;
            wait_until(|| h.sink.failed.load(std::sync::atomic::Ordering::SeqCst)).await;
            h.runner.enqueue(h.req(2, "printf next")).unwrap();
            tokio::task::yield_now().await;
            assert_eq!(h.recorder.identities.lock().unwrap().len(), 1);
            assert_eq!(h.sink.rows.lock().unwrap().len(), 2);
            assert!(!h.temp.0.join("MUST_NOT_RUN").exists());
            *h.sink.fail.lock().unwrap() = None;
            h.runner.wake();
            passed(&h.done(2).await);
        }
        "manual" | "supersede" => {
            h.runner
                .enqueue(h.req(1, "while [ ! -e release ]; do sleep 0.01; done"))
                .unwrap();
            h.running(1).await;
            for id in [2, 3] {
                let mut req = h.req(id, "true");
                if which == "supersede" {
                    req.trigger = CheckTrigger::AfterTurn {
                        thread_id: ThreadId("th_test".into()),
                        incarnation: 0,
                        turn: id as u32,
                    };
                }
                h.runner.enqueue(req).unwrap();
            }
            std::fs::write(h.temp.0.join("release"), b"").unwrap();
            let second = h.done(2).await;
            passed(&h.done(3).await);
            if which == "manual" {
                passed(&second);
                let rows = h.sink.rows.lock().unwrap();
                let ids: Vec<_> = rows
                    .iter()
                    .filter(|r| matches!(r.state, CheckRunState::Finished { .. }))
                    .map(|r| r.seq)
                    .collect();
                assert_eq!(ids, vec![1, 2, 3]);
            } else {
                assert_eq!(
                    second.state,
                    CheckRunState::Finished {
                        outcome: RunOutcome::Superseded {
                            by: CheckRunId("run_0000000000000003".into())
                        }
                    }
                );
            }
        }
        "resize" => {
            h.runner.set_slots(&WorkspaceId("ws_test".into()), 2);
            h.runner
                .enqueue(h.req(1, "while [ ! -e release ]; do sleep 0.01; done"))
                .unwrap();
            h.running(1).await;
            h.runner.enqueue(h.req(2, "true")).unwrap();
            h.running(2).await;
            h.runner.set_slots(&WorkspaceId("ws_test".into()), 1);
            h.runner.enqueue(h.req(3, "true")).unwrap();
            passed(&h.done(2).await);
            tokio::task::yield_now().await;
            assert_eq!(h.recorder.identities.lock().unwrap().len(), 2);
            std::fs::write(h.temp.0.join("release"), b"").unwrap();
            passed(&h.done(3).await);
            assert_eq!(h.done(3).await.slot, Some(0));
            assert!(h.slot(1).is_dir());
        }
        "two" => {
            let data = h.temp.0.join("other-data");
            std::fs::create_dir(&data).unwrap();
            let sink = Arc::new(Sink::default());
            let other = Runner::new(
                RunnerConfig {
                    data_dir: data.clone(),
                    slots_root: h.config.slots_root.clone(),
                },
                sink.clone(),
                Arc::new(Recorder::default()),
            );
            h.runner.enqueue(h.req(1, "printf first")).unwrap();
            other.enqueue(h.req(1, "printf second")).unwrap();
            passed(&h.done(1).await);
            tokio::time::timeout(EVENT_WAIT, async {
                loop {
                    let finished = sink
                        .rows
                        .lock()
                        .unwrap()
                        .iter()
                        .find(|r| matches!(r.state, CheckRunState::Finished { .. }))
                        .cloned();
                    if let Some(row) = finished {
                        passed(&row);
                        break;
                    }
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
            })
            .await
            .expect("second runner completes independently");
            tokio::time::timeout(EVENT_WAIT, other.shutdown(Duration::from_secs(1)))
                .await
                .expect("shutdown must finish");
            assert_eq!(
                std::fs::read(data.join("checks/run_0000000000000001/0.log")).unwrap(),
                b"second"
            );
            assert_eq!(*h.sink.output.lock().unwrap(), b"first");
            assert_eq!(std::fs::read_dir(&h.config.slots_root).unwrap().count(), 2);
        }
        _ => unreachable!(),
    }
    tokio::time::timeout(EVENT_WAIT, h.runner.shutdown(Duration::from_secs(1)))
        .await
        .expect("shutdown must finish");
}
