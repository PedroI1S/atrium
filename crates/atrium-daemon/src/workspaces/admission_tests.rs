//! Which processes may start while the daemon drains and stops
//! (`blocks::Recorder`), with the real daemon, server loop and store.
use std::collections::HashSet;
use std::sync::OnceLock;
use std::sync::atomic::AtomicU8;

use super::*;
use crate::checks::tests::STOPS;
use crate::{Daemon, git_ops};
use atrium_core::*;
use atrium_host::BoxFuture;
use atrium_host::lifecycle::Paths;
use atrium_host::supervise::{ProcessId, ProcessIdentity, ProcessOwner, ProcessRecorder};
use atrium_protocol::checks::{CheckRunId, CheckRunSummary};
use atrium_protocol::git::GitOpSummary;
use atrium_protocol::terminal::TerminalId;

/// Passes everything on. Armed, the daemon is told to drain right after an
/// intent was stored, and the row can't be deleted.
struct Rows {
    store: Arc<dyn WorkspaceStore>,
    inner: OnceLock<Weak<Inner>>,
    armed: AtomicU8,
}

const DRAIN: u8 = 1;
const DRAIN_AND_FAIL: u8 = 2;

macro_rules! pass_on {
    ($($name:ident($($arg:ident: $of:ty),*) -> $result:ty;)*) => {
        $(fn $name(&self, $($arg: $of),*) -> BoxFuture<'_, StoreResult<$result>> {
            self.store.$name($($arg),*)
        })*
    };
}

impl WorkspaceStore for Rows {
    pass_on! {
        create_workspace(ws: WorkspaceRecord) -> ();
        update_workspace(
            id: &WorkspaceId, name: Option<String>, settings: Option<WorkspaceSettings>
        ) -> WorkspaceRecord;
        add_root(id: &WorkspaceId, root: RootRecord) -> WorkspaceRecord;
        remove_root(id: &WorkspaceId, root: &RootId) -> Vec<PathBuf>;
        remove_workspace(id: &WorkspaceId) -> Vec<PathBuf>;
        set_trusted(root: &RootId, sha256: &str) -> ();
        workspaces() -> Vec<WorkspaceRecord>;
        put_worktree(wt: &WorktreeRecord) -> ();
        remove_worktree_record(id: &WorktreeId) -> Vec<PathBuf>;
        worktrees() -> Vec<WorktreeRecord>;
        insert_run(run: &RunRecord) -> u64;
        update_run(run: &CheckRunSummary) -> ();
        finish_run(run: &CheckRunSummary) -> Vec<PathBuf>;
        runs(worktree: &WorktreeId) -> Vec<CheckRunSummary>;
        open_runs() -> Vec<RunRecord>;
        run_ids() -> HashSet<CheckRunId>;
        put_git_op(op: &GitOpSummary) -> ();
        git_ops() -> Vec<GitOpSummary>;
        put_terminal(t: &TerminalRecord) -> ();
        terminals() -> Vec<TerminalRecord>;
        process_confirm(id: ProcessId, identity: &ProcessIdentity) -> ();
        process_retire_unverified(id: ProcessId, blocks: &[Block]) -> ();
        processes() -> Vec<ProcessRecord>;
        add_block(block: &Block) -> ();
        remove_block(id: &BlockId) -> ();
        blocks() -> Vec<Block>;
    }
    fn process_intent(&self, owner: &ProcessOwner) -> BoxFuture<'_, StoreResult<ProcessId>> {
        let stored = self.store.process_intent(owner);
        Box::pin(async move {
            let id = stored.await?;
            if self.armed.load(Ordering::SeqCst) != 0 {
                let inner = self.inner.get().unwrap().upgrade().unwrap();
                inner.request_stop(false);
            }
            Ok(id)
        })
    }
    fn process_clear(&self, id: ProcessId) -> BoxFuture<'_, StoreResult<()>> {
        if self.armed.load(Ordering::SeqCst) == DRAIN_AND_FAIL {
            return Box::pin(async { Err(io::Error::other("a full disk").into()) });
        }
        self.store.process_clear(id)
    }
}

struct Setup {
    daemon: Daemon,
    rows: Arc<Rows>,
    root: RootId,
    tree: WorktreeId,
    _temp: tempfile::TempDir,
}

async fn setup() -> Setup {
    let temp = tempfile::tempdir_in("/tmp").unwrap();
    let dir = temp.path();
    let paths = Paths {
        runtime_dir: dir.join("run"),
        data_dir: dir.join("data"),
        socket: dir.join("run/d.sock"),
        lock: dir.join("run/lock"),
        store: dir.join("data/db"),
        snapshots_dir: dir.join("data/snapshots"),
        logs_dir: dir.join("data/logs"),
        app_identity: dir.join("data/app"),
    };
    let mut options = Options::new(paths, dir.into());
    options.unit_paths_runner = None;
    let kept = Arc::new(OnceLock::new());
    let keep = kept.clone();
    options.workspaces_wrapper = Some(Arc::new(move |store| {
        let rows = Arc::new(Rows {
            store,
            inner: OnceLock::new(),
            armed: AtomicU8::new(0),
        });
        keep.set(rows.clone()).ok().unwrap();
        rows
    }));
    let daemon = Daemon::start(options).await.unwrap();
    let rows: Arc<Rows> = kept.get().unwrap().clone();
    let inner = &daemon.inner;
    rows.inner.set(Arc::downgrade(inner)).unwrap();
    let root = RootId("rt_0000000000000001".into());
    let tree = WorktreeId("wt_0000000000000001".into());
    let ws = WorkspaceRecord {
        workspace_id: WorkspaceId("ws_0000000000000001".into()),
        name: "example".into(),
        settings: Default::default(),
        roots: vec![RootRecord {
            root_id: root.clone(),
            position: 0,
            path: dir.join("main"),
            common_dir: dir.join("main/.git"),
            trusted_sha256: None,
        }],
        created_ms: 1,
        updated_ms: 1,
    };
    let edit = inner.ws.edit(inner).await.unwrap();
    edit.store().create_workspace(ws.clone()).await.unwrap();
    edit.post(ServerMessage::WorkspaceUpdated {
        workspace: discovery::workspace(&ws),
    });
    edit.post(ServerMessage::WorktreeUpdated {
        worktree: WorktreeSummary {
            worktree_id: tree.clone(),
            workspace_id: ws.workspace_id,
            root_id: root.clone(),
            path: dir.join("main").display().to_string(),
            kind: WorktreeKind::Main,
            branch: None,
            head: None,
            base: None,
            state: WorktreeState::Ready,
            git: None,
            checks: None,
            threads: vec![],
            updated_at_ms: 1,
        },
    });
    drop(edit);
    Setup {
        daemon,
        rows,
        root,
        tree,
        _temp: temp,
    }
}

async fn in_phase(inner: &Inner, phase: Phase) {
    let mut now = inner.phase.subscribe();
    timeout(COMMAND_DEADLINE, now.wait_for(|now| *now == phase))
        .await
        .unwrap()
        .unwrap();
}

#[tokio::test]
async fn the_phase_decides_which_processes_start() {
    let s = setup().await;
    let inner = &s.daemon.inner;
    let op = GitOpId("op_0000000000000001".into());
    let git = |root: Option<&RootId>, op: Option<&GitOpId>| ProcessOwner::Git {
        op: op.cloned(),
        root: root.cloned(),
        worktree: root.map(|_| s.tree.clone()),
        path: "/".into(),
    };
    let scope = WriteScope {
        root: s.root.clone(),
        tree: Some(s.tree.clone()),
    };
    let read = Recorder::new(inner, None);
    // By recorder and owner, whether it starts while the daemon runs, drains
    // and stops. After that nothing does.
    let cases = [
        (
            "a write",
            Recorder::new(inner, Some(scope)),
            git(Some(&s.root), Some(&op)),
            [true, true, true],
        ),
        (
            "a pull request",
            Recorder::for_op(inner, &op),
            git(Some(&s.root), Some(&op)),
            [true, true, false],
        ),
        (
            "a read",
            read.clone(),
            git(Some(&s.root), None),
            [true, true, false],
        ),
        (
            "a check",
            read.clone(),
            ProcessOwner::CheckRun {
                run: CheckRunId("run_0000000000000001".into()),
                worktree: s.tree.clone(),
                slot: 0,
            },
            [true, true, false],
        ),
        (
            "a terminal",
            read.clone(),
            ProcessOwner::Terminal {
                terminal: TerminalId("term_0000000000000001".into()),
                worktree: s.tree.clone(),
            },
            [true, false, false],
        ),
        (
            "a probe",
            read.clone(),
            git(None, None),
            [true, false, false],
        ),
    ];
    let starts = async |expected: [bool; 6]| {
        for ((name, recorder, owner, _), expected) in cases.iter().zip(expected) {
            match recorder.intent(owner).await {
                Ok(id) => {
                    assert!(expected, "{name} started");
                    recorder.clear(id).await;
                }
                Err(message) => {
                    assert!(!expected, "{name}: {message}");
                    assert_eq!(message, "Daemon stopping", "{name}");
                }
            }
        }
        assert!(inner.ws.store.processes().await.unwrap().is_empty());
    };
    // An operation's recorder is for its own processes.
    let other = GitOpId("op_0000000000000002".into());
    for (recorder, op) in [
        (&read, Some(&op)),
        (&cases[1].1, Some(&other)),
        (&cases[1].1, None),
    ] {
        assert!(recorder.intent(&git(Some(&s.root), op)).await.is_err());
    }
    // What the daemon waits for keeps it in each phase.
    let running = git_ops::track(inner, &op.0).unwrap();
    starts(cases.each_ref().map(|c| c.3[0])).await;
    s.daemon.stop(false);
    in_phase(inner, Phase::Draining).await;
    starts(cases.each_ref().map(|c| c.3[1])).await;
    assert!(git_ops::track(inner, &other.0).is_err());
    let until = Instant::now() + COMMAND_DEADLINE;
    let late = RootWrite::acquire(inner, &s.root, None, until).await;
    assert!(matches!(late, Err((ErrorCode::Busy, _))));
    assert_eq!(inner.phase(), Phase::Draining);
    s.daemon.stop(true);
    in_phase(inner, Phase::Stopping).await;
    starts(cases.each_ref().map(|c| c.3[2])).await;
    // `stop_all` cancels it and is over when it ends.
    timeout(COMMAND_DEADLINE, running.cancel.cancelled())
        .await
        .unwrap();
    drop(running);
    timeout(COMMAND_DEADLINE, async {
        while !inner.ws.is_closed() {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    starts([false; 6]).await;
    timeout(STOPS, s.daemon.stopped()).await.unwrap();
}

/// A stop between the first check and the stored intent: nothing starts, and
/// the row goes. If it can't, the daemon stops, for the next start to see it.
#[tokio::test]
async fn an_intent_that_a_stop_overtook_is_rolled_back() {
    let s = setup().await;
    let inner = &s.daemon.inner;
    let _running = git_ops::track(inner, "op_0000000000000001").unwrap();
    let probe = ProcessOwner::Git {
        op: None,
        root: None,
        worktree: None,
        path: "/".into(),
    };
    let recorder = Recorder::new(inner, None);
    s.rows.armed.store(DRAIN, Ordering::SeqCst);
    assert_eq!(
        recorder.intent(&probe).await.unwrap_err(),
        "Daemon stopping"
    );
    assert!(s.rows.processes().await.unwrap().is_empty());
    assert_eq!(inner.phase(), Phase::Draining);

    inner.phase.send_replace(Phase::Running);
    s.rows.armed.store(DRAIN_AND_FAIL, Ordering::SeqCst);
    assert_eq!(
        recorder.intent(&probe).await.unwrap_err(),
        "Daemon stopping"
    );
    assert_eq!(s.rows.processes().await.unwrap().len(), 1);
    assert_eq!(inner.phase(), Phase::Stopping);
    drop(_running);
    timeout(STOPS, s.daemon.stopped()).await.unwrap();
}
