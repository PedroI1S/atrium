-- Atrium store, migration 0002: workspaces (M2 stage 1 contract
-- `m2-stage1.md` §3.6). Contract: changes go through a change request.
-- Registering and applying it is M2S1-05's. Times are Unix milliseconds.
-- JSON columns hold atrium-protocol / atrium-host types, serialized with
-- serde_json. Paths are BLOBs of the OS bytes (lossless). u64 values that
-- may exceed i64 (device and inode numbers) are stored bit-cast.

-- Threads in a worktree (NULL: Home), and the failed check run their latest
-- turn is flagged for (S12). No foreign keys: archived threads outlive the
-- worktree record, and pruning clears `checks_failed_run`.
ALTER TABLE threads ADD COLUMN worktree_id TEXT;
ALTER TABLE threads ADD COLUMN checks_failed_run TEXT;
-- When the current unread reply began (CR-34): kept while it stays unread,
-- cleared on MarkRead, so a checks flag that outranks the reply never loses it.
ALTER TABLE threads ADD COLUMN reply_since_ms INTEGER;
CREATE INDEX threads_by_worktree ON threads (worktree_id) WHERE worktree_id IS NOT NULL;

CREATE TABLE workspaces (
    workspace_id  TEXT PRIMARY KEY,
    name          TEXT NOT NULL,
    settings      TEXT NOT NULL,                -- WorkspaceSettings (JSON)
    created_ms    INTEGER NOT NULL,
    updated_ms    INTEGER NOT NULL
);

-- Removing a root deletes its row, so every row is live: paths are unique.
CREATE TABLE roots (
    root_id         TEXT PRIMARY KEY,
    workspace_id    TEXT NOT NULL REFERENCES workspaces(workspace_id),
    position        INTEGER NOT NULL,
    path            BLOB NOT NULL UNIQUE,       -- canonical main worktree
    common_dir      BLOB NOT NULL,
    trusted_sha256  TEXT,                       -- S2
    UNIQUE (workspace_id, position)
);

-- Removing a worktree deletes its row (`remove_worktree_record`), so every
-- row is live: paths are unique.
CREATE TABLE worktrees (
    worktree_id  TEXT PRIMARY KEY,
    root_id      TEXT NOT NULL REFERENCES roots(root_id),
    path         BLOB NOT NULL UNIQUE,
    kind         TEXT NOT NULL,                 -- WorktreeKind
    branch       TEXT,
    base         TEXT,                          -- BaseRef (JSON)
    leaf_dev     INTEGER,                       -- LeafId (Owned), for the record's life (S7)
    leaf_ino     INTEGER,
    state        TEXT NOT NULL,                 -- WorktreeState (JSON)
    op           TEXT,                          -- WorktreeOp (JSON), while one is in progress
    verdict_seq  INTEGER NOT NULL DEFAULT 0,    -- S12 watermark; only finish_run raises it
    created_ms   INTEGER NOT NULL,
    updated_ms   INTEGER NOT NULL
);
CREATE INDEX worktrees_by_root ON worktrees (root_id);

-- `seq` is the durable enqueue order (S12). Finished runs past
-- CHECK_RUNS_KEPT_PER_WORKTREE are pruned; queued and running ones never are
-- (S15). Logs are files under data_dir/checks/<run_id>/<position>.log.
CREATE TABLE check_runs (
    seq                 INTEGER PRIMARY KEY AUTOINCREMENT,
    run_id              TEXT NOT NULL UNIQUE,
    workspace_id        TEXT NOT NULL REFERENCES workspaces(workspace_id),
    worktree_id         TEXT NOT NULL REFERENCES worktrees(worktree_id),
    thread_id           TEXT,
    run_trigger         TEXT NOT NULL,          -- CheckTrigger (JSON)
    state               TEXT NOT NULL,          -- CheckRunState (JSON)
    finished            INTEGER NOT NULL DEFAULT 0,
    complete            INTEGER NOT NULL,
    config              TEXT NOT NULL,          -- RunConfig (JSON), frozen at enqueue (S2)
    config_sha256       TEXT NOT NULL,
    selected            TEXT NOT NULL,          -- [String] (JSON)
    slot                INTEGER,
    changed_during_run  INTEGER,                -- NULL: unknown
    cleanup             TEXT,                   -- Cleanup
    queued_ms           INTEGER NOT NULL,
    started_ms          INTEGER,
    finished_ms         INTEGER
);
CREATE INDEX check_runs_by_worktree ON check_runs (worktree_id, seq);
CREATE INDEX check_runs_open ON check_runs (seq) WHERE finished = 0;

-- Result 0 is `prepare` when the run has one.
CREATE TABLE check_results (
    run_id         TEXT NOT NULL REFERENCES check_runs(run_id) ON DELETE CASCADE,
    position       INTEGER NOT NULL,
    name           TEXT NOT NULL,
    status         TEXT NOT NULL,               -- CheckStatus (JSON)
    duration_ms    INTEGER,
    output_bytes   INTEGER NOT NULL DEFAULT 0,
    dropped_bytes  INTEGER NOT NULL DEFAULT 0,
    log_error      INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (run_id, position)
);

-- Finished ops past GIT_OPS_KEPT_PER_WORKTREE are pruned.
CREATE TABLE git_ops (
    op_id        TEXT PRIMARY KEY,
    worktree_id  TEXT NOT NULL REFERENCES worktrees(worktree_id),
    kind         TEXT NOT NULL,                 -- GitOpKind
    state        TEXT NOT NULL,                 -- GitOpState (JSON)
    started_ms   INTEGER NOT NULL,
    finished_ms  INTEGER
);
CREATE INDEX git_ops_by_worktree ON git_ops (worktree_id, started_ms);

-- Exited terminals past TERMINALS_EXITED_KEPT are pruned. Size, title and
-- stream state are never stored.
CREATE TABLE terminals (
    terminal_id  TEXT PRIMARY KEY,
    worktree_id  TEXT NOT NULL REFERENCES worktrees(worktree_id),
    thread_id    TEXT,
    state        TEXT NOT NULL,                 -- TerminalState (JSON)
    created_ms   INTEGER NOT NULL
);
CREATE INDEX terminals_by_worktree ON terminals (worktree_id);

-- A row exists only while its process's cleanup is pending (S13): cleared
-- after a verified cleanup, or retired together with its blocks.
CREATE TABLE processes (
    process_id  INTEGER PRIMARY KEY AUTOINCREMENT,   -- ProcessId
    owner       TEXT NOT NULL,                       -- ProcessOwner (JSON)
    identity    TEXT,                                -- ProcessIdentity (JSON); NULL until confirm
    started_ms  INTEGER NOT NULL
);

-- Independent records, each lifted on its own; never dropped (S13).
CREATE TABLE blocks (
    block_id  TEXT PRIMARY KEY,
    resource  TEXT NOT NULL,                    -- BlockedResource (JSON)
    kind      TEXT NOT NULL,                    -- BlockKind (JSON)
    since_ms  INTEGER NOT NULL
);
