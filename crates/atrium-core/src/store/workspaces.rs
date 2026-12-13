//! `WorkspaceStore` over migration 0002 (M2 stage 1 contract §3.6, S12, S13, S15).
//!
//! Every write is one transaction on the writer thread; reads use the pooled
//! read-only connections. **Closing writes keep working while the store is
//! read-only** (requirement 3): `finish_run`, `put_terminal` and
//! `put_git_op` with an ended state, `process_confirm`, `process_clear`,
//! `process_retire_unverified` and `add_block`. Everything else is refused
//! with `ReadOnly` like the M1 writes.
//!
//! The store never touches log files: methods that delete runs return the
//! runs' log folders (`<data_dir>/checks/<run_id>`) after the rows are gone,
//! and the caller unlinks them (S15: rows first, then files).

use std::collections::HashSet;
use std::ffi::OsString;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use atrium_agents::BoxFuture;
use atrium_host::supervise::{ProcessId, ProcessIdentity, ProcessOwner};
use atrium_protocol::checks::{
    CheckResult, CheckRunId, CheckRunState, CheckRunSummary, CheckTrigger, RunOutcome,
};
use atrium_protocol::git::{GitOpId, GitOpState, GitOpSummary};
use atrium_protocol::limits;
use atrium_protocol::terminal::{TerminalId, TerminalState};
use atrium_protocol::thread::ThreadId;
use atrium_protocol::workspace::{
    Block, BlockId, RootId, WorkspaceId, WorkspaceSettings, WorktreeId,
};
use rusqlite::{Connection, OptionalExtension, Row, params};

use super::codec::{enum_str, from_json, str_enum, to_json};
use super::writer::{Writer, clear_checks_flags, set_checks_flag};
use super::{Shared, now_ms, sql_err};
use crate::{
    LeafId, ProcessRecord, RootRecord, RunRecord, StoreError, StoreResult, TerminalRecord,
    WorkspaceRecord, WorkspaceStore, WorktreeRecord,
};

pub(crate) struct Workspaces {
    pub(super) shared: Arc<Shared>,
}

// ---------------------------------------------------------------------------
// Encoding helpers
// ---------------------------------------------------------------------------

fn path_blob(p: &Path) -> Vec<u8> {
    p.as_os_str().as_bytes().to_vec()
}

fn blob_path(b: Vec<u8>) -> PathBuf {
    PathBuf::from(OsString::from_vec(b))
}

fn unknown(what: &str, id: &str) -> StoreError {
    StoreError::Sqlite(format!("unknown {what} {id}"))
}

fn exists(conn: &Connection, sql: &str, p: impl rusqlite::Params) -> StoreResult<bool> {
    conn.prepare_cached(sql)
        .map_err(sql_err)?
        .exists(p)
        .map_err(sql_err)
}

// ---------------------------------------------------------------------------
// Reads
// ---------------------------------------------------------------------------

fn roots_of(conn: &Connection, workspace: &str) -> StoreResult<Vec<RootRecord>> {
    let mut stmt = conn
        .prepare_cached(
            "SELECT root_id, position, path, common_dir, trusted_sha256 FROM roots \
             WHERE workspace_id = ?1 ORDER BY position",
        )
        .map_err(sql_err)?;
    let mut rows = stmt.query([workspace]).map_err(sql_err)?;
    let mut out = Vec::new();
    while let Some(r) = rows.next().map_err(sql_err)? {
        out.push(RootRecord {
            root_id: RootId(r.get(0).map_err(sql_err)?),
            position: r.get(1).map_err(sql_err)?,
            path: blob_path(r.get(2).map_err(sql_err)?),
            common_dir: blob_path(r.get(3).map_err(sql_err)?),
            trusted_sha256: r.get(4).map_err(sql_err)?,
        });
    }
    Ok(out)
}

fn workspace_from_row(conn: &Connection, r: &Row<'_>) -> StoreResult<WorkspaceRecord> {
    let id: String = r.get(0).map_err(sql_err)?;
    let settings: String = r.get(2).map_err(sql_err)?;
    let roots = roots_of(conn, &id)?;
    Ok(WorkspaceRecord {
        workspace_id: WorkspaceId(id),
        name: r.get(1).map_err(sql_err)?,
        settings: from_json(&settings)?,
        roots,
        created_ms: r.get::<_, i64>(3).map_err(sql_err)? as u64,
        updated_ms: r.get::<_, i64>(4).map_err(sql_err)? as u64,
    })
}

fn load_workspace(conn: &Connection, id: &WorkspaceId) -> StoreResult<Option<WorkspaceRecord>> {
    let mut stmt = conn
        .prepare_cached(
            "SELECT workspace_id, name, settings, created_ms, updated_ms FROM workspaces \
             WHERE workspace_id = ?1",
        )
        .map_err(sql_err)?;
    let mut rows = stmt.query([&id.0]).map_err(sql_err)?;
    match rows.next().map_err(sql_err)? {
        Some(r) => Ok(Some(workspace_from_row(conn, r)?)),
        None => Ok(None),
    }
}

fn load_workspaces(conn: &Connection) -> StoreResult<Vec<WorkspaceRecord>> {
    let mut stmt = conn
        .prepare_cached(
            "SELECT workspace_id, name, settings, created_ms, updated_ms FROM workspaces \
             ORDER BY created_ms, rowid",
        )
        .map_err(sql_err)?;
    let mut rows = stmt.query([]).map_err(sql_err)?;
    let mut out = Vec::new();
    while let Some(r) = rows.next().map_err(sql_err)? {
        out.push(workspace_from_row(conn, r)?);
    }
    Ok(out)
}

fn load_worktrees(conn: &Connection) -> StoreResult<Vec<WorktreeRecord>> {
    let mut stmt = conn
        .prepare_cached(
            "SELECT worktree_id, root_id, path, kind, branch, base, leaf_dev, leaf_ino, state, \
             op, verdict_seq, created_ms, updated_ms FROM worktrees ORDER BY created_ms, rowid",
        )
        .map_err(sql_err)?;
    let mut rows = stmt.query([]).map_err(sql_err)?;
    let mut out = Vec::new();
    while let Some(r) = rows.next().map_err(sql_err)? {
        let kind: String = r.get(3).map_err(sql_err)?;
        let base: Option<String> = r.get(5).map_err(sql_err)?;
        let dev: Option<i64> = r.get(6).map_err(sql_err)?;
        let ino: Option<i64> = r.get(7).map_err(sql_err)?;
        let state: String = r.get(8).map_err(sql_err)?;
        let op: Option<String> = r.get(9).map_err(sql_err)?;
        out.push(WorktreeRecord {
            worktree_id: WorktreeId(r.get(0).map_err(sql_err)?),
            root_id: RootId(r.get(1).map_err(sql_err)?),
            path: blob_path(r.get(2).map_err(sql_err)?),
            kind: str_enum(&kind)?,
            branch: r.get(4).map_err(sql_err)?,
            base: base.map(|s| from_json(&s)).transpose()?,
            leaf: match (dev, ino) {
                (Some(d), Some(i)) => Some(LeafId {
                    dev: d as u64,
                    ino: i as u64,
                }),
                _ => None,
            },
            state: from_json(&state)?,
            op: op.map(|s| from_json(&s)).transpose()?,
            verdict_seq: r.get::<_, i64>(10).map_err(sql_err)? as u64,
            created_ms: r.get::<_, i64>(11).map_err(sql_err)? as u64,
            updated_ms: r.get::<_, i64>(12).map_err(sql_err)? as u64,
        });
    }
    Ok(out)
}

const RUN_COLS: &str = "seq, run_id, workspace_id, worktree_id, thread_id, run_trigger, state, \
    complete, config_sha256, slot, changed_during_run, cleanup, queued_ms, started_ms, finished_ms";

fn results_of(conn: &Connection, run_id: &str) -> StoreResult<Vec<CheckResult>> {
    let mut stmt = conn
        .prepare_cached(
            "SELECT name, status, duration_ms, output_bytes, dropped_bytes, log_error \
             FROM check_results WHERE run_id = ?1 ORDER BY position",
        )
        .map_err(sql_err)?;
    let mut rows = stmt.query([run_id]).map_err(sql_err)?;
    let mut out = Vec::new();
    while let Some(r) = rows.next().map_err(sql_err)? {
        let status: String = r.get(1).map_err(sql_err)?;
        out.push(CheckResult {
            name: r.get(0).map_err(sql_err)?,
            status: from_json(&status)?,
            duration_ms: r
                .get::<_, Option<i64>>(2)
                .map_err(sql_err)?
                .map(|v| v as u64),
            output_bytes: r.get::<_, i64>(3).map_err(sql_err)? as u64,
            dropped_bytes: r.get::<_, i64>(4).map_err(sql_err)? as u64,
            log_error: r.get::<_, i64>(5).map_err(sql_err)? != 0,
        });
    }
    Ok(out)
}

fn run_from_row(conn: &Connection, r: &Row<'_>) -> StoreResult<CheckRunSummary> {
    let run_id: String = r.get(1).map_err(sql_err)?;
    let trigger: String = r.get(5).map_err(sql_err)?;
    let state: String = r.get(6).map_err(sql_err)?;
    let cleanup: Option<String> = r.get(11).map_err(sql_err)?;
    let results = results_of(conn, &run_id)?;
    Ok(CheckRunSummary {
        seq: r.get::<_, i64>(0).map_err(sql_err)? as u64,
        run_id: CheckRunId(run_id),
        workspace_id: WorkspaceId(r.get(2).map_err(sql_err)?),
        worktree_id: WorktreeId(r.get(3).map_err(sql_err)?),
        thread_id: r
            .get::<_, Option<String>>(4)
            .map_err(sql_err)?
            .map(ThreadId),
        trigger: from_json(&trigger)?,
        state: from_json(&state)?,
        results,
        complete: r.get::<_, i64>(7).map_err(sql_err)? != 0,
        config_sha256: r.get(8).map_err(sql_err)?,
        slot: r.get(9).map_err(sql_err)?,
        changed_during_run: r
            .get::<_, Option<i64>>(10)
            .map_err(sql_err)?
            .map(|v| v != 0),
        cleanup: cleanup.map(|s| str_enum(&s)).transpose()?,
        queued_at_ms: r.get::<_, i64>(12).map_err(sql_err)? as u64,
        started_at_ms: r
            .get::<_, Option<i64>>(13)
            .map_err(sql_err)?
            .map(|v| v as u64),
        finished_at_ms: r
            .get::<_, Option<i64>>(14)
            .map_err(sql_err)?
            .map(|v| v as u64),
    })
}

/// A worktree's runs, newest (highest `seq`) first.
fn load_runs(conn: &Connection, worktree: &WorktreeId) -> StoreResult<Vec<CheckRunSummary>> {
    let sql = format!("SELECT {RUN_COLS} FROM check_runs WHERE worktree_id = ?1 ORDER BY seq DESC");
    let mut stmt = conn.prepare_cached(&sql).map_err(sql_err)?;
    let mut rows = stmt.query([&worktree.0]).map_err(sql_err)?;
    let mut out = Vec::new();
    while let Some(r) = rows.next().map_err(sql_err)? {
        out.push(run_from_row(conn, r)?);
    }
    Ok(out)
}

/// Queued and running runs, oldest (lowest `seq`) first.
fn load_open_runs(conn: &Connection) -> StoreResult<Vec<RunRecord>> {
    let sql = format!(
        "SELECT {RUN_COLS}, config, selected FROM check_runs WHERE finished = 0 ORDER BY seq"
    );
    let mut stmt = conn.prepare_cached(&sql).map_err(sql_err)?;
    let mut rows = stmt.query([]).map_err(sql_err)?;
    let mut out = Vec::new();
    while let Some(r) = rows.next().map_err(sql_err)? {
        let config: String = r.get(15).map_err(sql_err)?;
        let selected: String = r.get(16).map_err(sql_err)?;
        out.push(RunRecord {
            summary: run_from_row(conn, r)?,
            config: from_json(&config)?,
            selected: from_json(&selected)?,
        });
    }
    Ok(out)
}

fn load_run_ids(conn: &Connection) -> StoreResult<HashSet<CheckRunId>> {
    let mut stmt = conn
        .prepare_cached("SELECT run_id FROM check_runs")
        .map_err(sql_err)?;
    let mut rows = stmt.query([]).map_err(sql_err)?;
    let mut out = HashSet::new();
    while let Some(r) = rows.next().map_err(sql_err)? {
        out.insert(CheckRunId(r.get(0).map_err(sql_err)?));
    }
    Ok(out)
}

fn load_git_ops(conn: &Connection) -> StoreResult<Vec<GitOpSummary>> {
    let mut stmt = conn
        .prepare_cached(
            "SELECT op_id, worktree_id, kind, state, started_ms, finished_ms FROM git_ops \
             ORDER BY started_ms, rowid",
        )
        .map_err(sql_err)?;
    let mut rows = stmt.query([]).map_err(sql_err)?;
    let mut out = Vec::new();
    while let Some(r) = rows.next().map_err(sql_err)? {
        let kind: String = r.get(2).map_err(sql_err)?;
        let state: String = r.get(3).map_err(sql_err)?;
        out.push(GitOpSummary {
            op_id: GitOpId(r.get(0).map_err(sql_err)?),
            worktree_id: WorktreeId(r.get(1).map_err(sql_err)?),
            kind: str_enum(&kind)?,
            state: from_json(&state)?,
            started_at_ms: r.get::<_, i64>(4).map_err(sql_err)? as u64,
            finished_at_ms: r
                .get::<_, Option<i64>>(5)
                .map_err(sql_err)?
                .map(|v| v as u64),
        });
    }
    Ok(out)
}

fn load_terminals(conn: &Connection) -> StoreResult<Vec<TerminalRecord>> {
    let mut stmt = conn
        .prepare_cached(
            "SELECT terminal_id, worktree_id, thread_id, state, created_ms FROM terminals \
             ORDER BY created_ms, rowid",
        )
        .map_err(sql_err)?;
    let mut rows = stmt.query([]).map_err(sql_err)?;
    let mut out = Vec::new();
    while let Some(r) = rows.next().map_err(sql_err)? {
        let state: String = r.get(3).map_err(sql_err)?;
        out.push(TerminalRecord {
            terminal_id: TerminalId(r.get(0).map_err(sql_err)?),
            worktree_id: WorktreeId(r.get(1).map_err(sql_err)?),
            thread_id: r
                .get::<_, Option<String>>(2)
                .map_err(sql_err)?
                .map(ThreadId),
            state: from_json(&state)?,
            created_ms: r.get::<_, i64>(4).map_err(sql_err)? as u64,
        });
    }
    Ok(out)
}

fn load_processes(conn: &Connection) -> StoreResult<Vec<ProcessRecord>> {
    let mut stmt = conn
        .prepare_cached(
            "SELECT process_id, owner, identity, started_ms FROM processes ORDER BY process_id",
        )
        .map_err(sql_err)?;
    let mut rows = stmt.query([]).map_err(sql_err)?;
    let mut out = Vec::new();
    while let Some(r) = rows.next().map_err(sql_err)? {
        let owner: String = r.get(1).map_err(sql_err)?;
        let identity: Option<String> = r.get(2).map_err(sql_err)?;
        out.push(ProcessRecord {
            id: ProcessId(r.get(0).map_err(sql_err)?),
            owner: from_json::<ProcessOwner>(&owner)?,
            identity: identity
                .map(|s| from_json::<ProcessIdentity>(&s))
                .transpose()?,
            started_ms: r.get::<_, i64>(3).map_err(sql_err)? as u64,
        });
    }
    Ok(out)
}

fn load_blocks(conn: &Connection) -> StoreResult<Vec<Block>> {
    let mut stmt = conn
        .prepare_cached(
            "SELECT block_id, resource, kind, since_ms FROM blocks ORDER BY since_ms, rowid",
        )
        .map_err(sql_err)?;
    let mut rows = stmt.query([]).map_err(sql_err)?;
    let mut out = Vec::new();
    while let Some(r) = rows.next().map_err(sql_err)? {
        let resource: String = r.get(1).map_err(sql_err)?;
        let kind: String = r.get(2).map_err(sql_err)?;
        out.push(Block {
            block_id: BlockId(r.get(0).map_err(sql_err)?),
            resource: from_json(&resource)?,
            kind: from_json(&kind)?,
            since_ms: r.get::<_, i64>(3).map_err(sql_err)? as u64,
        });
    }
    Ok(out)
}

// ---------------------------------------------------------------------------
// Removal (S13)
// ---------------------------------------------------------------------------

/// Refuses with `Busy` while a queued or running run, a running git op, a
/// running terminal, a process row or a block belongs to any of `worktrees`,
/// to any of `roots` or (when given) to a slot of `workspace`.
fn ensure_idle(
    tx: &Connection,
    what: &str,
    roots: &[&str],
    worktrees: &[String],
    workspace: Option<&str>,
) -> StoreResult<()> {
    let busy = |why: &str| Err(StoreError::Busy(format!("{what}: {why}")));
    for wt in worktrees {
        if exists(
            tx,
            "SELECT 1 FROM check_runs WHERE worktree_id = ?1 AND finished = 0",
            [wt],
        )? {
            return busy("a check run is queued or running");
        }
        if exists(
            tx,
            "SELECT 1 FROM git_ops WHERE worktree_id = ?1 \
             AND json_extract(state, '$.type') = 'running'",
            [wt],
        )? {
            return busy("a git operation is running");
        }
        if exists(
            tx,
            "SELECT 1 FROM terminals WHERE worktree_id = ?1 \
             AND json_extract(state, '$.type') != 'exited'",
            [wt],
        )? {
            return busy("a terminal is running");
        }
        // A live agent session (an unfinished `sessions` row) of a thread
        // in the worktree, archived or not.
        if exists(
            tx,
            "SELECT 1 FROM sessions s JOIN threads t ON t.thread_id = s.thread_id \
             WHERE t.worktree_id = ?1 AND s.ended_ms IS NULL",
            [wt],
        )? {
            return busy("an agent session is live");
        }
        if exists(
            tx,
            "SELECT 1 FROM processes WHERE json_extract(owner, '$.worktree') = ?1",
            [wt],
        )? {
            return busy("a process is recorded");
        }
        if exists(
            tx,
            "SELECT 1 FROM blocks WHERE json_extract(resource, '$.type') = 'worktree' \
             AND json_extract(resource, '$.worktree_id') = ?1",
            [wt],
        )? {
            return busy("a block names it");
        }
    }
    for root in roots {
        if exists(
            tx,
            "SELECT 1 FROM processes WHERE json_extract(owner, '$.root') = ?1",
            [root],
        )? {
            return busy("a process is recorded");
        }
        if exists(
            tx,
            "SELECT 1 FROM blocks WHERE json_extract(resource, '$.type') = 'root' \
             AND json_extract(resource, '$.root_id') = ?1",
            [root],
        )? {
            return busy("a block names it");
        }
    }
    if let Some(ws) = workspace
        && exists(
            tx,
            "SELECT 1 FROM blocks WHERE json_extract(resource, '$.type') = 'slot' \
             AND json_extract(resource, '$.workspace_id') = ?1",
            [ws],
        )?
    {
        return busy("a block names one of its slots");
    }
    Ok(())
}

fn worktree_ids_of_root(tx: &Connection, root: &str) -> StoreResult<Vec<String>> {
    let mut stmt = tx
        .prepare_cached("SELECT worktree_id FROM worktrees WHERE root_id = ?1")
        .map_err(sql_err)?;
    stmt.query_map([root], |r| r.get::<_, String>(0))
        .map_err(sql_err)?
        .collect::<Result<_, _>>()
        .map_err(sql_err)
}

/// Deletes runs `ids` (rows only) and clears the threads' flags that point
/// at them. Returns their log folders.
fn delete_runs(tx: &Connection, checks_dir: &Path, ids: &[String]) -> StoreResult<Vec<PathBuf>> {
    let mut dirs = Vec::with_capacity(ids.len());
    for id in ids {
        // Clears the flag and recomputes the thread's attention, while the
        // run row still exists to find the thread by.
        clear_checks_flags(tx, "t.checks_failed_run = ?1", &[id], now_ms())?;
        tx.prepare_cached("DELETE FROM check_results WHERE run_id = ?1")
            .map_err(sql_err)?
            .execute([id])
            .map_err(sql_err)?;
        tx.prepare_cached("DELETE FROM check_runs WHERE run_id = ?1")
            .map_err(sql_err)?
            .execute([id])
            .map_err(sql_err)?;
        dirs.push(checks_dir.join(id));
    }
    Ok(dirs)
}

/// Deletes a worktree's finished history and its row, and archives its
/// threads (their `checks_failed_run` is cleared with the runs).
fn delete_worktree(tx: &Connection, checks_dir: &Path, wt: &str) -> StoreResult<Vec<PathBuf>> {
    let ids: Vec<String> = tx
        .prepare_cached("SELECT run_id FROM check_runs WHERE worktree_id = ?1")
        .map_err(sql_err)?
        .query_map([wt], |r| r.get::<_, String>(0))
        .map_err(sql_err)?
        .collect::<Result<_, _>>()
        .map_err(sql_err)?;
    let dirs = delete_runs(tx, checks_dir, &ids)?;
    for sql in [
        "DELETE FROM git_ops WHERE worktree_id = ?1",
        "DELETE FROM terminals WHERE worktree_id = ?1",
        "UPDATE threads SET archived = 1 WHERE worktree_id = ?1",
        "DELETE FROM worktrees WHERE worktree_id = ?1",
    ] {
        tx.prepare_cached(sql)
            .map_err(sql_err)?
            .execute([wt])
            .map_err(sql_err)?;
    }
    Ok(dirs)
}

// ---------------------------------------------------------------------------
// Writer methods
// ---------------------------------------------------------------------------

fn insert_root(tx: &Connection, workspace: &str, root: &RootRecord) -> StoreResult<()> {
    if exists(
        tx,
        "SELECT 1 FROM roots WHERE path = ?1",
        [path_blob(&root.path)],
    )? {
        return Err(StoreError::Busy(format!(
            "{} is already a root of a workspace",
            root.path.display()
        )));
    }
    let count: i64 = tx
        .query_row(
            "SELECT COUNT(*) FROM roots WHERE workspace_id = ?1",
            [workspace],
            |r| r.get(0),
        )
        .map_err(sql_err)?;
    if count as usize >= limits::MAX_ROOTS_PER_WORKSPACE {
        return Err(StoreError::Busy(format!(
            "a workspace has at most {} roots",
            limits::MAX_ROOTS_PER_WORKSPACE
        )));
    }
    tx.prepare_cached(
        "INSERT INTO roots (root_id, workspace_id, position, path, common_dir, trusted_sha256) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
    )
    .map_err(sql_err)?
    .execute(params![
        root.root_id.0,
        workspace,
        root.position,
        path_blob(&root.path),
        path_blob(&root.common_dir),
        root.trusted_sha256
    ])
    .map_err(sql_err)?;
    Ok(())
}

fn write_results(tx: &Connection, run_id: &str, results: &[CheckResult]) -> StoreResult<()> {
    tx.prepare_cached("DELETE FROM check_results WHERE run_id = ?1")
        .map_err(sql_err)?
        .execute([run_id])
        .map_err(sql_err)?;
    let mut ins = tx
        .prepare_cached(
            "INSERT INTO check_results (run_id, position, name, status, duration_ms, \
             output_bytes, dropped_bytes, log_error) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
        )
        .map_err(sql_err)?;
    for (i, r) in results.iter().enumerate() {
        ins.execute(params![
            run_id,
            i as i64,
            r.name,
            to_json(&r.status)?,
            r.duration_ms.map(|v| v as i64),
            r.output_bytes as i64,
            r.dropped_bytes as i64,
            r.log_error as i64
        ])
        .map_err(sql_err)?;
    }
    Ok(())
}

fn is_finished(state: &CheckRunState) -> bool {
    matches!(state, CheckRunState::Finished { .. })
}

impl Writer {
    fn ws_create(&mut self, ws: WorkspaceRecord) -> StoreResult<()> {
        self.writable()?;
        if ws.roots.len() > limits::MAX_ROOTS_PER_WORKSPACE {
            return Err(StoreError::Busy(format!(
                "a workspace has at most {} roots",
                limits::MAX_ROOTS_PER_WORKSPACE
            )));
        }
        let tx = self.tx()?;
        tx.execute(
            "INSERT INTO workspaces (workspace_id, name, settings, created_ms, updated_ms) \
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![
                ws.workspace_id.0,
                ws.name,
                to_json(&ws.settings)?,
                ws.created_ms as i64,
                ws.updated_ms as i64
            ],
        )
        .map_err(sql_err)?;
        for root in &ws.roots {
            insert_root(&tx, &ws.workspace_id.0, root)?;
        }
        tx.commit().map_err(sql_err)
    }

    fn ws_update(
        &mut self,
        id: &WorkspaceId,
        name: Option<String>,
        settings: Option<WorkspaceSettings>,
    ) -> StoreResult<WorkspaceRecord> {
        self.writable()?;
        let tx = self.tx()?;
        let mut ws = load_workspace(&tx, id)?.ok_or_else(|| unknown("workspace", &id.0))?;
        if let Some(n) = name {
            ws.name = n;
        }
        if let Some(s) = settings {
            ws.settings = s;
        }
        ws.updated_ms = now_ms().max(ws.updated_ms);
        tx.execute(
            "UPDATE workspaces SET name = ?2, settings = ?3, updated_ms = ?4 \
             WHERE workspace_id = ?1",
            params![id.0, ws.name, to_json(&ws.settings)?, ws.updated_ms as i64],
        )
        .map_err(sql_err)?;
        tx.commit().map_err(sql_err)?;
        Ok(ws)
    }

    fn ws_add_root(&mut self, id: &WorkspaceId, root: RootRecord) -> StoreResult<WorkspaceRecord> {
        self.writable()?;
        let tx = self.tx()?;
        let ws = load_workspace(&tx, id)?.ok_or_else(|| unknown("workspace", &id.0))?;
        insert_root(&tx, &id.0, &root)?;
        tx.execute(
            "UPDATE workspaces SET updated_ms = ?2 WHERE workspace_id = ?1",
            params![id.0, now_ms().max(ws.updated_ms) as i64],
        )
        .map_err(sql_err)?;
        let out = load_workspace(&tx, id)?.ok_or_else(|| unknown("workspace", &id.0))?;
        tx.commit().map_err(sql_err)?;
        Ok(out)
    }

    /// Removes `roots` of `workspace` (and the workspace itself when
    /// `whole`), or refuses with `Busy` and changes nothing.
    fn ws_remove(&mut self, id: &WorkspaceId, only: Option<&RootId>) -> StoreResult<Vec<PathBuf>> {
        self.writable()?;
        let checks_dir = self.checks_dir.clone();
        let tx = self.tx()?;
        let ws = load_workspace(&tx, id)?.ok_or_else(|| unknown("workspace", &id.0))?;
        let roots: Vec<&RootRecord> = match only {
            Some(r) => vec![
                ws.roots
                    .iter()
                    .find(|x| &x.root_id == r)
                    .ok_or_else(|| unknown("root", &r.0))?,
            ],
            None => ws.roots.iter().collect(),
        };
        let mut worktrees = Vec::new();
        for r in &roots {
            worktrees.extend(worktree_ids_of_root(&tx, &r.root_id.0)?);
        }
        let root_ids: Vec<&str> = roots.iter().map(|r| r.root_id.0.as_str()).collect();
        let what = match only {
            Some(r) => format!("root {}", r.0),
            None => format!("workspace {}", id.0),
        };
        ensure_idle(
            &tx,
            &what,
            &root_ids,
            &worktrees,
            only.is_none().then_some(id.0.as_str()),
        )?;
        let mut dirs = Vec::new();
        for wt in &worktrees {
            dirs.extend(delete_worktree(&tx, &checks_dir, wt)?);
        }
        for r in &root_ids {
            tx.execute("DELETE FROM roots WHERE root_id = ?1", [r])
                .map_err(sql_err)?;
        }
        if only.is_none() {
            tx.execute("DELETE FROM workspaces WHERE workspace_id = ?1", [&id.0])
                .map_err(sql_err)?;
        } else {
            tx.execute(
                "UPDATE workspaces SET updated_ms = ?2 WHERE workspace_id = ?1",
                params![id.0, now_ms().max(ws.updated_ms) as i64],
            )
            .map_err(sql_err)?;
        }
        tx.commit().map_err(sql_err)?;
        Ok(dirs)
    }

    fn ws_set_trusted(&mut self, root: &RootId, sha256: &str) -> StoreResult<()> {
        self.writable()?;
        let n = self
            .conn
            .execute(
                "UPDATE roots SET trusted_sha256 = ?2 WHERE root_id = ?1",
                params![root.0, sha256],
            )
            .map_err(sql_err)?;
        if n == 0 {
            return Err(unknown("root", &root.0));
        }
        Ok(())
    }

    fn ws_put_worktree(&mut self, wt: &WorktreeRecord) -> StoreResult<()> {
        self.writable()?;
        let tx = self.tx()?;
        if exists(
            &tx,
            "SELECT 1 FROM worktrees WHERE path = ?1 AND worktree_id != ?2",
            params![path_blob(&wt.path), wt.worktree_id.0],
        )? {
            return Err(StoreError::Busy(format!(
                "{} already belongs to a worktree",
                wt.path.display()
            )));
        }
        // `verdict_seq` is never written here: a new row starts at 0 and
        // only `finish_run` raises it (S12). `created_ms` is the first
        // insert's.
        tx.execute(
            "INSERT INTO worktrees (worktree_id, root_id, path, kind, branch, base, leaf_dev, \
             leaf_ino, state, op, verdict_seq, created_ms, updated_ms) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, 0, ?11, ?12) \
             ON CONFLICT (worktree_id) DO UPDATE SET root_id = excluded.root_id, \
             path = excluded.path, kind = excluded.kind, branch = excluded.branch, \
             base = excluded.base, leaf_dev = excluded.leaf_dev, leaf_ino = excluded.leaf_ino, \
             state = excluded.state, op = excluded.op, updated_ms = excluded.updated_ms",
            params![
                wt.worktree_id.0,
                wt.root_id.0,
                path_blob(&wt.path),
                enum_str(&wt.kind),
                wt.branch,
                wt.base.as_ref().map(to_json).transpose()?,
                wt.leaf.map(|l| l.dev as i64),
                wt.leaf.map(|l| l.ino as i64),
                to_json(&wt.state)?,
                wt.op.as_ref().map(to_json).transpose()?,
                wt.created_ms as i64,
                wt.updated_ms as i64
            ],
        )
        .map_err(sql_err)?;
        tx.commit().map_err(sql_err)
    }

    fn ws_remove_worktree(&mut self, id: &WorktreeId) -> StoreResult<Vec<PathBuf>> {
        self.writable()?;
        let checks_dir = self.checks_dir.clone();
        let tx = self.tx()?;
        let root: String = tx
            .query_row(
                "SELECT root_id FROM worktrees WHERE worktree_id = ?1",
                [&id.0],
                |r| r.get(0),
            )
            .optional()
            .map_err(sql_err)?
            .ok_or_else(|| unknown("worktree", &id.0))?;
        // A root's block or process also stops removing its worktrees (S13).
        ensure_idle(
            &tx,
            &format!("worktree {}", id.0),
            &[root.as_str()],
            std::slice::from_ref(&id.0),
            None,
        )?;
        let dirs = delete_worktree(&tx, &checks_dir, &id.0)?;
        tx.commit().map_err(sql_err)?;
        Ok(dirs)
    }

    fn ws_insert_run(&mut self, run: &RunRecord) -> StoreResult<u64> {
        self.writable()?;
        let s = &run.summary;
        let tx = self.tx()?;
        tx.execute(
            "INSERT INTO check_runs (run_id, workspace_id, worktree_id, thread_id, run_trigger, \
             state, finished, complete, config, config_sha256, selected, slot, \
             changed_during_run, cleanup, queued_ms, started_ms, finished_ms) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17)",
            params![
                s.run_id.0,
                s.workspace_id.0,
                s.worktree_id.0,
                s.thread_id.as_ref().map(|t| t.0.clone()),
                to_json(&s.trigger)?,
                to_json(&s.state)?,
                is_finished(&s.state) as i64,
                s.complete as i64,
                to_json(&run.config)?,
                s.config_sha256,
                to_json(&run.selected)?,
                s.slot,
                s.changed_during_run.map(|b| b as i64),
                s.cleanup.as_ref().map(enum_str),
                s.queued_at_ms as i64,
                s.started_at_ms.map(|v| v as i64),
                s.finished_at_ms.map(|v| v as i64),
            ],
        )
        .map_err(sql_err)?;
        let seq = tx.last_insert_rowid();
        write_results(&tx, &s.run_id.0, &s.results)?;
        tx.commit().map_err(sql_err)?;
        Ok(seq as u64)
    }

    fn ws_update_run(&mut self, run: &CheckRunSummary) -> StoreResult<()> {
        if is_finished(&run.state) {
            return Err(StoreError::Sqlite(
                "update_run can't end a run: use finish_run".into(),
            ));
        }
        self.writable()?;
        let tx = self.tx()?;
        let finished: Option<i64> = tx
            .query_row(
                "SELECT finished FROM check_runs WHERE run_id = ?1",
                [&run.run_id.0],
                |r| r.get(0),
            )
            .optional()
            .map_err(sql_err)?;
        match finished {
            None => return Err(unknown("run", &run.run_id.0)),
            // A late update after the run ended changes nothing.
            Some(1) => return Ok(()),
            Some(_) => {}
        }
        tx.execute(
            "UPDATE check_runs SET state = ?2, complete = ?3, slot = ?4, \
             changed_during_run = ?5, cleanup = ?6, started_ms = ?7, finished_ms = ?8 \
             WHERE run_id = ?1",
            params![
                run.run_id.0,
                to_json(&run.state)?,
                run.complete as i64,
                run.slot,
                run.changed_during_run.map(|b| b as i64),
                run.cleanup.as_ref().map(enum_str),
                run.started_at_ms.map(|v| v as i64),
                run.finished_at_ms.map(|v| v as i64),
            ],
        )
        .map_err(sql_err)?;
        write_results(&tx, &run.run_id.0, &run.results)?;
        tx.commit().map_err(sql_err)
    }

    /// S12 and S15, in one transaction. Works while read-only.
    fn ws_finish_run(&mut self, run: &CheckRunSummary) -> StoreResult<Vec<PathBuf>> {
        let CheckRunState::Finished { outcome } = &run.state else {
            return Err(StoreError::Sqlite(
                "finish_run needs a Finished state".into(),
            ));
        };
        let checks_dir = self.checks_dir.clone();
        let tx = self.tx()?;
        let stored: Option<(i64, i64, String, String)> = tx
            .query_row(
                "SELECT seq, finished, worktree_id, run_trigger FROM check_runs WHERE run_id = ?1",
                [&run.run_id.0],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .optional()
            .map_err(sql_err)?;
        let (seq, finished, worktree, trigger) =
            stored.ok_or_else(|| unknown("run", &run.run_id.0))?;
        if finished != 0 {
            // Already ended: the first end stands.
            return Ok(Vec::new());
        }
        let trigger: CheckTrigger = from_json(&trigger)?;
        tx.execute(
            "UPDATE check_runs SET state = ?2, finished = 1, complete = ?3, slot = ?4, \
             changed_during_run = ?5, cleanup = ?6, started_ms = ?7, finished_ms = ?8 \
             WHERE run_id = ?1",
            params![
                run.run_id.0,
                to_json(&run.state)?,
                run.complete as i64,
                run.slot,
                run.changed_during_run.map(|b| b as i64),
                run.cleanup.as_ref().map(enum_str),
                run.started_at_ms.map(|v| v as i64),
                run.finished_at_ms
                    .map(|v| v as i64)
                    .or(Some(now_ms() as i64)),
            ],
        )
        .map_err(sql_err)?;
        write_results(&tx, &run.run_id.0, &run.results)?;

        // S12: only a complete Passed or Failed run, newer than the
        // worktree's watermark, is a verdict.
        let verdict = run.complete && matches!(outcome, RunOutcome::Passed | RunOutcome::Failed);
        let watermark: Option<i64> = tx
            .query_row(
                "SELECT verdict_seq FROM worktrees WHERE worktree_id = ?1",
                [&worktree],
                |r| r.get(0),
            )
            .optional()
            .map_err(sql_err)?;
        if verdict
            && let Some(watermark) = watermark
            && seq > watermark
        {
            tx.execute(
                "UPDATE worktrees SET verdict_seq = ?2 WHERE worktree_id = ?1",
                params![worktree, seq],
            )
            .map_err(sql_err)?;
            clear_checks_flags(
                &tx,
                "t.worktree_id = ?1 AND r.seq < ?2",
                &[&worktree, &seq],
                now_ms(),
            )?;
            if matches!(outcome, RunOutcome::Failed)
                && let CheckTrigger::AfterTurn {
                    thread_id,
                    incarnation,
                    turn,
                } = &trigger
                && is_latest_completed_turn(&tx, &worktree, thread_id, *incarnation, *turn)?
            {
                set_checks_flag(&tx, thread_id, Some(&run.run_id.0), now_ms())?;
            }
        }

        // S15: finished runs past the cap go, newest kept; rows first (the
        // caller unlinks the returned folders after this commit).
        let pruned: Vec<String> = tx
            .prepare_cached(
                "SELECT run_id FROM check_runs WHERE worktree_id = ?1 AND finished = 1 \
                 ORDER BY seq DESC LIMIT -1 OFFSET ?2",
            )
            .map_err(sql_err)?
            .query_map(
                params![worktree, limits::CHECK_RUNS_KEPT_PER_WORKTREE as i64],
                |r| r.get::<_, String>(0),
            )
            .map_err(sql_err)?
            .collect::<Result<_, _>>()
            .map_err(sql_err)?;
        let dirs = delete_runs(&tx, &checks_dir, &pruned)?;
        tx.commit().map_err(sql_err)?;
        Ok(dirs)
    }

    fn ws_put_git_op(&mut self, op: &GitOpSummary) -> StoreResult<()> {
        if !matches!(op.state, GitOpState::Finished { .. }) {
            self.writable()?;
        }
        let tx = self.tx()?;
        tx.execute(
            "INSERT INTO git_ops (op_id, worktree_id, kind, state, started_ms, finished_ms) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6) ON CONFLICT (op_id) DO UPDATE SET \
             worktree_id = excluded.worktree_id, kind = excluded.kind, state = excluded.state, \
             started_ms = excluded.started_ms, finished_ms = excluded.finished_ms",
            params![
                op.op_id.0,
                op.worktree_id.0,
                enum_str(&op.kind),
                to_json(&op.state)?,
                op.started_at_ms as i64,
                op.finished_at_ms.map(|v| v as i64)
            ],
        )
        .map_err(sql_err)?;
        tx.execute(
            "DELETE FROM git_ops WHERE worktree_id = ?1 \
             AND json_extract(state, '$.type') = 'finished' AND rowid NOT IN (\
               SELECT rowid FROM git_ops WHERE worktree_id = ?1 \
               AND json_extract(state, '$.type') = 'finished' \
               ORDER BY started_ms DESC, rowid DESC LIMIT ?2)",
            params![op.worktree_id.0, limits::GIT_OPS_KEPT_PER_WORKTREE as i64],
        )
        .map_err(sql_err)?;
        tx.commit().map_err(sql_err)
    }

    fn ws_put_terminal(&mut self, t: &TerminalRecord) -> StoreResult<()> {
        if !matches!(t.state, TerminalState::Exited { .. }) {
            self.writable()?;
        }
        let tx = self.tx()?;
        tx.execute(
            "INSERT INTO terminals (terminal_id, worktree_id, thread_id, state, created_ms) \
             VALUES (?1, ?2, ?3, ?4, ?5) ON CONFLICT (terminal_id) DO UPDATE SET \
             worktree_id = excluded.worktree_id, thread_id = excluded.thread_id, \
             state = excluded.state",
            params![
                t.terminal_id.0,
                t.worktree_id.0,
                t.thread_id.as_ref().map(|t| t.0.clone()),
                to_json(&t.state)?,
                t.created_ms as i64
            ],
        )
        .map_err(sql_err)?;
        tx.execute(
            "DELETE FROM terminals WHERE json_extract(state, '$.type') = 'exited' \
             AND rowid NOT IN (SELECT rowid FROM terminals \
               WHERE json_extract(state, '$.type') = 'exited' \
               ORDER BY created_ms DESC, rowid DESC LIMIT ?1)",
            [limits::TERMINALS_EXITED_KEPT as i64],
        )
        .map_err(sql_err)?;
        tx.commit().map_err(sql_err)
    }

    fn ws_process_intent(&mut self, owner: &ProcessOwner) -> StoreResult<ProcessId> {
        self.writable()?;
        let tx = self.tx()?;
        tx.execute(
            "INSERT INTO processes (owner, started_ms) VALUES (?1, ?2)",
            params![to_json(owner)?, now_ms() as i64],
        )
        .map_err(sql_err)?;
        let id = tx.last_insert_rowid();
        tx.commit().map_err(sql_err)?;
        Ok(ProcessId(id))
    }

    fn ws_process_confirm(&mut self, id: ProcessId, identity: &ProcessIdentity) -> StoreResult<()> {
        let n = self
            .conn
            .execute(
                "UPDATE processes SET identity = ?2 WHERE process_id = ?1",
                params![id.0, to_json(identity)?],
            )
            .map_err(sql_err)?;
        if n == 0 {
            return Err(unknown("process", &id.0.to_string()));
        }
        Ok(())
    }

    fn ws_process_clear(&mut self, id: ProcessId) -> StoreResult<()> {
        self.conn
            .execute("DELETE FROM processes WHERE process_id = ?1", [id.0])
            .map_err(sql_err)?;
        Ok(())
    }

    fn ws_retire_unverified(&mut self, id: ProcessId, blocks: &[Block]) -> StoreResult<()> {
        let tx = self.tx()?;
        for b in blocks {
            insert_block(&tx, b)?;
        }
        tx.execute("DELETE FROM processes WHERE process_id = ?1", [id.0])
            .map_err(sql_err)?;
        tx.commit().map_err(sql_err)
    }
}

fn insert_block(tx: &Connection, b: &Block) -> StoreResult<()> {
    tx.execute(
        "INSERT INTO blocks (block_id, resource, kind, since_ms) VALUES (?1, ?2, ?3, ?4)",
        params![
            b.block_id.0,
            to_json(&b.resource)?,
            to_json(&b.kind)?,
            b.since_ms as i64
        ],
    )
    .map_err(sql_err)?;
    Ok(())
}

/// S12: `(incarnation, turn)` is the thread's latest turn, and it has
/// completed (a turn started since would have cleared the flag).
fn is_latest_completed_turn(
    tx: &Connection,
    worktree: &str,
    thread: &ThreadId,
    incarnation: u32,
    turn: u32,
) -> StoreResult<bool> {
    if !exists(
        tx,
        "SELECT 1 FROM threads WHERE thread_id = ?1 AND worktree_id = ?2 AND archived = 0",
        params![thread.0, worktree],
    )? {
        return Ok(false);
    }
    let latest: Option<(u32, u32, Option<i64>)> = tx
        .query_row(
            "SELECT incarnation, turn, completed_ms FROM turns WHERE thread_id = ?1 \
             ORDER BY incarnation DESC, turn DESC LIMIT 1",
            [&thread.0],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()
        .map_err(sql_err)?;
    Ok(matches!(latest, Some((i, t, Some(_))) if i == incarnation && t == turn))
}

// ---------------------------------------------------------------------------
// The trait
// ---------------------------------------------------------------------------

impl WorkspaceStore for Workspaces {
    fn create_workspace(&self, ws: WorkspaceRecord) -> BoxFuture<'_, StoreResult<()>> {
        self.shared.call(move |w| w.ws_create(ws))
    }

    fn update_workspace(
        &self,
        id: &WorkspaceId,
        name: Option<String>,
        settings: Option<WorkspaceSettings>,
    ) -> BoxFuture<'_, StoreResult<WorkspaceRecord>> {
        let id = id.clone();
        self.shared.call(move |w| w.ws_update(&id, name, settings))
    }

    fn add_root(
        &self,
        id: &WorkspaceId,
        root: RootRecord,
    ) -> BoxFuture<'_, StoreResult<WorkspaceRecord>> {
        let id = id.clone();
        self.shared.call(move |w| w.ws_add_root(&id, root))
    }

    fn remove_root(
        &self,
        id: &WorkspaceId,
        root: &RootId,
    ) -> BoxFuture<'_, StoreResult<Vec<PathBuf>>> {
        let id = id.clone();
        let root = root.clone();
        self.shared.call(move |w| w.ws_remove(&id, Some(&root)))
    }

    fn remove_workspace(&self, id: &WorkspaceId) -> BoxFuture<'_, StoreResult<Vec<PathBuf>>> {
        let id = id.clone();
        self.shared.call(move |w| w.ws_remove(&id, None))
    }

    fn set_trusted(&self, root: &RootId, sha256: &str) -> BoxFuture<'_, StoreResult<()>> {
        let root = root.clone();
        let sha256 = sha256.to_owned();
        self.shared.call(move |w| w.ws_set_trusted(&root, &sha256))
    }

    fn workspaces(&self) -> BoxFuture<'_, StoreResult<Vec<WorkspaceRecord>>> {
        self.shared.read(load_workspaces)
    }

    fn put_worktree(&self, wt: &WorktreeRecord) -> BoxFuture<'_, StoreResult<()>> {
        let wt = wt.clone();
        self.shared.call(move |w| w.ws_put_worktree(&wt))
    }

    fn remove_worktree_record(&self, id: &WorktreeId) -> BoxFuture<'_, StoreResult<Vec<PathBuf>>> {
        let id = id.clone();
        self.shared.call(move |w| w.ws_remove_worktree(&id))
    }

    fn worktrees(&self) -> BoxFuture<'_, StoreResult<Vec<WorktreeRecord>>> {
        self.shared.read(load_worktrees)
    }

    fn insert_run(&self, run: &RunRecord) -> BoxFuture<'_, StoreResult<u64>> {
        let run = run.clone();
        self.shared.call(move |w| w.ws_insert_run(&run))
    }

    fn update_run(&self, run: &CheckRunSummary) -> BoxFuture<'_, StoreResult<()>> {
        let run = run.clone();
        self.shared.call(move |w| w.ws_update_run(&run))
    }

    fn finish_run(&self, run: &CheckRunSummary) -> BoxFuture<'_, StoreResult<Vec<PathBuf>>> {
        let run = run.clone();
        self.shared.call(move |w| w.ws_finish_run(&run))
    }

    fn runs(&self, worktree: &WorktreeId) -> BoxFuture<'_, StoreResult<Vec<CheckRunSummary>>> {
        let worktree = worktree.clone();
        self.shared.read(move |c| load_runs(c, &worktree))
    }

    fn open_runs(&self) -> BoxFuture<'_, StoreResult<Vec<RunRecord>>> {
        self.shared.read(load_open_runs)
    }

    fn run_ids(&self) -> BoxFuture<'_, StoreResult<HashSet<CheckRunId>>> {
        self.shared.read(load_run_ids)
    }

    fn put_git_op(&self, op: &GitOpSummary) -> BoxFuture<'_, StoreResult<()>> {
        let op = op.clone();
        self.shared.call(move |w| w.ws_put_git_op(&op))
    }

    fn git_ops(&self) -> BoxFuture<'_, StoreResult<Vec<GitOpSummary>>> {
        self.shared.read(load_git_ops)
    }

    fn put_terminal(&self, t: &TerminalRecord) -> BoxFuture<'_, StoreResult<()>> {
        let t = t.clone();
        self.shared.call(move |w| w.ws_put_terminal(&t))
    }

    fn terminals(&self) -> BoxFuture<'_, StoreResult<Vec<TerminalRecord>>> {
        self.shared.read(load_terminals)
    }

    fn process_intent(&self, owner: &ProcessOwner) -> BoxFuture<'_, StoreResult<ProcessId>> {
        let owner = owner.clone();
        self.shared.call(move |w| w.ws_process_intent(&owner))
    }

    fn process_confirm(
        &self,
        id: ProcessId,
        identity: &ProcessIdentity,
    ) -> BoxFuture<'_, StoreResult<()>> {
        let identity = identity.clone();
        self.shared
            .call(move |w| w.ws_process_confirm(id, &identity))
    }

    fn process_clear(&self, id: ProcessId) -> BoxFuture<'_, StoreResult<()>> {
        self.shared.call(move |w| w.ws_process_clear(id))
    }

    fn process_retire_unverified(
        &self,
        id: ProcessId,
        blocks: &[Block],
    ) -> BoxFuture<'_, StoreResult<()>> {
        let blocks = blocks.to_vec();
        self.shared
            .call(move |w| w.ws_retire_unverified(id, &blocks))
    }

    fn processes(&self) -> BoxFuture<'_, StoreResult<Vec<ProcessRecord>>> {
        self.shared.read(load_processes)
    }

    fn add_block(&self, block: &Block) -> BoxFuture<'_, StoreResult<()>> {
        let block = block.clone();
        self.shared.call(move |w| {
            let tx = w.tx()?;
            insert_block(&tx, &block)?;
            tx.commit().map_err(sql_err)
        })
    }

    fn remove_block(&self, id: &BlockId) -> BoxFuture<'_, StoreResult<()>> {
        let id = id.clone();
        self.shared.call(move |w| {
            w.writable()?;
            w.conn
                .execute("DELETE FROM blocks WHERE block_id = ?1", [&id.0])
                .map_err(sql_err)?;
            Ok(())
        })
    }

    fn blocks(&self) -> BoxFuture<'_, StoreResult<Vec<Block>>> {
        self.shared.read(load_blocks)
    }
}
