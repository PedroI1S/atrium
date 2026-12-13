//! M2S1-05: store: migration 0002, `WorkspaceStore`, S12, S13, S15 and the
//! task's requirements (contract `docs/contracts/m2-stage1.md` §3.6, §8).

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use atrium_core::store::{Migration, SqliteStore, StoreOptions};
use atrium_core::{Binding, RequestKey, Signal};
use atrium_core::{
    LeafId, NewThread, RootRecord, RunRecord, Store, StoreError, TerminalRecord, WorkspaceRecord,
    WorkspaceStore, WorktreeOp, WorktreeRecord,
};
use atrium_host::supervise::{ProcessIdentity, ProcessOwner};
use atrium_protocol::agent::{
    AgentEvent, AgentEventEnvelope, MessageBody, MessageKind, Provider, RequestOutcome, ToolKind,
    TurnOutcome,
};
use atrium_protocol::checks::{
    CheckDef, CheckResult, CheckRunId, CheckRunState, CheckRunSummary, CheckStatus, CheckTrigger,
    RunConfig, RunOutcome,
};
use atrium_protocol::git::{GitOpId, GitOpKind, GitOpOutcome, GitOpState, GitOpSummary};
use atrium_protocol::limits;
use atrium_protocol::policy::PolicyContext;
use atrium_protocol::policy::Preset;
use atrium_protocol::terminal::{TerminalEnd, TerminalId, TerminalState};
use atrium_protocol::thread::{Cleanup, Location, ThreadId};
use atrium_protocol::workspace::{
    BaseRef, BlockId, BlockKind, BlockedResource, BranchDeletion, RootId, WorkspaceId,
    WorkspaceSettings, WorktreeId, WorktreeKind, WorktreeState,
};

const MIN_FREE: u64 = 1000;
const M1: Migration = Migration {
    version: 1,
    sql: include_str!("../schema/0001_init.sql"),
};
const M2: Migration = Migration {
    version: 2,
    sql: include_str!("../schema/0002_workspaces.sql"),
};

// ---------------------------------------------------------------------------
// Fixtures
// ---------------------------------------------------------------------------

struct Fx {
    dir: tempfile::TempDir,
    free: Arc<AtomicU64>,
}

impl Fx {
    fn new() -> Self {
        Self {
            dir: tempfile::tempdir().unwrap(),
            free: Arc::new(AtomicU64::new(u64::MAX / 2)),
        }
    }
    fn db(&self) -> PathBuf {
        self.dir.path().join("atrium.db")
    }
    /// Where the store puts check logs (`<data_dir>/checks`).
    fn checks_dir(&self) -> PathBuf {
        self.dir.path().canonicalize().unwrap().join("checks")
    }
    fn options(&self) -> StoreOptions {
        let free = self.free.clone();
        StoreOptions {
            free_space: Arc::new(move || free.load(Ordering::SeqCst)),
            min_free_disk_bytes: MIN_FREE,
            ..StoreOptions::default()
        }
    }
    async fn open(&self) -> SqliteStore {
        SqliteStore::open(&self.db(), self.options()).await.unwrap()
    }
    fn full(&self) {
        self.free.store(0, Ordering::SeqCst);
    }
    fn roomy(&self) {
        self.free.store(u64::MAX / 2, Ordering::SeqCst);
    }
}

fn root_rec(id: &str, position: u32, path: &str) -> RootRecord {
    RootRecord {
        root_id: RootId(id.into()),
        position,
        path: PathBuf::from(path),
        common_dir: PathBuf::from(format!("{path}/.git")),
        trusted_sha256: None,
    }
}

fn ws_rec(id: &str, roots: Vec<RootRecord>) -> WorkspaceRecord {
    WorkspaceRecord {
        workspace_id: WorkspaceId(id.into()),
        name: format!("name of {id}"),
        settings: WorkspaceSettings::default(),
        roots,
        created_ms: 1_000,
        updated_ms: 1_000,
    }
}

fn wt_rec(id: &str, root: &str, path: &str) -> WorktreeRecord {
    WorktreeRecord {
        worktree_id: WorktreeId(id.into()),
        root_id: RootId(root.into()),
        path: PathBuf::from(path),
        kind: WorktreeKind::Owned,
        branch: Some(format!("atrium/{id}")),
        base: Some(BaseRef {
            name: "main".into(),
            commit: "a".repeat(40),
        }),
        leaf: Some(LeafId { dev: 7, ino: 99 }),
        state: WorktreeState::Ready,
        op: None,
        verdict_seq: 0,
        created_ms: 2_000,
        updated_ms: 2_000,
    }
}

fn run_id(n: u32) -> CheckRunId {
    CheckRunId(format!("run_{n:016x}"))
}

fn config() -> RunConfig {
    RunConfig {
        sha256: "c".repeat(64),
        checks: vec![CheckDef {
            name: "test".into(),
            command: "cargo test".into(),
            timeout_s: 60,
        }],
        prepare: None,
        fail_fast: true,
        env: vec![("A".into(), "b".into())],
    }
}

fn run_rec(n: u32, worktree: &str, trigger: CheckTrigger) -> RunRecord {
    RunRecord {
        summary: CheckRunSummary {
            run_id: run_id(n),
            seq: 0,
            workspace_id: WorkspaceId("ws_1".into()),
            worktree_id: WorktreeId(worktree.into()),
            thread_id: match &trigger {
                CheckTrigger::AfterTurn { thread_id, .. } => Some(thread_id.clone()),
                CheckTrigger::Manual => None,
            },
            trigger,
            state: CheckRunState::Queued,
            results: vec![CheckResult {
                name: "test".into(),
                status: CheckStatus::Pending,
                duration_ms: None,
                output_bytes: 0,
                dropped_bytes: 0,
                log_error: false,
            }],
            complete: false,
            config_sha256: "c".repeat(64),
            slot: None,
            changed_during_run: None,
            cleanup: None,
            queued_at_ms: 3_000 + n as u64,
            started_at_ms: None,
            finished_at_ms: None,
        },
        config: config(),
        selected: vec!["test".into()],
    }
}

fn after_turn(thread: &ThreadId, incarnation: u32, turn: u32) -> CheckTrigger {
    CheckTrigger::AfterTurn {
        thread_id: thread.clone(),
        incarnation,
        turn,
    }
}

/// `run` ended with `outcome`; `complete` as given.
fn ended(run: &RunRecord, outcome: RunOutcome, complete: bool) -> CheckRunSummary {
    let mut s = run.summary.clone();
    s.state = CheckRunState::Finished { outcome };
    s.complete = complete;
    s.started_at_ms = Some(4_000);
    s.finished_at_ms = Some(5_000);
    s.slot = Some(0);
    s.changed_during_run = Some(false);
    s.cleanup = Some(Cleanup::Verified);
    s.results[0].status = CheckStatus::Passed;
    s.results[0].duration_ms = Some(10);
    s
}

fn passed(run: &RunRecord) -> CheckRunSummary {
    ended(run, RunOutcome::Passed, true)
}

fn failed(run: &RunRecord) -> CheckRunSummary {
    ended(run, RunOutcome::Failed, true)
}

/// A workspace `ws_1` with root `rt_1` and worktree `wt_1`.
async fn seed(store: &SqliteStore) -> (WorkspaceId, RootId, WorktreeId) {
    let ws = store.workspaces();
    ws.create_workspace(ws_rec("ws_1", vec![root_rec("rt_1", 0, "/w/main")]))
        .await
        .unwrap();
    ws.put_worktree(&wt_rec("wt_1", "rt_1", "/w/main-wt"))
        .await
        .unwrap();
    (
        WorkspaceId("ws_1".into()),
        RootId("rt_1".into()),
        WorktreeId("wt_1".into()),
    )
}

fn envelope(seq: u64, event: AgentEvent) -> AgentEventEnvelope {
    AgentEventEnvelope {
        incarnation: 0,
        seq,
        at_ms: 10_000 + seq,
        event,
    }
}

/// A thread in worktree `wt_1`, incarnation 1 begun.
async fn thread_in_worktree(store: &SqliteStore) -> (ThreadId, u32) {
    let s = store
        .create_thread(NewThread {
            provider: Provider::Claude,
            model: None,
            effort: None,
            preset: Preset::Normal,
            location: Location::Worktree {
                workspace_id: WorkspaceId("ws_1".into()),
                worktree_id: WorktreeId("wt_1".into()),
            },
            title: "t".into(),
        })
        .await
        .unwrap();
    let inc = store.begin_incarnation(&s.thread_id).await.unwrap();
    (s.thread_id, inc)
}

/// Starts `turn` (events `2*turn-1`, `2*turn` of the thread).
async fn start_turn(store: &SqliteStore, t: &ThreadId, inc: u32, turn: u32) {
    store
        .append(
            t,
            inc,
            vec![envelope(
                2 * turn as u64 - 1,
                AgentEvent::TurnStarted { turn },
            )],
        )
        .await
        .unwrap();
}

async fn complete_turn(store: &SqliteStore, t: &ThreadId, inc: u32, turn: u32) {
    store
        .append(
            t,
            inc,
            vec![envelope(
                2 * turn as u64,
                AgentEvent::TurnCompleted {
                    turn,
                    outcome: TurnOutcome::Completed,
                    usage: None,
                },
            )],
        )
        .await
        .unwrap();
}

/// The thread's provider process exited: its `sessions` row is finished.
async fn end_session(store: &SqliteStore, t: &ThreadId) {
    store
        .signal(t, Signal::Exited { code: Some(0) })
        .await
        .unwrap();
}

async fn flagged(store: &SqliteStore, t: &ThreadId) -> Option<CheckRunId> {
    store.thread(t).await.unwrap().unwrap().checks_failed
}

async fn queue(ws: &Arc<dyn WorkspaceStore>, run: &RunRecord) -> u64 {
    ws.insert_run(run).await.unwrap()
}

fn git_op(id: &str, wt: &str, started: u64, done: bool) -> GitOpSummary {
    GitOpSummary {
        op_id: GitOpId(id.into()),
        worktree_id: WorktreeId(wt.into()),
        kind: GitOpKind::Commit,
        state: if done {
            GitOpState::Finished {
                outcome: GitOpOutcome::Committed {
                    commit: "b".repeat(40),
                },
            }
        } else {
            GitOpState::Running
        },
        started_at_ms: started,
        finished_at_ms: done.then_some(started + 5),
    }
}

fn terminal(id: &str, wt: &str, created: u64, exited: bool) -> TerminalRecord {
    TerminalRecord {
        terminal_id: TerminalId(id.into()),
        worktree_id: WorktreeId(wt.into()),
        thread_id: None,
        state: if exited {
            TerminalState::Exited {
                code: Some(0),
                end: TerminalEnd::ShellExited,
                cleanup: Cleanup::Verified,
            }
        } else {
            TerminalState::Running
        },
        created_ms: created,
    }
}

fn check_owner(run: u32, wt: &str) -> ProcessOwner {
    ProcessOwner::CheckRun {
        run: run_id(run),
        worktree: WorktreeId(wt.into()),
        slot: 0,
    }
}

fn identity() -> ProcessIdentity {
    ProcessIdentity {
        pid: 4242,
        pgid: 4242,
        start_time: 123_456,
        executable: PathBuf::from("/bin/sh"),
    }
}

fn block(id: &str, resource: BlockedResource) -> atrium_protocol::workspace::Block {
    atrium_protocol::workspace::Block {
        block_id: BlockId(id.into()),
        resource,
        kind: BlockKind::CleanupUnverified {
            message: "left a process".into(),
        },
        since_ms: 7_000,
    }
}

fn raw(path: &Path) -> rusqlite::Connection {
    rusqlite::Connection::open(path).unwrap()
}

fn table_exists(c: &rusqlite::Connection, name: &str) -> bool {
    c.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?1)",
        [name],
        |r| r.get(0),
    )
    .unwrap()
}

fn columns(c: &rusqlite::Connection, table: &str) -> Vec<String> {
    let mut stmt = c.prepare(&format!("PRAGMA table_info({table})")).unwrap();
    stmt.query_map([], |r| r.get::<_, String>(1))
        .unwrap()
        .map(Result::unwrap)
        .collect()
}

/// An M1 database with a thread, events and a setting; returns the thread.
async fn m1_database(fx: &Fx) -> ThreadId {
    // Only migration 0001 is applied; the rows are written as M1 wrote them
    // (this build's `create_thread` already fills 0002's columns).
    drop(
        SqliteStore::open_with(&fx.db(), fx.options(), &[M1])
            .await
            .unwrap(),
    );
    let c = raw(&fx.db());
    c.execute(
        "INSERT INTO threads (thread_id, title, provider, model, preset, location, state, \
         incarnation, unread, pending_approvals, pending_questions, archived, created_ms, \
         updated_ms) VALUES ('th-m1', 'from M1', 'codex', 'm', 'home', '{\"type\":\"home\"}', \
         '{\"type\":\"idle\"}', 1, 0, 0, 0, 0, 5, 5)",
        [],
    )
    .unwrap();
    for (seq, ev) in [
        (1, AgentEvent::TurnStarted { turn: 1 }),
        (
            2,
            AgentEvent::TurnCompleted {
                turn: 1,
                outcome: TurnOutcome::Completed,
                usage: None,
            },
        ),
    ] {
        let env = envelope(seq, ev);
        c.execute(
            "INSERT INTO events (thread_id, incarnation, seq, at_ms, kind, payload) \
             VALUES ('th-m1', 1, ?1, ?2, 'turn', ?3)",
            rusqlite::params![
                seq as i64,
                env.at_ms as i64,
                serde_json::to_string(&env).unwrap()
            ],
        )
        .unwrap();
    }
    c.execute(
        "INSERT INTO settings (key, value) VALUES ('k', '{\"a\":1}')",
        [],
    )
    .unwrap();
    ThreadId("th-m1".into())
}

// ---------------------------------------------------------------------------
// Requirement 1: the migration
// ---------------------------------------------------------------------------

/// Requirement 1: from an M1 database with data.
#[tokio::test]
async fn req1_migration_0002_from_m1_database() {
    let fx = Fx::new();
    let thread = m1_database(&fx).await;
    {
        let c = raw(&fx.db());
        assert!(!table_exists(&c, "workspaces"));
        assert!(!columns(&c, "threads").contains(&"worktree_id".to_string()));
    }

    // Reopened with the production list: 0002 applies on top of the data.
    let store = fx.open().await;
    let c = raw(&fx.db());
    for t in [
        "workspaces",
        "roots",
        "worktrees",
        "check_runs",
        "check_results",
        "git_ops",
        "terminals",
        "processes",
        "blocks",
    ] {
        assert!(table_exists(&c, t), "{t}");
    }
    let cols = columns(&c, "threads");
    assert!(cols.contains(&"worktree_id".to_string()));
    assert!(cols.contains(&"checks_failed_run".to_string()));
    assert!(columns(&c, "worktrees").contains(&"verdict_seq".to_string()));
    let versions: Vec<u32> = c
        .prepare("SELECT version FROM schema_migrations ORDER BY version")
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .map(Result::unwrap)
        .collect();
    assert_eq!(versions, vec![1, 2]);

    // The M1 data is intact and reads through the new summary.
    let s = store.thread(&thread).await.unwrap().unwrap();
    assert_eq!(s.title, "from M1");
    assert_eq!(s.location, Location::Home);
    assert_eq!(s.checks_failed, None);
    assert_eq!(
        store.events_after(&thread, None, 100).await.unwrap().len(),
        2
    );
    assert_eq!(store.settings().await.unwrap().len(), 1);
    assert!(store.workspaces().workspaces().await.unwrap().is_empty());

    // And the new tables work on the migrated file.
    seed(&store).await;
    assert_eq!(store.workspaces().workspaces().await.unwrap().len(), 1);
}

/// Requirement 1.
#[tokio::test]
async fn req1_migration_0002_rolls_back_on_failure() {
    let fx = Fx::new();
    let thread = m1_database(&fx).await;
    let before = std::fs::read(fx.db()).unwrap();

    // 0002 with a statement that fails after the DDL ran.
    let broken: &'static str =
        Box::leak(format!("{}\nSELECT no_such_function();\n", M2.sql).into_boxed_str());
    let broken: &'static [Migration] = Box::leak(Box::new([
        M1,
        Migration {
            version: 2,
            sql: broken,
        },
    ]));
    let err = SqliteStore::open_with(&fx.db(), fx.options(), broken)
        .await
        .unwrap_err();
    assert!(
        matches!(err, StoreError::Migration { version: 2, .. }),
        "{err:?}"
    );

    // Nothing of 0002 is left, and the file is as it was.
    assert_eq!(std::fs::read(fx.db()).unwrap(), before);
    {
        let c = raw(&fx.db());
        assert!(!table_exists(&c, "workspaces"));
        assert!(!table_exists(&c, "blocks"));
        assert!(!columns(&c, "threads").contains(&"worktree_id".to_string()));
        let max: u32 = c
            .query_row("SELECT MAX(version) FROM schema_migrations", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(max, 1);
    }

    // The real 0002 then applies cleanly.
    let store = fx.open().await;
    assert_eq!(
        store.thread(&thread).await.unwrap().unwrap().title,
        "from M1"
    );
}

// ---------------------------------------------------------------------------
// Requirement 2: round trips
// ---------------------------------------------------------------------------

/// Requirement 2: create, update, add and remove roots, list; `Busy` on a duplicate root path.
#[tokio::test]
async fn req2_workspace_and_root_round_trip() {
    let fx = Fx::new();
    let store = fx.open().await;
    let ws = store.workspaces();
    let mut rec = ws_rec(
        "ws_1",
        vec![root_rec("rt_1", 0, "/w/a"), root_rec("rt_2", 1, "/w/b")],
    );
    rec.roots[1].trusted_sha256 = Some("d".repeat(64));
    ws.create_workspace(rec.clone()).await.unwrap();
    assert_eq!(ws.workspaces().await.unwrap(), vec![rec.clone()]);

    // Update: name only, then settings only.
    let upd = ws
        .update_workspace(&rec.workspace_id, Some("renamed".into()), None)
        .await
        .unwrap();
    assert_eq!(upd.name, "renamed");
    assert_eq!(upd.settings, rec.settings);
    assert!(upd.updated_ms > rec.updated_ms);
    let settings = WorkspaceSettings {
        default_preset: Preset::Trusted,
        auto_checks: true,
        runner_slots: 3,
        notify_checks_failed: false,
    };
    let upd = ws
        .update_workspace(&rec.workspace_id, None, Some(settings.clone()))
        .await
        .unwrap();
    assert_eq!((upd.name.as_str(), &upd.settings), ("renamed", &settings));
    assert_eq!(ws.workspaces().await.unwrap(), vec![upd.clone()]);

    // Add a root; trust one.
    let added = ws
        .add_root(&rec.workspace_id, root_rec("rt_3", 2, "/w/c"))
        .await
        .unwrap();
    assert_eq!(added.roots.len(), 3);
    ws.set_trusted(&RootId("rt_3".into()), &"e".repeat(64))
        .await
        .unwrap();
    let listed = &ws.workspaces().await.unwrap()[0];
    assert_eq!(listed.roots[2].trusted_sha256, Some("e".repeat(64)));
    assert_eq!(listed.roots[1].trusted_sha256, Some("d".repeat(64)));
    assert!(ws.set_trusted(&RootId("nope".into()), "x").await.is_err());

    // A duplicate root path is Busy, inside a workspace and across two.
    let err = ws
        .add_root(&rec.workspace_id, root_rec("rt_4", 3, "/w/a"))
        .await
        .unwrap_err();
    assert!(matches!(err, StoreError::Busy(_)), "{err:?}");
    let err = ws
        .create_workspace(ws_rec("ws_2", vec![root_rec("rt_5", 0, "/w/b")]))
        .await
        .unwrap_err();
    assert!(matches!(err, StoreError::Busy(_)), "{err:?}");
    // The failed create left nothing of ws_2.
    assert_eq!(ws.workspaces().await.unwrap().len(), 1);

    // At most MAX_ROOTS_PER_WORKSPACE roots.
    ws.add_root(&rec.workspace_id, root_rec("rt_6", 3, "/w/d"))
        .await
        .unwrap();
    assert_eq!(limits::MAX_ROOTS_PER_WORKSPACE, 4);
    let err = ws
        .add_root(&rec.workspace_id, root_rec("rt_7", 4, "/w/e"))
        .await
        .unwrap_err();
    assert!(matches!(err, StoreError::Busy(_)), "{err:?}");

    // Remove a root, then the workspace.
    assert!(
        ws.remove_root(&rec.workspace_id, &RootId("rt_2".into()))
            .await
            .unwrap()
            .is_empty()
    );
    let ids: Vec<_> = ws.workspaces().await.unwrap()[0]
        .roots
        .iter()
        .map(|r| r.root_id.0.clone())
        .collect();
    assert_eq!(ids, ["rt_1", "rt_3", "rt_6"]);
    // The removed root's path is free again.
    ws.add_root(&rec.workspace_id, root_rec("rt_8", 1, "/w/b"))
        .await
        .unwrap();
    ws.remove_workspace(&rec.workspace_id).await.unwrap();
    assert!(ws.workspaces().await.unwrap().is_empty());
    assert!(ws.remove_workspace(&rec.workspace_id).await.is_err());
    assert!(
        ws.update_workspace(&rec.workspace_id, None, None)
            .await
            .is_err()
    );
}

/// Requirement 2: upsert, state changes, `verdict_seq`, removal.
#[tokio::test]
async fn req2_worktree_records_round_trip() {
    let fx = Fx::new();
    let store = fx.open().await;
    let (_, _, wt_id) = seed(&store).await;
    let ws = store.workspaces();

    let mut rec = wt_rec("wt_1", "rt_1", "/w/main-wt");
    assert_eq!(ws.worktrees().await.unwrap(), vec![rec.clone()]);

    // A non-UTF-8 path and the largest device and inode numbers round-trip.
    let mut odd = wt_rec("wt_2", "rt_1", "/w/x");
    odd.path = PathBuf::from(
        <std::ffi::OsString as std::os::unix::ffi::OsStringExt>::from_vec(
            b"/w/\xff\xfe-wt".to_vec(),
        ),
    );
    odd.leaf = Some(LeafId {
        dev: u64::MAX,
        ino: 1 << 63,
    });
    odd.kind = WorktreeKind::Discovered;
    odd.branch = None;
    odd.base = None;
    odd.state = WorktreeState::Failed {
        message: "boom".into(),
    };
    odd.op = Some(WorktreeOp::Remove {
        discard_changes: true,
        branch: BranchDeletion::IfMerged,
        branch_tip: Some("f".repeat(40)),
    });
    ws.put_worktree(&odd).await.unwrap();
    let all = ws.worktrees().await.unwrap();
    assert_eq!(all.len(), 2);
    assert_eq!(all[1], odd);

    // Replace: state and op change, the id stays.
    rec.state = WorktreeState::Creating;
    rec.op = Some(WorktreeOp::Create {
        branch: "atrium/wt_1".into(),
        branch_created: true,
        base_commit: "a".repeat(40),
    });
    rec.updated_ms = 9_000;
    ws.put_worktree(&rec).await.unwrap();
    let got = &ws.worktrees().await.unwrap()[0];
    assert_eq!(got, &rec);
    rec.state = WorktreeState::Ready;
    rec.op = None;
    ws.put_worktree(&rec).await.unwrap();
    assert_eq!(&ws.worktrees().await.unwrap()[0], &rec);

    // `verdict_seq` is only ever moved by `finish_run`: a put can't set it
    // or lower it, and a replace keeps the first `created_ms`.
    let mut forged = rec.clone();
    forged.verdict_seq = 77;
    forged.created_ms = 1;
    ws.put_worktree(&forged).await.unwrap();
    assert_eq!(ws.worktrees().await.unwrap()[0].verdict_seq, 0);
    assert_eq!(ws.worktrees().await.unwrap()[0].created_ms, rec.created_ms);
    let run = run_rec(1, "wt_1", CheckTrigger::Manual);
    let seq = queue(&ws, &run).await;
    ws.finish_run(&passed(&run)).await.unwrap();
    assert_eq!(ws.worktrees().await.unwrap()[0].verdict_seq, seq);
    ws.put_worktree(&forged).await.unwrap();
    assert_eq!(ws.worktrees().await.unwrap()[0].verdict_seq, seq);

    // Removal returns the log dirs of its runs and drops the row.
    let dirs = ws.remove_worktree_record(&wt_id).await.unwrap();
    assert_eq!(dirs, vec![fx.checks_dir().join(run_id(1).0)]);
    let left: Vec<_> = ws
        .worktrees()
        .await
        .unwrap()
        .into_iter()
        .map(|w| w.worktree_id.0)
        .collect();
    assert_eq!(left, ["wt_2"]);
    assert!(ws.runs(&wt_id).await.unwrap().is_empty());
    assert!(ws.remove_worktree_record(&wt_id).await.is_err());
}

/// Requirement 2: enqueue (`seq`), start, results, finish, list per worktree.
#[tokio::test]
async fn req2_runs_and_results_round_trip() {
    let fx = Fx::new();
    let store = fx.open().await;
    let (_, _, wt) = seed(&store).await;
    let ws = store.workspaces();
    ws.put_worktree(&wt_rec("wt_2", "rt_1", "/w/other"))
        .await
        .unwrap();

    let a = run_rec(1, "wt_1", CheckTrigger::Manual);
    let b = run_rec(2, "wt_1", CheckTrigger::Manual);
    let other = run_rec(3, "wt_2", CheckTrigger::Manual);
    let seq_a = queue(&ws, &a).await;
    let seq_b = queue(&ws, &b).await;
    let seq_o = queue(&ws, &other).await;
    assert!(seq_a < seq_b && seq_b < seq_o);

    // Queued runs come back whole, oldest first.
    let open = ws.open_runs().await.unwrap();
    assert_eq!(open.len(), 3);
    assert_eq!(open[0].config, a.config);
    assert_eq!(open[0].selected, a.selected);
    assert_eq!(open[0].summary.seq, seq_a);
    assert_eq!(open[0].summary.state, CheckRunState::Queued);
    assert_eq!(
        ws.run_ids().await.unwrap(),
        [run_id(1), run_id(2), run_id(3)].into_iter().collect()
    );

    // Start run a: slot, state, a running result.
    let mut running = a.summary.clone();
    running.state = CheckRunState::Running { position: 0 };
    running.slot = Some(1);
    running.started_at_ms = Some(4_000);
    running.results[0].status = CheckStatus::Running;
    ws.update_run(&running).await.unwrap();
    let got = ws.runs(&wt).await.unwrap();
    assert_eq!(got.len(), 2);
    // Newest first, with the stored `seq`.
    assert_eq!(got[0].run_id, run_id(2));
    assert_eq!(got[1].seq, seq_a);
    assert_eq!(got[1].state, CheckRunState::Running { position: 0 });
    assert_eq!(got[1].slot, Some(1));
    assert_eq!(got[1].results[0].status, CheckStatus::Running);

    // `update_run` can't end a run.
    assert!(ws.update_run(&passed(&a)).await.is_err());

    // Finish with two results (prepare is result 0).
    let mut done = failed(&a);
    done.results = vec![
        CheckResult {
            name: "prepare".into(),
            status: CheckStatus::Passed,
            duration_ms: Some(3),
            output_bytes: 5,
            dropped_bytes: 0,
            log_error: false,
        },
        CheckResult {
            name: "test".into(),
            status: CheckStatus::Failed {
                exit_code: Some(1),
                signal: None,
            },
            duration_ms: None,
            output_bytes: u32::MAX as u64 * 4,
            dropped_bytes: 11,
            log_error: true,
        },
    ];
    done.changed_during_run = None;
    assert!(ws.finish_run(&done).await.unwrap().is_empty());
    let got = ws.runs(&wt).await.unwrap();
    let stored = got.iter().find(|r| r.run_id == run_id(1)).unwrap();
    let mut expect = done.clone();
    expect.seq = seq_a;
    assert_eq!(stored, &expect);
    assert_eq!(ws.open_runs().await.unwrap().len(), 2);

    // A late update after the end changes nothing; a second end too.
    ws.update_run(&running).await.unwrap();
    ws.finish_run(&passed(&a)).await.unwrap();
    let again = ws.runs(&wt).await.unwrap();
    assert_eq!(
        again.iter().find(|r| r.run_id == run_id(1)).unwrap(),
        &expect
    );

    // Unknown runs are errors.
    assert!(
        ws.update_run(&run_rec(9, "wt_1", CheckTrigger::Manual).summary)
            .await
            .is_err()
    );
    assert!(
        ws.finish_run(&passed(&run_rec(9, "wt_1", CheckTrigger::Manual)))
            .await
            .is_err()
    );
    // A state that isn't an end can't finish.
    assert!(ws.finish_run(&running).await.is_err());
}

/// Requirement 2: each record's write, read and clear.
#[tokio::test]
async fn req2_git_ops_terminals_processes_and_blocks_round_trip() {
    let fx = Fx::new();
    let store = fx.open().await;
    seed(&store).await;
    let ws = store.workspaces();

    // Git ops: write, replace by id.
    let mut op = git_op("op_1", "wt_1", 100, false);
    ws.put_git_op(&op).await.unwrap();
    assert_eq!(ws.git_ops().await.unwrap(), vec![op.clone()]);
    op = git_op("op_1", "wt_1", 100, true);
    ws.put_git_op(&op).await.unwrap();
    assert_eq!(ws.git_ops().await.unwrap(), vec![op]);

    // Terminals.
    let mut t = terminal("term_1", "wt_1", 50, false);
    t.thread_id = Some(ThreadId("th-1".into()));
    ws.put_terminal(&t).await.unwrap();
    assert_eq!(ws.terminals().await.unwrap(), vec![t.clone()]);
    t.state = TerminalState::Closing;
    ws.put_terminal(&t).await.unwrap();
    t.state = TerminalState::Exited {
        code: None,
        end: TerminalEnd::DaemonRestarted,
        cleanup: Cleanup::Unverified,
    };
    ws.put_terminal(&t).await.unwrap();
    assert_eq!(ws.terminals().await.unwrap(), vec![t]);

    // Processes: intent, confirm, read, clear.
    let owner = check_owner(1, "wt_1");
    let id = ws.process_intent(&owner).await.unwrap();
    let id2 = ws
        .process_intent(&ProcessOwner::Git {
            op: Some(GitOpId("op_1".into())),
            root: None,
            worktree: None,
            path: PathBuf::from("/p"),
        })
        .await
        .unwrap();
    assert!(id2 > id);
    let rows = ws.processes().await.unwrap();
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0].id, id);
    assert_eq!(rows[0].owner, owner);
    assert_eq!(rows[0].identity, None);
    ws.process_confirm(id, &identity()).await.unwrap();
    assert_eq!(ws.processes().await.unwrap()[0].identity, Some(identity()));
    assert!(
        ws.process_confirm(atrium_host::supervise::ProcessId(9999), &identity())
            .await
            .is_err()
    );
    ws.process_clear(id).await.unwrap();
    ws.process_clear(id).await.unwrap();
    let rows = ws.processes().await.unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].id, id2);

    // Blocks: add, list, remove only the named one.
    let b1 = block("blk_1", BlockedResource::Path { path: "/p".into() });
    let b2 = block(
        "blk_2",
        BlockedResource::Worktree {
            worktree_id: WorktreeId("wt_1".into()),
        },
    );
    ws.add_block(&b1).await.unwrap();
    ws.add_block(&b2).await.unwrap();
    assert_eq!(ws.blocks().await.unwrap(), vec![b1.clone(), b2.clone()]);
    ws.remove_block(&b1.block_id).await.unwrap();
    assert_eq!(ws.blocks().await.unwrap(), vec![b2]);
}

/// Requirement 2: `threads.worktree_id` and `checks_failed_run` read back through `ThreadSummary`.
#[tokio::test]
async fn req2_thread_worktree_and_checks_failed_columns() {
    let fx = Fx::new();
    let store = fx.open().await;
    seed(&store).await;
    let ws = store.workspaces();
    let (thread, inc) = thread_in_worktree(&store).await;
    let home = store
        .create_thread(NewThread {
            provider: Provider::Claude,
            model: None,
            effort: None,
            preset: Preset::Home,
            location: Location::Home,
            title: "home".into(),
        })
        .await
        .unwrap();

    // `worktree_id` is the column; `Location` reads back through the summary.
    let c = raw(&fx.db());
    let col = |t: &ThreadId| -> Option<String> {
        c.query_row(
            "SELECT worktree_id FROM threads WHERE thread_id = ?1",
            [&t.0],
            |r| r.get(0),
        )
        .unwrap()
    };
    assert_eq!(col(&thread).as_deref(), Some("wt_1"));
    assert_eq!(col(&home.thread_id), None);
    assert_eq!(
        store.thread(&thread).await.unwrap().unwrap().location,
        Location::Worktree {
            workspace_id: WorkspaceId("ws_1".into()),
            worktree_id: WorktreeId("wt_1".into())
        }
    );

    // `checks_failed_run` reads back as `ThreadSummary::checks_failed`, in
    // `thread` and `threads` alike.
    start_turn(&store, &thread, inc, 1).await;
    complete_turn(&store, &thread, inc, 1).await;
    let run = run_rec(1, "wt_1", after_turn(&thread, inc, 1));
    queue(&ws, &run).await;
    ws.finish_run(&failed(&run)).await.unwrap();
    assert_eq!(flagged(&store, &thread).await, Some(run_id(1)));
    assert_eq!(
        raw(&fx.db())
            .query_row(
                "SELECT checks_failed_run FROM threads WHERE thread_id = ?1",
                [&thread.0],
                |r| r.get::<_, Option<String>>(0)
            )
            .unwrap(),
        Some(run_id(1).0)
    );
    let listed = store.threads().await.unwrap();
    assert_eq!(
        listed
            .iter()
            .find(|t| t.thread_id == thread)
            .unwrap()
            .checks_failed,
        Some(run_id(1))
    );
    assert_eq!(
        listed
            .iter()
            .find(|t| t.thread_id == home.thread_id)
            .unwrap()
            .checks_failed,
        None
    );
    // The flag is JSON-visible only when set (the summary's serde rule).
    let j = serde_json::to_value(store.thread(&home.thread_id).await.unwrap().unwrap()).unwrap();
    assert!(j.get("checks_failed").is_none());

    // MarkRead clears it (S12).
    store.mark_read(&thread).await.unwrap();
    assert_eq!(flagged(&store, &thread).await, None);

    // So does the next TurnStarted.
    let run2 = run_rec(2, "wt_1", after_turn(&thread, inc, 1));
    queue(&ws, &run2).await;
    ws.finish_run(&failed(&run2)).await.unwrap();
    assert_eq!(flagged(&store, &thread).await, Some(run_id(2)));
    start_turn(&store, &thread, inc, 2).await;
    assert_eq!(flagged(&store, &thread).await, None);
}

// ---------------------------------------------------------------------------
// Requirement 3: closing writes while read-only
// ---------------------------------------------------------------------------

/// Requirement 3: run and terminal ends and `process_clear` work while read-only.
#[tokio::test]
async fn req3_closing_writes_while_read_only() {
    let fx = Fx::new();
    let store = fx.open().await;
    seed(&store).await;
    let ws = store.workspaces();

    // State to close: a running run, a running terminal, a running op, two
    // processes.
    let run = run_rec(1, "wt_1", CheckTrigger::Manual);
    queue(&ws, &run).await;
    let mut running = run.summary.clone();
    running.state = CheckRunState::Running { position: 0 };
    ws.update_run(&running).await.unwrap();
    ws.put_terminal(&terminal("term_1", "wt_1", 1, false))
        .await
        .unwrap();
    ws.put_git_op(&git_op("op_1", "wt_1", 1, false))
        .await
        .unwrap();
    let p1 = ws.process_intent(&check_owner(1, "wt_1")).await.unwrap();
    let p2 = ws.process_intent(&check_owner(1, "wt_1")).await.unwrap();

    fx.full();
    assert!(matches!(
        store.storage_status(),
        atrium_core::StorageStatus::ReadOnly { .. }
    ));

    // Ordinary writes are refused ...
    let refused = |e: StoreError| matches!(e, StoreError::ReadOnly { .. });
    assert!(refused(
        ws.insert_run(&run_rec(2, "wt_1", CheckTrigger::Manual))
            .await
            .unwrap_err()
    ));
    assert!(refused(ws.update_run(&running).await.unwrap_err()));
    assert!(refused(
        ws.put_terminal(&terminal("term_2", "wt_1", 2, false))
            .await
            .unwrap_err()
    ));
    assert!(refused(
        ws.put_terminal(&terminal("term_1", "wt_1", 1, false))
            .await
            .unwrap_err()
    ));
    assert!(refused(
        ws.put_git_op(&git_op("op_2", "wt_1", 2, false))
            .await
            .unwrap_err()
    ));
    assert!(refused(
        ws.process_intent(&check_owner(2, "wt_1"))
            .await
            .unwrap_err()
    ));
    assert!(refused(
        ws.put_worktree(&wt_rec("wt_3", "rt_1", "/w/three"))
            .await
            .unwrap_err()
    ));
    assert!(refused(
        ws.create_workspace(ws_rec("ws_2", vec![]))
            .await
            .unwrap_err()
    ));
    assert!(refused(
        ws.remove_block(&BlockId("blk_x".into())).await.unwrap_err()
    ));

    // ... and the closing ones still work.
    ws.finish_run(&ended(&run, RunOutcome::Interrupted, false))
        .await
        .unwrap();
    ws.put_terminal(&terminal("term_1", "wt_1", 1, true))
        .await
        .unwrap();
    ws.put_git_op(&git_op("op_1", "wt_1", 1, true))
        .await
        .unwrap();
    ws.process_confirm(p1, &identity()).await.unwrap();
    ws.process_clear(p1).await.unwrap();
    ws.process_retire_unverified(
        p2,
        &[block(
            "blk_1",
            BlockedResource::Worktree {
                worktree_id: WorktreeId("wt_1".into()),
            },
        )],
    )
    .await
    .unwrap();
    ws.add_block(&block("blk_2", BlockedResource::Path { path: "/q".into() }))
        .await
        .unwrap();

    assert!(ws.open_runs().await.unwrap().is_empty());
    assert!(matches!(
        ws.terminals().await.unwrap()[0].state,
        TerminalState::Exited { .. }
    ));
    assert!(matches!(
        ws.git_ops().await.unwrap()[0].state,
        GitOpState::Finished { .. }
    ));
    assert!(ws.processes().await.unwrap().is_empty());
    assert_eq!(ws.blocks().await.unwrap().len(), 2);

    // Writes resume when space returns.
    fx.roomy();
    ws.insert_run(&run_rec(2, "wt_1", CheckTrigger::Manual))
        .await
        .unwrap();
}

// ---------------------------------------------------------------------------
// S12
// ---------------------------------------------------------------------------

/// S12.
#[tokio::test]
async fn s12_slow_early_failure_after_later_pass_sets_nothing() {
    let fx = Fx::new();
    let store = fx.open().await;
    seed(&store).await;
    let ws = store.workspaces();
    let (thread, inc) = thread_in_worktree(&store).await;
    start_turn(&store, &thread, inc, 1).await;
    complete_turn(&store, &thread, inc, 1).await;

    let early = run_rec(1, "wt_1", after_turn(&thread, inc, 1));
    let later = run_rec(2, "wt_1", after_turn(&thread, inc, 1));
    queue(&ws, &early).await;
    let seq_later = queue(&ws, &later).await;

    ws.finish_run(&passed(&later)).await.unwrap();
    ws.finish_run(&failed(&early)).await.unwrap();
    assert_eq!(flagged(&store, &thread).await, None);
    assert_eq!(ws.worktrees().await.unwrap()[0].verdict_seq, seq_later);

    // In the right order the same failure does flag.
    let again = run_rec(3, "wt_1", after_turn(&thread, inc, 1));
    queue(&ws, &again).await;
    ws.finish_run(&failed(&again)).await.unwrap();
    assert_eq!(flagged(&store, &thread).await, Some(run_id(3)));
}

/// S12.
#[tokio::test]
async fn s12_late_result_for_old_turn_sets_nothing() {
    let fx = Fx::new();
    let store = fx.open().await;
    seed(&store).await;
    let ws = store.workspaces();
    let (thread, inc) = thread_in_worktree(&store).await;
    start_turn(&store, &thread, inc, 1).await;
    complete_turn(&store, &thread, inc, 1).await;

    let old = run_rec(1, "wt_1", after_turn(&thread, inc, 1));
    queue(&ws, &old).await;

    // Turn 2 has started: the turn-1 failure is no longer the latest
    // completed turn's.
    start_turn(&store, &thread, inc, 2).await;
    ws.finish_run(&failed(&old)).await.unwrap();
    assert_eq!(flagged(&store, &thread).await, None);

    // Nor once turn 2 has completed.
    let old2 = run_rec(2, "wt_1", after_turn(&thread, inc, 1));
    queue(&ws, &old2).await;
    complete_turn(&store, &thread, inc, 2).await;
    ws.finish_run(&failed(&old2)).await.unwrap();
    assert_eq!(flagged(&store, &thread).await, None);

    // A failure for turn 2 does. So does one from another incarnation's
    // numbering only if it matches exactly.
    let wrong_inc = run_rec(3, "wt_1", after_turn(&thread, inc + 1, 2));
    queue(&ws, &wrong_inc).await;
    ws.finish_run(&failed(&wrong_inc)).await.unwrap();
    assert_eq!(flagged(&store, &thread).await, None);
    let current = run_rec(4, "wt_1", after_turn(&thread, inc, 2));
    queue(&ws, &current).await;
    ws.finish_run(&failed(&current)).await.unwrap();
    assert_eq!(flagged(&store, &thread).await, Some(run_id(4)));

    // A manual run's failure flags nobody.
    store.mark_read(&thread).await.unwrap();
    let manual = run_rec(5, "wt_1", CheckTrigger::Manual);
    queue(&ws, &manual).await;
    ws.finish_run(&failed(&manual)).await.unwrap();
    assert_eq!(flagged(&store, &thread).await, None);
}

/// S12: Cancelled, Superseded, Interrupted, Error and incomplete runs.
#[tokio::test]
async fn s12_non_verdicts_neither_set_nor_clear() {
    let fx = Fx::new();
    let store = fx.open().await;
    seed(&store).await;
    let ws = store.workspaces();
    let (thread, inc) = thread_in_worktree(&store).await;
    start_turn(&store, &thread, inc, 1).await;
    complete_turn(&store, &thread, inc, 1).await;

    // Non-verdicts set nothing and don't move the watermark.
    let non_verdicts = [
        (RunOutcome::Cancelled, true),
        (
            RunOutcome::Superseded {
                by: CheckRunId("run_ffff".into()),
            },
            true,
        ),
        (RunOutcome::Interrupted, false),
        (
            RunOutcome::Error {
                message: "x".into(),
            },
            true,
        ),
        // A failure that isn't complete is no verdict either.
        (RunOutcome::Failed, false),
        (RunOutcome::Passed, false),
    ];
    let mut n = 0;
    for (outcome, complete) in &non_verdicts {
        n += 1;
        let run = run_rec(n, "wt_1", after_turn(&thread, inc, 1));
        queue(&ws, &run).await;
        ws.finish_run(&ended(&run, outcome.clone(), *complete))
            .await
            .unwrap();
        assert_eq!(flagged(&store, &thread).await, None, "{outcome:?}");
        assert_eq!(ws.worktrees().await.unwrap()[0].verdict_seq, 0);
    }

    // A real failure flags the thread ...
    n += 1;
    let fail = run_rec(n, "wt_1", after_turn(&thread, inc, 1));
    let fail_seq = queue(&ws, &fail).await;
    ws.finish_run(&failed(&fail)).await.unwrap();
    assert_eq!(flagged(&store, &thread).await, Some(run_id(n)));
    assert_eq!(ws.worktrees().await.unwrap()[0].verdict_seq, fail_seq);

    // ... and no later non-verdict clears it.
    for (outcome, complete) in &non_verdicts {
        n += 1;
        let run = run_rec(n, "wt_1", after_turn(&thread, inc, 1));
        queue(&ws, &run).await;
        ws.finish_run(&ended(&run, outcome.clone(), *complete))
            .await
            .unwrap();
        assert_eq!(
            flagged(&store, &thread).await,
            Some(run_id(fail_seq as u32))
        );
    }

    // A later verdict does (a pass here).
    n += 1;
    let pass = run_rec(n, "wt_1", CheckTrigger::Manual);
    queue(&ws, &pass).await;
    ws.finish_run(&passed(&pass)).await.unwrap();
    assert_eq!(flagged(&store, &thread).await, None);
}

/// S12: restart, pruning of the newer verdict, then a slow older failure: nothing set.
#[tokio::test]
async fn s12_restart_and_pruning_keep_the_watermark() {
    let fx = Fx::new();
    let (thread, inc, slow, newest_seq) = {
        let store = fx.open().await;
        seed(&store).await;
        let ws = store.workspaces();
        let (thread, inc) = thread_in_worktree(&store).await;
        start_turn(&store, &thread, inc, 1).await;
        complete_turn(&store, &thread, inc, 1).await;

        // The slow run is queued first; a newer one passes, and enough
        // later runs follow for the newer verdict to be pruned.
        let slow = run_rec(1, "wt_1", after_turn(&thread, inc, 1));
        queue(&ws, &slow).await;
        let newer = run_rec(2, "wt_1", after_turn(&thread, inc, 1));
        queue(&ws, &newer).await;
        ws.finish_run(&passed(&newer)).await.unwrap();
        let mut newest_seq = 0;
        let mut pruned = Vec::new();
        for n in 3..3 + limits::CHECK_RUNS_KEPT_PER_WORKTREE as u32 {
            let r = run_rec(n, "wt_1", CheckTrigger::Manual);
            newest_seq = queue(&ws, &r).await;
            pruned.extend(ws.finish_run(&passed(&r)).await.unwrap());
        }
        assert_eq!(pruned, vec![fx.checks_dir().join(run_id(2).0)]);
        assert!(!ws.run_ids().await.unwrap().contains(&run_id(2)));
        (thread, inc, slow, newest_seq)
    };

    // A restart: the store is reopened from the file.
    let store = fx.open().await;
    let ws = store.workspaces();
    assert_eq!(ws.worktrees().await.unwrap()[0].verdict_seq, newest_seq);
    assert_eq!(ws.open_runs().await.unwrap().len(), 1);
    ws.finish_run(&failed(&slow)).await.unwrap();
    assert_eq!(flagged(&store, &thread).await, None);
    assert_eq!(ws.worktrees().await.unwrap()[0].verdict_seq, newest_seq);
    let _ = inc;
}

/// S12.
#[tokio::test]
async fn s12_pruning_the_referenced_run_clears() {
    let fx = Fx::new();
    let store = fx.open().await;
    seed(&store).await;
    let ws = store.workspaces();
    let (thread, inc) = thread_in_worktree(&store).await;
    start_turn(&store, &thread, inc, 1).await;
    complete_turn(&store, &thread, inc, 1).await;

    let bad = run_rec(1, "wt_1", after_turn(&thread, inc, 1));
    queue(&ws, &bad).await;
    ws.finish_run(&failed(&bad)).await.unwrap();
    assert_eq!(flagged(&store, &thread).await, Some(run_id(1)));

    // Runs that end without a verdict neither clear the flag nor survive
    // it: after CHECK_RUNS_KEPT more, the failed run is the one pruned.
    let kept = limits::CHECK_RUNS_KEPT_PER_WORKTREE as u32;
    for n in 2..=kept {
        let r = run_rec(n, "wt_1", CheckTrigger::Manual);
        queue(&ws, &r).await;
        ws.finish_run(&ended(&r, RunOutcome::Cancelled, true))
            .await
            .unwrap();
        assert_eq!(flagged(&store, &thread).await, Some(run_id(1)), "run {n}");
    }
    let last = run_rec(kept + 1, "wt_1", CheckTrigger::Manual);
    queue(&ws, &last).await;
    let dirs = ws
        .finish_run(&ended(&last, RunOutcome::Cancelled, true))
        .await
        .unwrap();
    assert_eq!(dirs, vec![fx.checks_dir().join(run_id(1).0)]);
    assert_eq!(flagged(&store, &thread).await, None);
    assert!(!ws.run_ids().await.unwrap().contains(&run_id(1)));
}

// ---------------------------------------------------------------------------
// S13
// ---------------------------------------------------------------------------

/// S13: one transaction.
#[tokio::test]
async fn s13_retire_unverified_adds_blocks_and_deletes_row() {
    let fx = Fx::new();
    let store = fx.open().await;
    seed(&store).await;
    let ws = store.workspaces();
    let id = ws.process_intent(&check_owner(1, "wt_1")).await.unwrap();
    ws.process_confirm(id, &identity()).await.unwrap();
    let other = ws.process_intent(&check_owner(2, "wt_1")).await.unwrap();

    let blocks = [
        block(
            "blk_1",
            BlockedResource::Worktree {
                worktree_id: WorktreeId("wt_1".into()),
            },
        ),
        block(
            "blk_2",
            BlockedResource::Root {
                root_id: RootId("rt_1".into()),
            },
        ),
        block(
            "blk_3",
            BlockedResource::Slot {
                workspace_id: WorkspaceId("ws_1".into()),
                slot: 0,
            },
        ),
    ];

    // One failing block (a repeated id) undoes the whole call: the row is
    // still there and no block was added.
    let mut bad = blocks.to_vec();
    bad.push(blocks[0].clone());
    assert!(ws.process_retire_unverified(id, &bad).await.is_err());
    assert_eq!(ws.processes().await.unwrap().len(), 2);
    assert!(ws.blocks().await.unwrap().is_empty());

    ws.process_retire_unverified(id, &blocks).await.unwrap();
    let rows = ws.processes().await.unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].id, other);
    assert_eq!(ws.blocks().await.unwrap(), blocks.to_vec());

    // Blocks are independent: acknowledging one leaves the others, and the
    // retired row doesn't come back after a restart.
    ws.remove_block(&BlockId("blk_2".into())).await.unwrap();
    drop(ws);
    drop(store);
    let store = fx.open().await;
    let ws = store.workspaces();
    let ids: Vec<_> = ws
        .blocks()
        .await
        .unwrap()
        .into_iter()
        .map(|b| b.block_id.0)
        .collect();
    assert_eq!(ids, ["blk_1", "blk_3"]);
    assert_eq!(ws.processes().await.unwrap().len(), 1);

    // More than BLOCKS_STOP_ALL are all recorded (never dropped).
    let many: Vec<_> = (0..limits::BLOCKS_STOP_ALL + 10)
        .map(|i| {
            block(
                &format!("blk_m{i}"),
                BlockedResource::Path {
                    path: format!("/p{i}"),
                },
            )
        })
        .collect();
    ws.process_retire_unverified(other, &many).await.unwrap();
    assert_eq!(
        ws.blocks().await.unwrap().len(),
        2 + limits::BLOCKS_STOP_ALL + 10
    );
}

/// S13: queued or running run, running op or terminal, process row, block.
#[tokio::test]
async fn s13_remove_root_refused_while_active_or_blocked() {
    type Setup = for<'a> fn(
        &'a Arc<dyn WorkspaceStore>,
    )
        -> std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send + 'a>>;
    let cases: Vec<(&str, Setup)> = vec![
        ("queued run", |ws| {
            Box::pin(async move {
                queue(ws, &run_rec(1, "wt_1", CheckTrigger::Manual)).await;
            })
        }),
        ("running run", |ws| {
            Box::pin(async move {
                let r = run_rec(1, "wt_1", CheckTrigger::Manual);
                queue(ws, &r).await;
                let mut s = r.summary.clone();
                s.state = CheckRunState::Running { position: 0 };
                ws.update_run(&s).await.unwrap();
            })
        }),
        ("running git op", |ws| {
            Box::pin(async move {
                ws.put_git_op(&git_op("op_1", "wt_1", 1, false))
                    .await
                    .unwrap();
            })
        }),
        ("running terminal", |ws| {
            Box::pin(async move {
                ws.put_terminal(&terminal("term_1", "wt_1", 1, false))
                    .await
                    .unwrap();
            })
        }),
        ("closing terminal", |ws| {
            Box::pin(async move {
                let mut t = terminal("term_1", "wt_1", 1, false);
                t.state = TerminalState::Closing;
                ws.put_terminal(&t).await.unwrap();
            })
        }),
        ("check process row", |ws| {
            Box::pin(async move {
                ws.process_intent(&check_owner(1, "wt_1")).await.unwrap();
            })
        }),
        ("terminal process row", |ws| {
            Box::pin(async move {
                ws.process_intent(&ProcessOwner::Terminal {
                    terminal: TerminalId("term_1".into()),
                    worktree: WorktreeId("wt_1".into()),
                })
                .await
                .unwrap();
            })
        }),
        ("git process row on the root", |ws| {
            Box::pin(async move {
                ws.process_intent(&ProcessOwner::Git {
                    op: None,
                    root: Some(RootId("rt_1".into())),
                    worktree: None,
                    path: PathBuf::from("/w/main"),
                })
                .await
                .unwrap();
            })
        }),
        ("root block", |ws| {
            Box::pin(async move {
                ws.add_block(&block(
                    "blk_1",
                    BlockedResource::Root {
                        root_id: RootId("rt_1".into()),
                    },
                ))
                .await
                .unwrap();
            })
        }),
        ("worktree block", |ws| {
            Box::pin(async move {
                ws.add_block(&block(
                    "blk_1",
                    BlockedResource::Worktree {
                        worktree_id: WorktreeId("wt_1".into()),
                    },
                ))
                .await
                .unwrap();
            })
        }),
    ];

    for (name, setup) in cases {
        let fx = Fx::new();
        let store = fx.open().await;
        seed(&store).await;
        let ws = store.workspaces();
        let (thread, _) = thread_in_worktree(&store).await;
        setup(&ws).await;
        let before = (
            ws.workspaces().await.unwrap(),
            ws.worktrees().await.unwrap(),
            ws.run_ids().await.unwrap(),
        );

        let ws_id = WorkspaceId("ws_1".into());
        for res in [
            ws.remove_root(&ws_id, &RootId("rt_1".into())).await,
            ws.remove_workspace(&ws_id).await,
        ] {
            assert!(matches!(res, Err(StoreError::Busy(_))), "{name}: {res:?}");
        }
        let res = ws.remove_worktree_record(&WorktreeId("wt_1".into())).await;
        assert!(matches!(res, Err(StoreError::Busy(_))), "{name}: {res:?}");

        // A refusal changes nothing, not even the thread.
        let after = (
            ws.workspaces().await.unwrap(),
            ws.worktrees().await.unwrap(),
            ws.run_ids().await.unwrap(),
        );
        assert_eq!(before, after, "{name}");
        assert_eq!(store.threads().await.unwrap().len(), 1, "{name}");
        let _ = thread;
    }

    // A slot block belongs to the workspace, not to one root.
    let fx = Fx::new();
    let store = fx.open().await;
    seed(&store).await;
    let ws = store.workspaces();
    ws.add_block(&block(
        "blk_1",
        BlockedResource::Slot {
            workspace_id: WorkspaceId("ws_1".into()),
            slot: 0,
        },
    ))
    .await
    .unwrap();
    let res = ws.remove_workspace(&WorkspaceId("ws_1".into())).await;
    assert!(matches!(res, Err(StoreError::Busy(_))), "{res:?}");
    ws.remove_root(&WorkspaceId("ws_1".into()), &RootId("rt_1".into()))
        .await
        .unwrap();

    // Lifting what blocks makes the removal succeed.
    let fx = Fx::new();
    let store = fx.open().await;
    seed(&store).await;
    let ws = store.workspaces();
    ws.add_block(&block(
        "blk_1",
        BlockedResource::Root {
            root_id: RootId("rt_1".into()),
        },
    ))
    .await
    .unwrap();
    assert!(
        ws.remove_root(&WorkspaceId("ws_1".into()), &RootId("rt_1".into()))
            .await
            .is_err()
    );
    ws.remove_block(&BlockId("blk_1".into())).await.unwrap();
    ws.remove_root(&WorkspaceId("ws_1".into()), &RootId("rt_1".into()))
        .await
        .unwrap();
}

/// S13: deletes the history, archives the threads, returns log dirs.
#[tokio::test]
async fn s13_remove_root_with_finished_history_only() {
    let fx = Fx::new();
    let store = fx.open().await;
    seed(&store).await;
    let ws = store.workspaces();
    // A second root with its own worktree: it must survive.
    ws.add_root(
        &WorkspaceId("ws_1".into()),
        root_rec("rt_2", 1, "/w/second"),
    )
    .await
    .unwrap();
    ws.put_worktree(&wt_rec("wt_9", "rt_2", "/w/second-wt"))
        .await
        .unwrap();
    let keep_run = run_rec(9, "wt_9", CheckTrigger::Manual);
    queue(&ws, &keep_run).await;
    ws.finish_run(&passed(&keep_run)).await.unwrap();

    let (thread, inc) = thread_in_worktree(&store).await;
    start_turn(&store, &thread, inc, 1).await;
    complete_turn(&store, &thread, inc, 1).await;
    let a = run_rec(1, "wt_1", after_turn(&thread, inc, 1));
    let b = run_rec(2, "wt_1", CheckTrigger::Manual);
    queue(&ws, &a).await;
    queue(&ws, &b).await;
    ws.finish_run(&failed(&a)).await.unwrap();
    ws.finish_run(&ended(&b, RunOutcome::Cancelled, true))
        .await
        .unwrap();
    assert_eq!(flagged(&store, &thread).await, Some(run_id(1)));
    ws.put_git_op(&git_op("op_1", "wt_1", 1, true))
        .await
        .unwrap();
    ws.put_terminal(&terminal("term_1", "wt_1", 1, true))
        .await
        .unwrap();
    ws.put_terminal(&terminal("term_9", "wt_9", 1, true))
        .await
        .unwrap();
    // Blocks of another root and a Path block don't refuse.
    ws.add_block(&block("blk_p", BlockedResource::Path { path: "/p".into() }))
        .await
        .unwrap();
    ws.add_block(&block(
        "blk_other",
        BlockedResource::Root {
            root_id: RootId("rt_2".into()),
        },
    ))
    .await
    .unwrap();

    // The thread's agent session has ended (a live one refuses removal).
    end_session(&store, &thread).await;
    let mut dirs = ws
        .remove_root(&WorkspaceId("ws_1".into()), &RootId("rt_1".into()))
        .await
        .unwrap();
    dirs.sort();
    assert_eq!(
        dirs,
        vec![
            fx.checks_dir().join(run_id(1).0),
            fx.checks_dir().join(run_id(2).0)
        ]
    );

    // Its history is gone; the other root's is not.
    let wts: Vec<_> = ws
        .worktrees()
        .await
        .unwrap()
        .into_iter()
        .map(|w| w.worktree_id.0)
        .collect();
    assert_eq!(wts, ["wt_9"]);
    assert_eq!(
        ws.run_ids().await.unwrap(),
        [run_id(9)].into_iter().collect()
    );
    assert!(ws.git_ops().await.unwrap().is_empty());
    let terms: Vec<_> = ws
        .terminals()
        .await
        .unwrap()
        .into_iter()
        .map(|t| t.terminal_id.0)
        .collect();
    assert_eq!(terms, ["term_9"]);
    let roots: Vec<_> = ws.workspaces().await.unwrap()[0]
        .roots
        .iter()
        .map(|r| r.root_id.0.clone())
        .collect();
    assert_eq!(roots, ["rt_2"]);
    assert_eq!(ws.blocks().await.unwrap().len(), 2);
    let c = raw(&fx.db());
    assert_eq!(
        c.query_row(
            "SELECT COUNT(*) FROM check_results WHERE run_id IN (?1, ?2)",
            [run_id(1).0, run_id(2).0],
            |r| r.get::<_, i64>(0)
        )
        .unwrap(),
        0
    );

    // The thread is archived (gone from the list, still readable) and its
    // flag is cleared with its run.
    assert!(store.threads().await.unwrap().is_empty());
    let s = store.thread(&thread).await.unwrap().unwrap();
    assert_eq!(s.checks_failed, None);
    assert_eq!(
        c.query_row(
            "SELECT archived FROM threads WHERE thread_id = ?1",
            [&thread.0],
            |r| r.get::<_, i64>(0)
        )
        .unwrap(),
        1
    );

    // The workspace goes with the rest: its remaining block names rt_2, so
    // it refuses until lifted.
    assert!(matches!(
        ws.remove_workspace(&WorkspaceId("ws_1".into())).await,
        Err(StoreError::Busy(_))
    ));
    ws.remove_block(&BlockId("blk_other".into())).await.unwrap();
    let dirs = ws
        .remove_workspace(&WorkspaceId("ws_1".into()))
        .await
        .unwrap();
    assert_eq!(dirs, vec![fx.checks_dir().join(run_id(9).0)]);
    assert!(ws.workspaces().await.unwrap().is_empty());
    assert!(ws.worktrees().await.unwrap().is_empty());
    assert!(ws.terminals().await.unwrap().is_empty());
}

// ---------------------------------------------------------------------------
// S15 and the caps
// ---------------------------------------------------------------------------

/// S15: queued and running runs are never pruned; rows go before files.
#[tokio::test]
async fn s15_only_finished_runs_are_pruned_rows_first() {
    let fx = Fx::new();
    let store = fx.open().await;
    seed(&store).await;
    let ws = store.workspaces();
    let kept = limits::CHECK_RUNS_KEPT_PER_WORKTREE as u32;

    // Two oldest runs stay open: one queued, one running.
    let queued = run_rec(1, "wt_1", CheckTrigger::Manual);
    let running = run_rec(2, "wt_1", CheckTrigger::Manual);
    queue(&ws, &queued).await;
    queue(&ws, &running).await;
    let mut s = running.summary.clone();
    s.state = CheckRunState::Running { position: 0 };
    ws.update_run(&s).await.unwrap();

    // Real log folders, so the test can tell who removes files.
    let log_dir = |n: u32| fx.checks_dir().join(run_id(n).0);
    let total = kept + 5;
    for n in 1..=total + 2 {
        std::fs::create_dir_all(log_dir(n)).unwrap();
        std::fs::write(log_dir(n).join("0.log"), b"log").unwrap();
    }

    let mut returned = Vec::new();
    for n in 3..=total + 2 {
        let r = run_rec(n, "wt_1", CheckTrigger::Manual);
        queue(&ws, &r).await;
        returned.extend(ws.finish_run(&passed(&r)).await.unwrap());
    }

    // The five oldest finished runs went; the open ones did not.
    let expect: Vec<PathBuf> = (3..3 + 5).map(log_dir).collect();
    assert_eq!(returned, expect);
    let ids = ws.run_ids().await.unwrap();
    assert!(ids.contains(&run_id(1)) && ids.contains(&run_id(2)));
    assert_eq!(ids.len(), 2 + kept as usize);
    for n in 3..3 + 5 {
        assert!(!ids.contains(&run_id(n)), "run {n}");
    }
    let open: Vec<_> = ws
        .open_runs()
        .await
        .unwrap()
        .into_iter()
        .map(|r| r.summary.run_id)
        .collect();
    assert_eq!(open, vec![run_id(1), run_id(2)]);
    // Results of pruned runs went with their rows.
    let n: i64 = raw(&fx.db())
        .query_row("SELECT COUNT(*) FROM check_results", [], |r| r.get(0))
        .unwrap();
    assert_eq!(n, (2 + kept) as i64);

    // Rows first: the store has not unlinked any file. That is the caller's,
    // after this commit.
    for n in 1..=total + 2 {
        assert!(log_dir(n).join("0.log").exists(), "run {n}");
    }

    // Other worktrees' runs don't count toward this one's cap.
    ws.put_worktree(&wt_rec("wt_2", "rt_1", "/w/other"))
        .await
        .unwrap();
    let o = run_rec(900, "wt_2", CheckTrigger::Manual);
    queue(&ws, &o).await;
    assert!(ws.finish_run(&passed(&o)).await.unwrap().is_empty());
    assert_eq!(ws.runs(&WorktreeId("wt_2".into())).await.unwrap().len(), 1);
}

/// §3.6.
#[tokio::test]
async fn git_ops_and_terminals_are_pruned_past_their_caps() {
    let fx = Fx::new();
    let store = fx.open().await;
    seed(&store).await;
    let ws = store.workspaces();
    ws.put_worktree(&wt_rec("wt_2", "rt_1", "/w/other"))
        .await
        .unwrap();

    // Git ops: finished ones past the per-worktree cap go, oldest first;
    // a running one is never pruned; another worktree is unaffected.
    let cap = limits::GIT_OPS_KEPT_PER_WORKTREE as u64;
    ws.put_git_op(&git_op("op_running", "wt_1", 1, false))
        .await
        .unwrap();
    ws.put_git_op(&git_op("op_other", "wt_2", 1, true))
        .await
        .unwrap();
    for i in 0..cap + 6 {
        ws.put_git_op(&git_op(&format!("op_{i:03}"), "wt_1", 100 + i, true))
            .await
            .unwrap();
    }
    let ops = ws.git_ops().await.unwrap();
    let mine: Vec<_> = ops
        .iter()
        .filter(|o| o.worktree_id.0 == "wt_1")
        .map(|o| o.op_id.0.clone())
        .collect();
    assert_eq!(mine.len(), cap as usize + 1);
    assert!(mine.contains(&"op_running".to_string()));
    assert!(!mine.contains(&"op_000".to_string()) && !mine.contains(&"op_005".to_string()));
    assert!(mine.contains(&"op_006".to_string()));
    assert!(mine.contains(&format!("op_{:03}", cap + 5)));
    assert_eq!(ops.iter().filter(|o| o.worktree_id.0 == "wt_2").count(), 1);

    // Terminals: exited ones past the cap go, oldest first; live ones stay.
    let cap = limits::TERMINALS_EXITED_KEPT as u64;
    ws.put_terminal(&terminal("term_live", "wt_1", 1, false))
        .await
        .unwrap();
    for i in 0..cap + 8 {
        ws.put_terminal(&terminal(&format!("term_{i:03}"), "wt_1", 100 + i, true))
            .await
            .unwrap();
    }
    let terms: Vec<_> = ws
        .terminals()
        .await
        .unwrap()
        .into_iter()
        .map(|t| t.terminal_id.0)
        .collect();
    assert_eq!(terms.len(), cap as usize + 1);
    assert!(terms.contains(&"term_live".to_string()));
    assert!(!terms.contains(&"term_007".to_string()));
    assert!(terms.contains(&"term_008".to_string()));
    assert!(terms.contains(&format!("term_{:03}", cap + 7)));
}

/// §3.6.
#[tokio::test]
async fn worktree_paths_are_unique() {
    let fx = Fx::new();
    let store = fx.open().await;
    seed(&store).await;
    let ws = store.workspaces();

    // Two live worktrees can't share a path.
    let err = ws
        .put_worktree(&wt_rec("wt_2", "rt_1", "/w/main-wt"))
        .await
        .unwrap_err();
    assert!(matches!(err, StoreError::Busy(_)), "{err:?}");
    assert_eq!(ws.worktrees().await.unwrap().len(), 1);

    // The same worktree keeps its path across replaces, and can move to a
    // free one.
    ws.put_worktree(&wt_rec("wt_1", "rt_1", "/w/main-wt"))
        .await
        .unwrap();
    ws.put_worktree(&wt_rec("wt_1", "rt_1", "/w/moved"))
        .await
        .unwrap();
    ws.put_worktree(&wt_rec("wt_2", "rt_1", "/w/main-wt"))
        .await
        .unwrap();
    assert_eq!(ws.worktrees().await.unwrap().len(), 2);

    // Removing the record frees the path.
    ws.remove_worktree_record(&WorktreeId("wt_2".into()))
        .await
        .unwrap();
    ws.put_worktree(&wt_rec("wt_3", "rt_1", "/w/main-wt"))
        .await
        .unwrap();

    // The database enforces it too, not only the store's check.
    let c = raw(&fx.db());
    let dup = c.execute(
        "INSERT INTO worktrees (worktree_id, root_id, path, kind, state, created_ms, updated_ms) \
         VALUES ('wt_x', 'rt_1', ?1, 'owned', '{\"type\":\"ready\"}', 0, 0)",
        [b"/w/main-wt".to_vec()],
    );
    assert!(dup.is_err());
}

// ---------------------------------------------------------------------------
// S12: attention fields (`attention_since_ms`, `attention_detail`)
// ---------------------------------------------------------------------------

type Attn = (Option<u64>, Option<String>);

async fn attn(store: &SqliteStore, t: &ThreadId) -> Attn {
    let s = store.thread(t).await.unwrap().unwrap();
    (s.attention_since_ms, s.attention_detail)
}

/// A run failing `lint`, passing `fmt` and timing out `test`, ended at `at`.
fn failed_checks(run: &RunRecord, at: u64) -> CheckRunSummary {
    let mut s = failed(run);
    let mk = |name: &str, status: CheckStatus| CheckResult {
        name: name.into(),
        status,
        duration_ms: Some(1),
        output_bytes: 0,
        dropped_bytes: 0,
        log_error: false,
    };
    s.results = vec![
        mk(
            "lint",
            CheckStatus::Failed {
                exit_code: Some(1),
                signal: None,
            },
        ),
        mk("fmt", CheckStatus::Passed),
        mk("test", CheckStatus::TimedOut),
    ];
    s.finished_at_ms = Some(at);
    s
}

const REPLY_AT: u64 = 10_050;

/// A thread in `wt_1` with turn 1 completed and an unread reply.
async fn replied_thread(store: &SqliteStore) -> (ThreadId, u32) {
    seed(store).await;
    let (t, inc) = thread_in_worktree(store).await;
    start_turn(store, &t, inc, 1).await;
    store
        .append(
            &t,
            inc,
            vec![envelope(
                50,
                AgentEvent::MessageCompleted {
                    message_id: "m1".into(),
                    kind: MessageKind::Assistant,
                    body: MessageBody::Inline { text: "hi".into() },
                    elapsed_ms: None,
                },
            )],
        )
        .await
        .unwrap();
    complete_turn(store, &t, inc, 1).await;
    assert_eq!(attn(store, &t).await, (Some(REPLY_AT), None));
    (t, inc)
}

fn names_detail(names: &str) -> Option<String> {
    Some(format!("Checks failed: {names}"))
}

/// S12: the flag sets `attention_since_ms` and `attention_detail`, and every
/// way of clearing it brings back the next reason's own values.
#[tokio::test]
async fn s12_flag_sets_and_clears_attention_fields() {
    // Set; a newer failed run replaces both; persisted across a reopen.
    let fx = Fx::new();
    {
        let store = fx.open().await;
        let (t, inc) = replied_thread(&store).await;
        let ws = store.workspaces();
        let r1 = run_rec(1, "wt_1", after_turn(&t, inc, 1));
        queue(&ws, &r1).await;
        ws.finish_run(&failed_checks(&r1, 5_000)).await.unwrap();
        assert_eq!(
            attn(&store, &t).await,
            (Some(5_000), names_detail("lint, test"))
        );
        let r2 = run_rec(2, "wt_1", after_turn(&t, inc, 1));
        queue(&ws, &r2).await;
        let mut only_build = failed(&r2);
        only_build.results[0].name = "build".into();
        only_build.results[0].status = CheckStatus::Failed {
            exit_code: None,
            signal: Some(9),
        };
        only_build.finished_at_ms = Some(6_000);
        ws.finish_run(&only_build).await.unwrap();
        assert_eq!(attn(&store, &t).await, (Some(6_000), names_detail("build")));
    }
    {
        let store = fx.open().await;
        let t = store.threads().await.unwrap()[0].thread_id.clone();
        assert_eq!(attn(&store, &t).await, (Some(6_000), names_detail("build")));
    }

    // TurnStarted clears it; the unread reply comes back with its own time.
    let fx = Fx::new();
    let (t, inc, store) = {
        let store = fx.open().await;
        let (t, inc) = replied_thread(&store).await;
        let ws = store.workspaces();
        let r = run_rec(1, "wt_1", after_turn(&t, inc, 1));
        queue(&ws, &r).await;
        ws.finish_run(&failed_checks(&r, 5_000)).await.unwrap();
        assert_eq!(flagged(&store, &t).await, Some(run_id(1)));
        start_turn(&store, &t, inc, 2).await;
        assert_eq!(flagged(&store, &t).await, None);
        assert_eq!(attn(&store, &t).await, (Some(REPLY_AT), None));
        (t, inc, store)
    };
    let _ = (inc, store);
    let store = fx.open().await;
    assert_eq!(attn(&store, &t).await, (Some(REPLY_AT), None));

    // MarkRead clears the flag and the reply together.
    let fx = Fx::new();
    let store = fx.open().await;
    let (t, inc) = replied_thread(&store).await;
    let ws = store.workspaces();
    let r = run_rec(1, "wt_1", after_turn(&t, inc, 1));
    queue(&ws, &r).await;
    ws.finish_run(&failed_checks(&r, 5_000)).await.unwrap();
    store.mark_read(&t).await.unwrap();
    assert_eq!(attn(&store, &t).await, (None, None));

    // A later verdict clears it (verdict clear).
    let fx = Fx::new();
    let store = fx.open().await;
    let (t, inc) = replied_thread(&store).await;
    let ws = store.workspaces();
    let r = run_rec(1, "wt_1", after_turn(&t, inc, 1));
    queue(&ws, &r).await;
    ws.finish_run(&failed_checks(&r, 5_000)).await.unwrap();
    let pass = run_rec(2, "wt_1", CheckTrigger::Manual);
    queue(&ws, &pass).await;
    ws.finish_run(&passed(&pass)).await.unwrap();
    assert_eq!(flagged(&store, &t).await, None);
    assert_eq!(attn(&store, &t).await, (Some(REPLY_AT), None));
    drop(ws);
    drop(store);
    let store = fx.open().await;
    assert_eq!(attn(&store, &t).await, (Some(REPLY_AT), None));

    // A non-verdict changes neither field.
    let fx = Fx::new();
    let store = fx.open().await;
    let (t, inc) = replied_thread(&store).await;
    let ws = store.workspaces();
    let r = run_rec(1, "wt_1", after_turn(&t, inc, 1));
    queue(&ws, &r).await;
    ws.finish_run(&failed_checks(&r, 5_000)).await.unwrap();
    let c = run_rec(2, "wt_1", CheckTrigger::Manual);
    queue(&ws, &c).await;
    ws.finish_run(&ended(&c, RunOutcome::Cancelled, true))
        .await
        .unwrap();
    assert_eq!(
        attn(&store, &t).await,
        (Some(5_000), names_detail("lint, test"))
    );

    // Pruning the referenced run clears it.
    let kept = limits::CHECK_RUNS_KEPT_PER_WORKTREE as u32;
    for n in 3..=kept {
        let c = run_rec(n, "wt_1", CheckTrigger::Manual);
        queue(&ws, &c).await;
        ws.finish_run(&ended(&c, RunOutcome::Cancelled, true))
            .await
            .unwrap();
        assert_eq!(
            attn(&store, &t).await,
            (Some(5_000), names_detail("lint, test")),
            "run {n}"
        );
    }
    let last = run_rec(kept + 1, "wt_1", CheckTrigger::Manual);
    queue(&ws, &last).await;
    ws.finish_run(&ended(&last, RunOutcome::Cancelled, true))
        .await
        .unwrap();
    assert_eq!(flagged(&store, &t).await, None);
    assert_eq!(attn(&store, &t).await, (Some(REPLY_AT), None));

    // Removing the root clears it (and archives the thread).
    let fx = Fx::new();
    let store = fx.open().await;
    let (t, inc) = replied_thread(&store).await;
    let ws = store.workspaces();
    let r = run_rec(1, "wt_1", after_turn(&t, inc, 1));
    queue(&ws, &r).await;
    ws.finish_run(&failed_checks(&r, 5_000)).await.unwrap();
    end_session(&store, &t).await;
    ws.remove_root(&WorkspaceId("ws_1".into()), &RootId("rt_1".into()))
        .await
        .unwrap();
    assert_eq!(flagged(&store, &t).await, None);
    assert_eq!(attn(&store, &t).await, (Some(REPLY_AT), None));

    // Removing just the worktree record does the same.
    let fx = Fx::new();
    let store = fx.open().await;
    let (t, inc) = replied_thread(&store).await;
    let ws = store.workspaces();
    let r = run_rec(1, "wt_1", after_turn(&t, inc, 1));
    queue(&ws, &r).await;
    ws.finish_run(&failed_checks(&r, 5_000)).await.unwrap();
    end_session(&store, &t).await;
    ws.remove_worktree_record(&WorktreeId("wt_1".into()))
        .await
        .unwrap();
    assert_eq!(attn(&store, &t).await, (Some(REPLY_AT), None));
}

/// S12: a pending approval outranks the flag and keeps its own values; the
/// flag shows again once it is resolved, and a long list of names is cut.
#[tokio::test]
async fn s12_approval_outranks_the_flag_and_names_are_cut() {
    let fx = Fx::new();
    let store = fx.open().await;
    let (t, inc) = replied_thread(&store).await;
    let ws = store.workspaces();

    let key = RequestKey {
        thread: t.clone(),
        incarnation: inc,
        request_id: "a1".into(),
    };
    store
        .requests()
        .open_approval(
            &key,
            &Binding {
                turn: 1,
                tool_name: "Bash".into(),
                tool_kind: ToolKind::Execute,
                input_sha256: "ab".repeat(32),
                context: PolicyContext {
                    rules_revision: 0,
                    preset: Preset::Normal,
                },
                title: Some("Run ls".into()),
                remember_matcher: None,
                unread: None,
            },
        )
        .await
        .unwrap();
    store
        .append(
            &t,
            inc,
            vec![envelope(
                20,
                AgentEvent::ApprovalRequested {
                    request_id: "a1".into(),
                    call_id: None,
                    name: "Bash".into(),
                    kind: ToolKind::Execute,
                    title: Some("Run ls".into()),
                    input: serde_json::json!({}),
                    reason: None,
                    rememberable: false,
                    unread: None,
                },
            )],
        )
        .await
        .unwrap();
    let approval_attn = attn(&store, &t).await;
    assert_eq!(approval_attn.1.as_deref(), Some("Run ls"));

    // A failure arrives while the approval is pending: its fields stay.
    let r = run_rec(1, "wt_1", after_turn(&t, inc, 1));
    queue(&ws, &r).await;
    let mut f = failed_checks(&r, 5_000);
    // Many long names: the detail is cut at a char boundary with `…`.
    f.results = (0..200)
        .map(|i| CheckResult {
            name: format!("é-check-{i}-{}", "x".repeat(40)),
            status: CheckStatus::Failed {
                exit_code: Some(1),
                signal: None,
            },
            duration_ms: None,
            output_bytes: 0,
            dropped_bytes: 0,
            log_error: false,
        })
        .collect();
    ws.finish_run(&f).await.unwrap();
    assert_eq!(flagged(&store, &t).await, Some(run_id(1)));
    assert_eq!(attn(&store, &t).await, approval_attn);

    // Resolving it brings the flag's values back, cut to the display cap.
    store
        .append(
            &t,
            inc,
            vec![envelope(
                21,
                AgentEvent::RequestResolved {
                    request_id: "a1".into(),
                    outcome: RequestOutcome::Denied,
                },
            )],
        )
        .await
        .unwrap();
    let (since, detail) = attn(&store, &t).await;
    assert_eq!(since, Some(5_000));
    let detail = detail.unwrap();
    assert!(detail.starts_with("Checks failed: é-check-0-"));
    assert!(detail.ends_with('…'));
    assert!(detail.len() <= limits::MAX_TEXT_BYTES);
    assert!(detail.len() > limits::MAX_TEXT_BYTES - 4);
}

// ---------------------------------------------------------------------------
// Review round 1: live sessions, the inbox's reason, the reply's time
// ---------------------------------------------------------------------------

/// S13: a live agent session (an unfinished `sessions` row) refuses removal
/// for a root, a workspace and a worktree, until it ends.
#[tokio::test]
async fn s13_removal_refused_while_a_session_is_live() {
    let fx = Fx::new();
    let store = fx.open().await;
    seed(&store).await;
    let ws = store.workspaces();
    let (t, _) = thread_in_worktree(&store).await;
    let ws_id = WorkspaceId("ws_1".into());
    let root = RootId("rt_1".into());
    let wt = WorktreeId("wt_1".into());

    let before = (
        ws.workspaces().await.unwrap(),
        ws.worktrees().await.unwrap(),
    );
    for res in [
        ws.remove_root(&ws_id, &root).await,
        ws.remove_workspace(&ws_id).await,
        ws.remove_worktree_record(&wt).await,
    ] {
        assert!(matches!(res, Err(StoreError::Busy(_))), "{res:?}");
    }
    assert_eq!(
        before,
        (
            ws.workspaces().await.unwrap(),
            ws.worktrees().await.unwrap()
        )
    );
    // Not archived either: it is still in the list.
    assert_eq!(store.threads().await.unwrap().len(), 1);

    // An archived thread's unfinished session still counts.
    store.archive(&t).await.unwrap();
    assert!(matches!(
        ws.remove_root(&ws_id, &root).await,
        Err(StoreError::Busy(_))
    ));

    end_session(&store, &t).await;
    ws.remove_worktree_record(&wt).await.unwrap();
    ws.remove_root(&ws_id, &root).await.unwrap();
    ws.remove_workspace(&ws_id).await.unwrap();
}

/// Opens an approval or a question and its event, at `seq`.
async fn open_request(store: &SqliteStore, t: &ThreadId, inc: u32, seq: u64, question: bool) {
    let key = RequestKey {
        thread: t.clone(),
        incarnation: inc,
        request_id: format!("r{seq}"),
    };
    if question {
        store.requests().open_question(&key, Some(1)).await.unwrap();
        store
            .append(
                t,
                inc,
                vec![envelope(
                    seq,
                    AgentEvent::QuestionAsked {
                        request_id: key.request_id.clone(),
                        questions: vec![atrium_protocol::agent::Question {
                            id: "q1".into(),
                            prompt: "Which one?".into(),
                            options: vec![],
                            multi_select: false,
                            allow_text: true,
                        }],
                    },
                )],
            )
            .await
            .unwrap();
    } else {
        store
            .requests()
            .open_approval(
                &key,
                &Binding {
                    turn: 1,
                    tool_name: "Bash".into(),
                    tool_kind: ToolKind::Execute,
                    input_sha256: "ab".repeat(32),
                    context: PolicyContext {
                        rules_revision: 0,
                        preset: Preset::Normal,
                    },
                    title: Some("Run ls".into()),
                    remember_matcher: None,
                    unread: None,
                },
            )
            .await
            .unwrap();
        store
            .append(
                t,
                inc,
                vec![envelope(
                    seq,
                    AgentEvent::ApprovalRequested {
                        request_id: key.request_id.clone(),
                        call_id: None,
                        name: "Bash".into(),
                        kind: ToolKind::Execute,
                        title: Some("Run ls".into()),
                        input: serde_json::json!({}),
                        reason: None,
                        rememberable: false,
                        unread: None,
                    },
                )],
            )
            .await
            .unwrap();
    }
}

async fn fatal_error(store: &SqliteStore, t: &ThreadId, inc: u32, seq: u64) {
    store
        .append(
            t,
            inc,
            vec![envelope(
                seq,
                AgentEvent::Error {
                    message: "boom".into(),
                    fatal: true,
                    details: vec![],
                },
            )],
        )
        .await
        .unwrap();
}

/// What the merged inbox makes of the thread, against the stored fields.
async fn inbox_agrees(
    store: &SqliteStore,
    t: &ThreadId,
    want: atrium_protocol::thread::InboxReason,
    detail: Option<&str>,
) -> atrium_protocol::thread::ThreadSummary {
    let s = store.thread(t).await.unwrap().unwrap();
    let items = atrium_core::attention::rank_inbox(std::slice::from_ref(&s), None);
    assert_eq!(items.len(), 1, "{s:?}");
    assert_eq!(items[0].reason, want, "{s:?}");
    assert_eq!(Some(items[0].since_ms), s.attention_since_ms, "{s:?}");
    assert_eq!(items[0].detail, s.attention_detail, "{s:?}");
    assert_eq!(s.attention_detail.as_deref(), detail, "{s:?}");
    s
}

/// The store's reason is the inbox's: by thread state, not by counters.
#[tokio::test]
async fn s12_store_reason_matches_the_inbox_reason() {
    use atrium_protocol::thread::InboxReason as R;

    // A pending approval, a pending question.
    let fx = Fx::new();
    let store = fx.open().await;
    let (t, inc) = thread_in_worktree(&store).await;
    start_turn(&store, &t, inc, 1).await;
    open_request(&store, &t, inc, 100, false).await;
    inbox_agrees(&store, &t, R::Approval, Some("Run ls")).await;

    // A fatal error with the approval still unresolved: Failed, with the
    // error's own message and time, not the approval's.
    fatal_error(&store, &t, inc, 101).await;
    let s = inbox_agrees(&store, &t, R::Failed, Some("boom")).await;
    assert_eq!(s.attention_since_ms, Some(10_101));
    assert_eq!(s.pending_approvals, 1);

    let fx = Fx::new();
    let store = fx.open().await;
    let (t, inc) = thread_in_worktree(&store).await;
    start_turn(&store, &t, inc, 1).await;
    open_request(&store, &t, inc, 100, true).await;
    inbox_agrees(&store, &t, R::Question, Some("Which one?")).await;
    fatal_error(&store, &t, inc, 101).await;
    let s = inbox_agrees(&store, &t, R::Failed, Some("boom")).await;
    assert_eq!(s.attention_since_ms, Some(10_101));

    // An unverified interruption with a request pending: cleanup, no detail.
    for question in [false, true] {
        let fx = Fx::new();
        let store = fx.open().await;
        let (t, inc) = thread_in_worktree(&store).await;
        start_turn(&store, &t, inc, 1).await;
        open_request(&store, &t, inc, 100, question).await;
        store
            .signal(
                &t,
                Signal::Recovered {
                    cleanup: Cleanup::Unverified,
                },
            )
            .await
            .unwrap();
        let s = inbox_agrees(&store, &t, R::CleanupUnverified, None).await;
        assert!(s.attention_since_ms.is_some());
        // Reopened: the same.
        drop(store);
        let store = fx.open().await;
        inbox_agrees(&store, &t, R::CleanupUnverified, None).await;
    }

    // A request resolved while Failed changes nothing about the failure.
    let fx = Fx::new();
    let store = fx.open().await;
    let (t, inc) = thread_in_worktree(&store).await;
    start_turn(&store, &t, inc, 1).await;
    open_request(&store, &t, inc, 100, false).await;
    fatal_error(&store, &t, inc, 101).await;
    store
        .append(
            &t,
            inc,
            vec![envelope(
                102,
                AgentEvent::RequestResolved {
                    request_id: "r100".into(),
                    outcome: RequestOutcome::Cancelled,
                },
            )],
        )
        .await
        .unwrap();
    let s = inbox_agrees(&store, &t, R::Failed, Some("boom")).await;
    assert_eq!(s.attention_since_ms, Some(10_101));
}

fn inline_message(id: &str, text: &str) -> AgentEvent {
    AgentEvent::MessageCompleted {
        message_id: id.into(),
        kind: MessageKind::Assistant,
        body: MessageBody::Inline { text: text.into() },
        elapsed_ms: None,
    }
}

async fn reply_since_column(fx: &Fx, t: &ThreadId) -> Option<i64> {
    raw(&fx.db())
        .query_row(
            "SELECT reply_since_ms FROM threads WHERE thread_id = ?1",
            [&t.0],
            |r| r.get(0),
        )
        .unwrap()
}

/// CR-34: the reply's own start survives a checks flag that outranks it.
#[tokio::test]
async fn s12_reply_time_survives_the_flag() {
    use sha2::{Digest, Sha256};
    let fx = Fx::new();
    let store = fx.open().await;
    seed(&store).await;
    let ws = store.workspaces();
    let (t, inc) = thread_in_worktree(&store).await;
    start_turn(&store, &t, inc, 1).await;

    // Streamed output begins at its first delta (10_010), not its completion.
    let delta = |seq: u64, text: &str| {
        envelope(
            seq,
            AgentEvent::MessageDelta {
                message_id: "s".into(),
                kind: MessageKind::Assistant,
                text: text.into(),
            },
        )
    };
    store
        .append(&t, inc, vec![delta(10, "hel"), delta(11, "lo")])
        .await
        .unwrap();
    assert_eq!(attn(&store, &t).await, (Some(10_010), None));
    store
        .append(
            &t,
            inc,
            vec![envelope(
                12,
                AgentEvent::MessageCompleted {
                    message_id: "s".into(),
                    kind: MessageKind::Assistant,
                    body: MessageBody::Streamed {
                        chars: 5,
                        deltas: 2,
                        sha256: Sha256::digest(b"hello")
                            .iter()
                            .map(|b| format!("{b:02x}"))
                            .collect(),
                    },
                    elapsed_ms: None,
                },
            )],
        )
        .await
        .unwrap();
    // Several unread messages: the oldest start stays.
    store
        .append(&t, inc, vec![envelope(13, inline_message("m2", "two"))])
        .await
        .unwrap();
    complete_turn(&store, &t, inc, 1).await;
    assert_eq!(attn(&store, &t).await, (Some(10_010), None));
    assert_eq!(reply_since_column(&fx, &t).await, Some(10_010));

    // The flag outranks the reply; more output arrives meanwhile.
    let r1 = run_rec(1, "wt_1", after_turn(&t, inc, 1));
    queue(&ws, &r1).await;
    ws.finish_run(&failed_checks(&r1, 5_000)).await.unwrap();
    assert_eq!(
        attn(&store, &t).await,
        (Some(5_000), names_detail("lint, test"))
    );
    store
        .append(&t, inc, vec![envelope(14, inline_message("m3", "three"))])
        .await
        .unwrap();
    assert_eq!(reply_since_column(&fx, &t).await, Some(10_010));

    // A reopen before the flag clears.
    drop(ws);
    drop(store);
    let store = fx.open().await;
    let ws = store.workspaces();
    assert_eq!(reply_since_column(&fx, &t).await, Some(10_010));
    let pass = run_rec(2, "wt_1", CheckTrigger::Manual);
    queue(&ws, &pass).await;
    ws.finish_run(&passed(&pass)).await.unwrap();
    assert_eq!(attn(&store, &t).await, (Some(10_010), None));

    // Reading clears it.
    store.mark_read(&t).await.unwrap();
    assert_eq!(attn(&store, &t).await, (None, None));
    assert_eq!(reply_since_column(&fx, &t).await, None);

    // A reply that first arrives while a flag is set has its own start.
    let r3 = run_rec(3, "wt_1", after_turn(&t, inc, 1));
    queue(&ws, &r3).await;
    ws.finish_run(&failed_checks(&r3, 7_000)).await.unwrap();
    assert_eq!(
        attn(&store, &t).await,
        (Some(7_000), names_detail("lint, test"))
    );
    store
        .append(&t, inc, vec![envelope(20, inline_message("m4", "four"))])
        .await
        .unwrap();
    store
        .append(&t, inc, vec![envelope(21, inline_message("m5", "five"))])
        .await
        .unwrap();
    assert_eq!(reply_since_column(&fx, &t).await, Some(10_020));
    let pass2 = run_rec(4, "wt_1", CheckTrigger::Manual);
    queue(&ws, &pass2).await;
    ws.finish_run(&passed(&pass2)).await.unwrap();
    assert_eq!(attn(&store, &t).await, (Some(10_020), None));
}
