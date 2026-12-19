//! What a socket can't reach: the files of the logs, and the output that
//! M2S1-07b streams.
use std::collections::HashSet;
use std::ffi::OsStr;
use std::fs;
use std::os::unix::fs::symlink;

use atrium_protocol::limits::{MAX_STREAM_QUEUE_BYTES, STREAM_FRAME_BYTES};
use tokio::sync::broadcast::error::TryRecvError;

use super::logs::{Live, remove, sweep};
use super::*;

fn id(n: u32) -> String {
    format!("run_{n:016x}")
}

#[test]
fn the_sweep_removes_only_unknown_runs_and_follows_no_link() {
    let temp = tempfile::tempdir().unwrap();
    let base = temp.path().join("checks");
    let nothing = HashSet::new();
    sweep(&base, &nothing).unwrap();
    let outside = temp.path().join("outside");
    fs::create_dir(&outside).unwrap();
    fs::write(outside.join("0.log"), "keep").unwrap();
    for name in [&id(1), &id(2), "notes", "run_1"] {
        fs::create_dir_all(base.join(name)).unwrap();
        fs::write(base.join(name).join("0.log"), "log").unwrap();
    }
    symlink(&outside, base.join(id(1)).join("link")).unwrap();
    symlink(&outside, base.join(id(3))).unwrap();
    sweep(&base, &HashSet::from([CheckRunId(id(2))])).unwrap();
    let mut left: Vec<_> = fs::read_dir(&base)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    left.sort();
    assert_eq!(left, ["notes".to_owned(), id(2), "run_1".to_owned()]);
    assert_eq!(fs::read(outside.join("0.log")).unwrap(), b"keep");

    remove(&base, OsStr::new("..")).unwrap();
    remove(&base, OsStr::new(&id(9))).unwrap();
    assert!(outside.exists());

    // `checks` itself is a link: nothing behind it is touched.
    let linked = temp.path().join("linked");
    symlink(&base, &linked).unwrap();
    assert!(sweep(&linked, &nothing).is_err());
    assert!(remove(&linked, OsStr::new(&id(2))).is_err());
    assert!(base.join(id(2)).exists());
}

fn run(statuses: &[CheckStatus]) -> CheckRunSummary {
    CheckRunSummary {
        run_id: CheckRunId(id(1)),
        seq: 1,
        workspace_id: WorkspaceId("ws_0000000000000001".into()),
        worktree_id: WorktreeId("wt_0000000000000001".into()),
        thread_id: None,
        trigger: CheckTrigger::Manual,
        state: CheckRunState::Running { position: 0 },
        results: statuses
            .iter()
            .map(|status| CheckResult {
                name: "check".into(),
                status: status.clone(),
                duration_ms: None,
                output_bytes: 0,
                dropped_bytes: 0,
                log_error: false,
            })
            .collect(),
        complete: true,
        config_sha256: "0".repeat(64),
        slot: Some(0),
        changed_during_run: None,
        cleanup: None,
        queued_at_ms: 1,
        started_at_ms: Some(1),
        finished_at_ms: None,
    }
}

#[test]
fn live_output_is_one_checks_bounded_and_closed_at_its_end() {
    use CheckStatus::*;
    let live = Live::default();
    let first = run(&[Running, Pending]);
    live.follow(&first);
    live.push(&first.run_id, 0, b"before anybody follows");
    let mut output = live.subscribe(&first.run_id, 0).expect("it runs");
    assert!(live.subscribe(&first.run_id, 1).is_none());
    live.push(&first.run_id, 0, &vec![b'x'; STREAM_FRAME_BYTES + 1]);
    live.push(&first.run_id, 1, b"another check's");
    assert_eq!(output.try_recv().unwrap().len(), STREAM_FRAME_BYTES);
    assert_eq!(output.try_recv().unwrap().len(), 1);
    assert_eq!(output.try_recv(), Err(TryRecvError::Empty));

    live.push(&first.run_id, 0, b"last");
    live.follow(&run(&[Passed, Running]));
    // What was sent is still delivered, then the stream ends.
    assert_eq!(&output.try_recv().unwrap()[..], b"last");
    assert_eq!(output.try_recv(), Err(TryRecvError::Closed));

    let mut slow = live.subscribe(&first.run_id, 1).expect("it runs");
    for _ in 0..=MAX_STREAM_QUEUE_BYTES / STREAM_FRAME_BYTES {
        live.push(&first.run_id, 1, &[0; STREAM_FRAME_BYTES]);
    }
    assert!(matches!(slow.try_recv(), Err(TryRecvError::Lagged(_))));

    live.follow(&interrupted(run(&[Passed, Running])));
    assert!(live.subscribe(&first.run_id, 1).is_none());
}

#[test]
fn an_interrupted_run_claims_no_result_it_didnt_have() {
    use CheckStatus::*;
    let run = interrupted(run(&[Passed, Running, Pending]));
    let statuses: Vec<_> = run.results.into_iter().map(|result| result.status).collect();
    assert_eq!(statuses, [Passed, Cancelled, Skipped]);
    assert_eq!(
        run.state,
        CheckRunState::Finished {
            outcome: RunOutcome::Interrupted
        }
    );
    assert!(run.finished_at_ms.is_some());
}
