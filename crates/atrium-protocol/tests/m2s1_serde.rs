//! M2 stage 1 serde shapes (contract `docs/contracts/m2-stage1.md`): the JSON
//! of every new type, `StartThread` without `location`, `Hello` without
//! `replace`, and S14's largest instances.
//!
//! Shapes are written out as JSON literals, so a rename or a changed tag fails
//! here before it reaches the TypeScript bindings.

use atrium_protocol::agent::*;
use atrium_protocol::checks::*;
use atrium_protocol::git::*;
use atrium_protocol::limits::*;
use atrium_protocol::policy::*;
use atrium_protocol::terminal::*;
use atrium_protocol::thread::*;
use atrium_protocol::wire::*;
use atrium_protocol::workspace::*;
use serde_json::{Value, json};

fn round_trip<T>(value: &T, expected: Value)
where
    T: serde::Serialize + serde::de::DeserializeOwned + PartialEq + std::fmt::Debug,
{
    assert_eq!(serde_json::to_value(value).unwrap(), expected);
    assert_eq!(&serde_json::from_value::<T>(expected).unwrap(), value);
}

fn s(text: &str) -> String {
    text.to_string()
}

fn hex(c: char) -> String {
    std::iter::repeat_n(c, 64).collect()
}

// ---------------------------------------------------------------------------
// workspace.rs
// ---------------------------------------------------------------------------

fn workspace_shapes() {
    round_trip(
        &WorkspaceId(s("ws_0123456789abcdef")),
        json!("ws_0123456789abcdef"),
    );
    round_trip(
        &RootId(s("rt_0123456789abcdef")),
        json!("rt_0123456789abcdef"),
    );
    round_trip(
        &WorktreeId(s("wt_0123456789abcdef")),
        json!("wt_0123456789abcdef"),
    );
    round_trip(
        &BlockId(s("blk_0123456789abcdef")),
        json!("blk_0123456789abcdef"),
    );

    round_trip(&RunAfter::Turn, json!("turn"));
    round_trip(&RunAfter::Done, json!("done"));
    round_trip(&RunAfter::Manual, json!("manual"));

    round_trip(&ConfigState::Missing, json!({"type": "missing"}));
    round_trip(
        &ConfigState::TooLarge { bytes: 300_000 },
        json!({"type": "too_large", "bytes": 300000}),
    );
    let present = ConfigState::Present {
        sha256: hex('a'),
        trusted: true,
        errors: vec![ConfigError {
            line: Some(3),
            message: s("bad key"),
        }],
        checks: vec![s("fmt"), s("test")],
        run_after: RunAfter::Turn,
        notices: vec![s("note")],
    };
    round_trip(
        &present,
        json!({
            "type": "present",
            "sha256": hex('a'),
            "trusted": true,
            "errors": [{"line": 3, "message": "bad key"}],
            "checks": ["fmt", "test"],
            "run_after": "turn",
            "notices": ["note"]
        }),
    );
    round_trip(
        &ConfigError {
            line: None,
            message: s("m"),
        },
        json!({"line": null, "message": "m"}),
    );

    let settings = WorkspaceSettings {
        default_preset: Preset::Careful,
        auto_checks: true,
        runner_slots: 2,
        notify_checks_failed: false,
    };
    round_trip(
        &settings,
        json!({
            "default_preset": "careful",
            "auto_checks": true,
            "runner_slots": 2,
            "notify_checks_failed": false
        }),
    );
    round_trip(
        &WorkspaceSettings::default(),
        json!({
            "default_preset": "normal",
            "auto_checks": false,
            "runner_slots": 1,
            "notify_checks_failed": true
        }),
    );

    let root = RootSummary {
        root_id: RootId(s("rt_1")),
        path: s("/work/repo"),
        config: ConfigState::Missing,
        omitted_worktrees: 2,
    };
    round_trip(
        &root,
        json!({
            "root_id": "rt_1",
            "path": "/work/repo",
            "config": {"type": "missing"},
            "omitted_worktrees": 2
        }),
    );
    round_trip(
        &WorkspaceSummary {
            workspace_id: WorkspaceId(s("ws_1")),
            name: s("Atrium"),
            roots: vec![root],
            settings,
            created_at_ms: 10,
            updated_at_ms: 20,
        },
        json!({
            "workspace_id": "ws_1",
            "name": "Atrium",
            "roots": [{
                "root_id": "rt_1",
                "path": "/work/repo",
                "config": {"type": "missing"},
                "omitted_worktrees": 2
            }],
            "settings": {
                "default_preset": "careful",
                "auto_checks": true,
                "runner_slots": 2,
                "notify_checks_failed": false
            },
            "created_at_ms": 10,
            "updated_at_ms": 20
        }),
    );

    round_trip(&WorktreeKind::Main, json!("main"));
    round_trip(&WorktreeKind::Owned, json!("owned"));
    round_trip(&WorktreeKind::Discovered, json!("discovered"));
    round_trip(
        &BaseRef {
            name: s("main"),
            commit: hex('b'),
        },
        json!({"name": "main", "commit": hex('b')}),
    );
    round_trip(&WorktreeState::Creating, json!({"type": "creating"}));
    round_trip(&WorktreeState::Ready, json!({"type": "ready"}));
    round_trip(&WorktreeState::Missing, json!({"type": "missing"}));
    round_trip(&WorktreeState::Removing, json!({"type": "removing"}));
    round_trip(
        &WorktreeState::Failed { message: s("boom") },
        json!({"type": "failed", "message": "boom"}),
    );
    round_trip(&BranchDeletion::Keep, json!("keep"));
    round_trip(&BranchDeletion::IfMerged, json!("if_merged"));
    round_trip(&BranchDeletion::Force, json!("force"));

    let bare = WorktreeSummary {
        worktree_id: WorktreeId(s("wt_1")),
        workspace_id: WorkspaceId(s("ws_1")),
        root_id: RootId(s("rt_1")),
        path: s("/work/repo"),
        kind: WorktreeKind::Main,
        branch: None,
        head: None,
        base: None,
        state: WorktreeState::Ready,
        git: None,
        checks: None,
        threads: vec![],
        updated_at_ms: 5,
    };
    round_trip(
        &bare,
        json!({
            "worktree_id": "wt_1",
            "workspace_id": "ws_1",
            "root_id": "rt_1",
            "path": "/work/repo",
            "kind": "main",
            "branch": null,
            "head": null,
            "base": null,
            "state": {"type": "ready"},
            "git": null,
            "checks": null,
            "threads": [],
            "updated_at_ms": 5
        }),
    );
    let full = WorktreeSummary {
        kind: WorktreeKind::Owned,
        branch: Some(s("feature")),
        head: Some(hex('c')),
        base: Some(BaseRef {
            name: s("main"),
            commit: hex('b'),
        }),
        git: Some(git_summary()),
        checks: Some(checks_summary()),
        threads: vec![ThreadId(s("thr_1"))],
        ..bare
    };
    round_trip(
        &full,
        json!({
            "worktree_id": "wt_1",
            "workspace_id": "ws_1",
            "root_id": "rt_1",
            "path": "/work/repo",
            "kind": "owned",
            "branch": "feature",
            "head": hex('c'),
            "base": {"name": "main", "commit": hex('b')},
            "state": {"type": "ready"},
            "git": git_summary_json(),
            "checks": checks_summary_json(),
            "threads": ["thr_1"],
            "updated_at_ms": 5
        }),
    );

    round_trip(
        &BlockedResource::Worktree {
            worktree_id: WorktreeId(s("wt_1")),
        },
        json!({"type": "worktree", "worktree_id": "wt_1"}),
    );
    round_trip(
        &BlockedResource::Root {
            root_id: RootId(s("rt_1")),
        },
        json!({"type": "root", "root_id": "rt_1"}),
    );
    round_trip(
        &BlockedResource::Slot {
            workspace_id: WorkspaceId(s("ws_1")),
            slot: 3,
        },
        json!({"type": "slot", "workspace_id": "ws_1", "slot": 3}),
    );
    round_trip(
        &BlockedResource::Path { path: s("/p") },
        json!({"type": "path", "path": "/p"}),
    );
    round_trip(
        &BlockKind::CleanupUnverified { message: s("m") },
        json!({"type": "cleanup_unverified", "message": "m"}),
    );
    round_trip(
        &BlockKind::LockFile {
            path: s("/x/index.lock"),
        },
        json!({"type": "lock_file", "path": "/x/index.lock"}),
    );
    round_trip(
        &BlockKind::MergeResidue {
            op_id: GitOpId(s("op_1")),
            message: s("m"),
        },
        json!({"type": "merge_residue", "op_id": "op_1", "message": "m"}),
    );
    round_trip(
        &Block {
            block_id: BlockId(s("blk_1")),
            resource: BlockedResource::Path { path: s("/p") },
            kind: BlockKind::LockFile { path: s("/p/l") },
            since_ms: 9,
        },
        json!({
            "block_id": "blk_1",
            "resource": {"type": "path", "path": "/p"},
            "kind": {"type": "lock_file", "path": "/p/l"},
            "since_ms": 9
        }),
    );

    round_trip(
        &ConfigFile {
            text: Some(s("[checks]")),
            sha256: Some(hex('d')),
            state: ConfigState::Missing,
        },
        json!({"text": "[checks]", "sha256": hex('d'), "state": {"type": "missing"}}),
    );
    round_trip(
        &ConfigFile {
            text: None,
            sha256: None,
            state: ConfigState::TooLarge { bytes: 1 },
        },
        json!({"text": null, "sha256": null, "state": {"type": "too_large", "bytes": 1}}),
    );
}

// ---------------------------------------------------------------------------
// git.rs
// ---------------------------------------------------------------------------

fn git_summary() -> GitSummary {
    GitSummary {
        changed_files: 4,
        additions: 10,
        deletions: 2,
        untracked: 1,
        conflicted: 0,
        ahead_of_base: Some(3),
        upstream: Some(UpstreamStatus {
            name: s("origin/feature"),
            ahead: 1,
            behind: 2,
        }),
        operation: Some(GitOperation::Rebase),
        overflow: false,
        computed_at_ms: 77,
    }
}

fn git_summary_json() -> Value {
    json!({
        "changed_files": 4,
        "additions": 10,
        "deletions": 2,
        "untracked": 1,
        "conflicted": 0,
        "ahead_of_base": 3,
        "upstream": {"name": "origin/feature", "ahead": 1, "behind": 2},
        "operation": "rebase",
        "overflow": false,
        "computed_at_ms": 77
    })
}

fn checks_summary() -> ChecksSummary {
    ChecksSummary {
        run_id: CheckRunId(s("run_1")),
        outcome: Some(RunOutcome::Failed),
        complete: true,
        changed_during_run: Some(false),
        finished_at_ms: Some(88),
    }
}

fn checks_summary_json() -> Value {
    json!({
        "run_id": "run_1",
        "outcome": {"type": "failed"},
        "complete": true,
        "changed_during_run": false,
        "finished_at_ms": 88
    })
}

fn git_shapes() {
    round_trip(
        &GitOpId(s("op_0123456789abcdef")),
        json!("op_0123456789abcdef"),
    );
    round_trip(
        &PreviewId(s("pv_0123456789abcdef")),
        json!("pv_0123456789abcdef"),
    );
    round_trip(&FileId(s("612e7478")), json!("612e7478"));

    round_trip(&git_summary(), git_summary_json());
    round_trip(
        &GitSummary {
            ahead_of_base: None,
            upstream: None,
            operation: None,
            overflow: true,
            ..git_summary()
        },
        json!({
            "changed_files": 4,
            "additions": 10,
            "deletions": 2,
            "untracked": 1,
            "conflicted": 0,
            "ahead_of_base": null,
            "upstream": null,
            "operation": null,
            "overflow": true,
            "computed_at_ms": 77
        }),
    );

    round_trip(&GitOperation::Merge, json!("merge"));
    round_trip(&GitOperation::Rebase, json!("rebase"));
    round_trip(&GitOperation::CherryPick, json!("cherry_pick"));
    round_trip(&GitOperation::Revert, json!("revert"));
    round_trip(&GitOperation::Bisect, json!("bisect"));

    round_trip(&DiffScope::SinceBase, json!("since_base"));
    round_trip(&DiffScope::Uncommitted, json!("uncommitted"));
    round_trip(
        &DiffContext::Lines { n: 3 },
        json!({"type": "lines", "n": 3}),
    );
    round_trip(&DiffContext::Full, json!({"type": "full"}));

    round_trip(&FileStatus::Added, json!("added"));
    round_trip(&FileStatus::Modified, json!("modified"));
    round_trip(&FileStatus::Deleted, json!("deleted"));
    round_trip(&FileStatus::Renamed, json!("renamed"));
    round_trip(&FileStatus::TypeChanged, json!("type_changed"));
    round_trip(&FileStatus::Untracked, json!("untracked"));
    round_trip(&FileStatus::Conflicted, json!("conflicted"));

    let file = DiffFile {
        id: FileId(s("6e6577")),
        path: s("new"),
        old_id: Some(FileId(s("6f6c64"))),
        old_path: Some(s("old")),
        status: FileStatus::Renamed,
        additions: 1,
        deletions: 2,
        binary: false,
        too_large: true,
        symlink: false,
    };
    round_trip(
        &file,
        json!({
            "id": "6e6577",
            "path": "new",
            "old_id": "6f6c64",
            "old_path": "old",
            "status": "renamed",
            "additions": 1,
            "deletions": 2,
            "binary": false,
            "too_large": true,
            "symlink": false
        }),
    );
    round_trip(
        &DiffSummary {
            scope: DiffScope::SinceBase,
            from_commit: Some(hex('e')),
            files: vec![file],
            omitted_files: 5,
            additions: 1,
            deletions: 2,
        },
        json!({
            "scope": "since_base",
            "from_commit": hex('e'),
            "files": [{
                "id": "6e6577",
                "path": "new",
                "old_id": "6f6c64",
                "old_path": "old",
                "status": "renamed",
                "additions": 1,
                "deletions": 2,
                "binary": false,
                "too_large": true,
                "symlink": false
            }],
            "omitted_files": 5,
            "additions": 1,
            "deletions": 2
        }),
    );

    round_trip(&LineKind::Context, json!("context"));
    round_trip(&LineKind::Added, json!("added"));
    round_trip(&LineKind::Removed, json!("removed"));
    round_trip(&LineKind::NoNewlineMarker, json!("no_newline_marker"));
    round_trip(
        &FileDiff {
            id: FileId(s("61")),
            hunks: vec![Hunk {
                old_start: 1,
                old_lines: 2,
                new_start: 1,
                new_lines: 3,
                header: s("fn main"),
                lines: vec![
                    DiffLine {
                        kind: LineKind::Context,
                        old_no: Some(1),
                        new_no: Some(1),
                        text: s("a"),
                        cut: false,
                    },
                    DiffLine {
                        kind: LineKind::Added,
                        old_no: None,
                        new_no: Some(2),
                        text: s("b"),
                        cut: true,
                    },
                ],
            }],
            truncated: true,
            truncated_lines: 9,
        },
        json!({
            "id": "61",
            "hunks": [{
                "old_start": 1,
                "old_lines": 2,
                "new_start": 1,
                "new_lines": 3,
                "header": "fn main",
                "lines": [
                    {"kind": "context", "old_no": 1, "new_no": 1, "text": "a", "cut": false},
                    {"kind": "added", "old_no": null, "new_no": 2, "text": "b", "cut": true}
                ]
            }],
            "truncated": true,
            "truncated_lines": 9
        }),
    );

    round_trip(
        &CommitInfo {
            author: s("A <a@example.com>"),
            head: None,
            branch: Some(s("feature")),
            operation: None,
            gh_installed: true,
        },
        json!({
            "author": "A <a@example.com>",
            "head": null,
            "branch": "feature",
            "operation": null,
            "gh_installed": true
        }),
    );
    round_trip(
        &CommitRequest {
            files: vec![FileId(s("61"))],
            message: s("msg"),
            expected_head: None,
        },
        json!({"files": ["61"], "message": "msg", "expected_head": null}),
    );
    round_trip(
        &PushPreview {
            preview_id: PreviewId(s("pv_1")),
            branch: s("feature"),
            commit: hex('1'),
            remote: s("origin"),
            url_display: s("https://example.com/r.git"),
            dest_ref: s("refs/heads/feature"),
            remote_tip: None,
            commits: Some(2),
            expires_at_ms: 99,
        },
        json!({
            "preview_id": "pv_1",
            "branch": "feature",
            "commit": hex('1'),
            "remote": "origin",
            "url_display": "https://example.com/r.git",
            "dest_ref": "refs/heads/feature",
            "remote_tip": null,
            "commits": 2,
            "expires_at_ms": 99
        }),
    );
    round_trip(&MergeMode::NoFf, json!("no_ff"));
    round_trip(&MergeMode::FfOnly, json!("ff_only"));
    round_trip(
        &MergePreview {
            preview_id: PreviewId(s("pv_2")),
            branch: s("feature"),
            branch_commit: hex('2'),
            into: s("main"),
            into_commit: hex('3'),
            main_worktree_id: WorktreeId(s("wt_main")),
            mode: MergeMode::NoFf,
            blockers: vec![s("dirty")],
            omitted_blockers: 1,
            expires_at_ms: 100,
        },
        json!({
            "preview_id": "pv_2",
            "branch": "feature",
            "branch_commit": hex('2'),
            "into": "main",
            "into_commit": hex('3'),
            "main_worktree_id": "wt_main",
            "mode": "no_ff",
            "blockers": ["dirty"],
            "omitted_blockers": 1,
            "expires_at_ms": 100
        }),
    );
    round_trip(
        &PullRequestRequest {
            base: s("main"),
            title: s("t"),
            body: s("b"),
            draft: true,
        },
        json!({"base": "main", "title": "t", "body": "b", "draft": true}),
    );

    round_trip(&GitOpKind::Commit, json!("commit"));
    round_trip(&GitOpKind::Push, json!("push"));
    round_trip(&GitOpKind::Merge, json!("merge"));
    round_trip(&GitOpKind::PullRequest, json!("pull_request"));
    round_trip(&GitRefusal::PreviewChanged, json!("preview_changed"));
    round_trip(&GitRefusal::PreviewExpired, json!("preview_expired"));
    round_trip(&GitRefusal::Precondition, json!("precondition"));
    round_trip(&GitRefusal::Invalid, json!("invalid"));
    round_trip(&GitRefusal::Busy, json!("busy"));
    round_trip(&GitRefusal::Blocked, json!("blocked"));

    let outcomes = [
        (
            GitOpOutcome::Committed { commit: hex('1') },
            json!({"type": "committed", "commit": hex('1')}),
        ),
        (
            GitOpOutcome::Pushed {
                commit: hex('1'),
                upstream_set: false,
            },
            json!({"type": "pushed", "commit": hex('1'), "upstream_set": false}),
        ),
        (
            GitOpOutcome::Merged { commit: hex('2') },
            json!({"type": "merged", "commit": hex('2')}),
        ),
        (
            GitOpOutcome::PullRequest {
                url: s("https://x/pr/1"),
            },
            json!({"type": "pull_request", "url": "https://x/pr/1"}),
        ),
        (
            GitOpOutcome::Refused {
                code: GitRefusal::Busy,
                message: s("m"),
            },
            json!({"type": "refused", "code": "busy", "message": "m"}),
        ),
        (
            GitOpOutcome::Conflict {
                paths: vec![s("a.rs")],
                omitted: 2,
                cleaned: true,
            },
            json!({"type": "conflict", "paths": ["a.rs"], "omitted": 2, "cleaned": true}),
        ),
        (
            GitOpOutcome::Failed {
                message: s("m"),
                cleaned: false,
            },
            json!({"type": "failed", "message": "m", "cleaned": false}),
        ),
        (
            GitOpOutcome::Cancelled { cleaned: true },
            json!({"type": "cancelled", "cleaned": true}),
        ),
        (
            GitOpOutcome::TimedOut { cleaned: true },
            json!({"type": "timed_out", "cleaned": true}),
        ),
        (
            GitOpOutcome::Unknown { message: s("m") },
            json!({"type": "unknown", "message": "m"}),
        ),
        (
            GitOpOutcome::Interrupted { cleaned: false },
            json!({"type": "interrupted", "cleaned": false}),
        ),
    ];
    for (outcome, expected) in outcomes {
        round_trip(&outcome, expected.clone());
        round_trip(
            &GitOpState::Finished { outcome },
            json!({"type": "finished", "outcome": expected}),
        );
    }
    round_trip(&GitOpState::Running, json!({"type": "running"}));
    round_trip(
        &GitOpSummary {
            op_id: GitOpId(s("op_1")),
            worktree_id: WorktreeId(s("wt_1")),
            kind: GitOpKind::Push,
            state: GitOpState::Running,
            started_at_ms: 1,
            finished_at_ms: None,
        },
        json!({
            "op_id": "op_1",
            "worktree_id": "wt_1",
            "kind": "push",
            "state": {"type": "running"},
            "started_at_ms": 1,
            "finished_at_ms": null
        }),
    );
}

// ---------------------------------------------------------------------------
// checks.rs
// ---------------------------------------------------------------------------

fn check_def(name: &str) -> CheckDef {
    CheckDef {
        name: s(name),
        command: s("cargo test"),
        timeout_s: 60,
    }
}

fn check_def_json(name: &str) -> Value {
    json!({"name": name, "command": "cargo test", "timeout_s": 60})
}

fn checks_shapes() {
    round_trip(
        &CheckRunId(s("run_0123456789abcdef")),
        json!("run_0123456789abcdef"),
    );
    round_trip(&check_def("test"), check_def_json("test"));
    round_trip(
        &RunConfig {
            sha256: hex('f'),
            checks: vec![check_def("test")],
            prepare: Some(check_def("prep")),
            fail_fast: true,
            env: vec![(s("K"), s("V"))],
        },
        json!({
            "sha256": hex('f'),
            "checks": [check_def_json("test")],
            "prepare": check_def_json("prep"),
            "fail_fast": true,
            "env": [["K", "V"]]
        }),
    );
    round_trip(
        &RunConfig {
            sha256: hex('f'),
            checks: vec![],
            prepare: None,
            fail_fast: false,
            env: vec![],
        },
        json!({
            "sha256": hex('f'),
            "checks": [],
            "prepare": null,
            "fail_fast": false,
            "env": []
        }),
    );

    round_trip(&CheckTrigger::Manual, json!({"type": "manual"}));
    round_trip(
        &CheckTrigger::AfterTurn {
            thread_id: ThreadId(s("thr_1")),
            incarnation: 2,
            turn: 3,
        },
        json!({"type": "after_turn", "thread_id": "thr_1", "incarnation": 2, "turn": 3}),
    );

    round_trip(&RunOutcome::Passed, json!({"type": "passed"}));
    round_trip(&RunOutcome::Failed, json!({"type": "failed"}));
    round_trip(&RunOutcome::Cancelled, json!({"type": "cancelled"}));
    round_trip(
        &RunOutcome::Superseded {
            by: CheckRunId(s("run_2")),
        },
        json!({"type": "superseded", "by": "run_2"}),
    );
    round_trip(&RunOutcome::Interrupted, json!({"type": "interrupted"}));
    round_trip(
        &RunOutcome::Error { message: s("m") },
        json!({"type": "error", "message": "m"}),
    );

    round_trip(&CheckRunState::Queued, json!({"type": "queued"}));
    round_trip(
        &CheckRunState::Running { position: 1 },
        json!({"type": "running", "position": 1}),
    );
    round_trip(
        &CheckRunState::Finished {
            outcome: RunOutcome::Passed,
        },
        json!({"type": "finished", "outcome": {"type": "passed"}}),
    );

    round_trip(&CheckStatus::Pending, json!({"type": "pending"}));
    round_trip(&CheckStatus::Running, json!({"type": "running"}));
    round_trip(&CheckStatus::Passed, json!({"type": "passed"}));
    round_trip(
        &CheckStatus::Failed {
            exit_code: Some(1),
            signal: None,
        },
        json!({"type": "failed", "exit_code": 1, "signal": null}),
    );
    round_trip(
        &CheckStatus::Failed {
            exit_code: None,
            signal: Some(9),
        },
        json!({"type": "failed", "exit_code": null, "signal": 9}),
    );
    round_trip(&CheckStatus::TimedOut, json!({"type": "timed_out"}));
    round_trip(&CheckStatus::Cancelled, json!({"type": "cancelled"}));
    round_trip(&CheckStatus::Skipped, json!({"type": "skipped"}));
    round_trip(
        &CheckStatus::Error { message: s("m") },
        json!({"type": "error", "message": "m"}),
    );

    round_trip(
        &CheckResult {
            name: s("test"),
            status: CheckStatus::Passed,
            duration_ms: Some(12),
            output_bytes: 100,
            dropped_bytes: 0,
            log_error: false,
        },
        json!({
            "name": "test",
            "status": {"type": "passed"},
            "duration_ms": 12,
            "output_bytes": 100,
            "dropped_bytes": 0,
            "log_error": false
        }),
    );

    let run = CheckRunSummary {
        run_id: CheckRunId(s("run_1")),
        seq: 7,
        workspace_id: WorkspaceId(s("ws_1")),
        worktree_id: WorktreeId(s("wt_1")),
        thread_id: Some(ThreadId(s("thr_1"))),
        trigger: CheckTrigger::Manual,
        state: CheckRunState::Queued,
        results: vec![CheckResult {
            name: s("test"),
            status: CheckStatus::Pending,
            duration_ms: None,
            output_bytes: 0,
            dropped_bytes: 0,
            log_error: false,
        }],
        complete: false,
        config_sha256: hex('9'),
        slot: Some(0),
        changed_during_run: None,
        cleanup: Some(Cleanup::Unverified),
        queued_at_ms: 1,
        started_at_ms: None,
        finished_at_ms: None,
    };
    let run_json = json!({
        "run_id": "run_1",
        "seq": 7,
        "workspace_id": "ws_1",
        "worktree_id": "wt_1",
        "thread_id": "thr_1",
        "trigger": {"type": "manual"},
        "state": {"type": "queued"},
        "results": [{
            "name": "test",
            "status": {"type": "pending"},
            "duration_ms": null,
            "output_bytes": 0,
            "dropped_bytes": 0,
            "log_error": false
        }],
        "complete": false,
        "config_sha256": hex('9'),
        "slot": 0,
        "changed_during_run": null,
        "cleanup": "unverified",
        "queued_at_ms": 1,
        "started_at_ms": null,
        "finished_at_ms": null
    });
    round_trip(&run, run_json.clone());
    round_trip(
        &CheckRunList { runs: vec![run] },
        json!({"runs": [run_json]}),
    );

    round_trip(&checks_summary(), checks_summary_json());
    round_trip(
        &ChecksSummary {
            run_id: CheckRunId(s("run_1")),
            outcome: None,
            complete: false,
            changed_during_run: None,
            finished_at_ms: None,
        },
        json!({
            "run_id": "run_1",
            "outcome": null,
            "complete": false,
            "changed_during_run": null,
            "finished_at_ms": null
        }),
    );
}

// ---------------------------------------------------------------------------
// terminal.rs
// ---------------------------------------------------------------------------

fn terminal_shapes() {
    round_trip(
        &TerminalId(s("term_0123456789abcdef")),
        json!("term_0123456789abcdef"),
    );
    round_trip(&TerminalEnd::ShellExited, json!("shell_exited"));
    round_trip(&TerminalEnd::Closed, json!("closed"));
    round_trip(&TerminalEnd::WorktreeRemoved, json!("worktree_removed"));
    round_trip(&TerminalEnd::DaemonStopped, json!("daemon_stopped"));
    round_trip(&TerminalEnd::DaemonRestarted, json!("daemon_restarted"));

    round_trip(&TerminalState::Running, json!({"type": "running"}));
    round_trip(&TerminalState::Closing, json!({"type": "closing"}));
    round_trip(
        &TerminalState::Exited {
            code: Some(0),
            end: TerminalEnd::ShellExited,
            cleanup: Cleanup::Verified,
        },
        json!({"type": "exited", "code": 0, "end": "shell_exited", "cleanup": "verified"}),
    );
    round_trip(
        &TerminalState::Exited {
            code: None,
            end: TerminalEnd::DaemonRestarted,
            cleanup: Cleanup::Unverified,
        },
        json!({"type": "exited", "code": null, "end": "daemon_restarted", "cleanup": "unverified"}),
    );
    round_trip(
        &TerminalSummary {
            terminal_id: TerminalId(s("term_1")),
            worktree_id: WorktreeId(s("wt_1")),
            thread_id: None,
            state: TerminalState::Running,
            created_at_ms: 4,
        },
        json!({
            "terminal_id": "term_1",
            "worktree_id": "wt_1",
            "thread_id": null,
            "state": {"type": "running"},
            "created_at_ms": 4
        }),
    );

    round_trip(&StreamEnd::Detached, json!({"type": "detached"}));
    round_trip(
        &StreamEnd::TerminalExited,
        json!({"type": "terminal_exited"}),
    );
    round_trip(&StreamEnd::OutputEnded, json!({"type": "output_ended"}));
    round_trip(&StreamEnd::Lagged, json!({"type": "lagged"}));
    round_trip(
        &StreamEnd::Error { message: s("m") },
        json!({"type": "error", "message": "m"}),
    );
    round_trip(&StreamOpened { stream_id: 5 }, json!({"stream_id": 5}));
}

// ---------------------------------------------------------------------------
// thread.rs, policy.rs, wire.rs
// ---------------------------------------------------------------------------

fn thread_and_policy_shapes() {
    round_trip(&Location::Home, json!({"type": "home"}));
    round_trip(
        &Location::Worktree {
            workspace_id: WorkspaceId(s("ws_1")),
            worktree_id: WorktreeId(s("wt_1")),
        },
        json!({"type": "worktree", "workspace_id": "ws_1", "worktree_id": "wt_1"}),
    );
    round_trip(&InboxReason::ChecksFailed, json!("checks_failed"));
    assert!(InboxReason::CleanupUnverified < InboxReason::ChecksFailed);
    assert!(InboxReason::ChecksFailed < InboxReason::Reply);
    round_trip(
        &RuleScope::Workspace {
            workspace_id: WorkspaceId(s("ws_1")),
        },
        json!({"type": "workspace", "workspace_id": "ws_1"}),
    );
    round_trip(&RememberScope::Workspace, json!("workspace"));
}

fn thread_summary(checks_failed: Option<CheckRunId>) -> ThreadSummary {
    ThreadSummary {
        thread_id: ThreadId(s("thr_1")),
        title: s("t"),
        provider: Provider::Claude,
        model: None,
        location: Location::Worktree {
            workspace_id: WorkspaceId(s("ws_1")),
            worktree_id: WorktreeId(s("wt_1")),
        },
        state: ThreadState::Idle,
        enforcement: None,
        incarnation: 1,
        native_session_id: None,
        last_event: None,
        unread: false,
        pending_approvals: 0,
        pending_questions: 0,
        attention_since_ms: Some(3),
        attention_detail: Some(s("3 checks failed")),
        checks_failed,
        created_at_ms: 1,
        updated_at_ms: 2,
    }
}

fn thread_summary_shapes() {
    let omitted = serde_json::to_value(thread_summary(None)).unwrap();
    assert!(omitted.get("checks_failed").is_none());
    assert_eq!(omitted["location"]["type"], "worktree");
    // A summary from before M2 stage 1 (no `checks_failed` key) still parses.
    assert_eq!(
        serde_json::from_value::<ThreadSummary>(omitted).unwrap(),
        thread_summary(None)
    );

    let failed = serde_json::to_value(thread_summary(Some(CheckRunId(s("run_9"))))).unwrap();
    assert_eq!(failed["checks_failed"], "run_9");
    assert_eq!(
        serde_json::from_value::<ThreadSummary>(failed).unwrap(),
        thread_summary(Some(CheckRunId(s("run_9"))))
    );
}

fn wire_shapes() {
    round_trip(&StopMode::WhenIdle, json!("when_idle"));
    round_trip(&StopMode::Now, json!("now"));
    round_trip(&LocationRequest::Home, json!({"type": "home"}));
    assert!(LocationRequest::Home.is_home());
    assert_eq!(LocationRequest::default(), LocationRequest::Home);
    round_trip(
        &LocationRequest::Existing {
            worktree_id: WorktreeId(s("wt_1")),
        },
        json!({"type": "existing", "worktree_id": "wt_1"}),
    );
    round_trip(
        &LocationRequest::NewWorktree {
            workspace_id: WorkspaceId(s("ws_1")),
            root_id: RootId(s("rt_1")),
            name: s("fix"),
            base: None,
        },
        json!({
            "type": "new_worktree",
            "workspace_id": "ws_1",
            "root_id": "rt_1",
            "name": "fix",
            "base": null
        }),
    );

    round_trip(
        &ClientMessage::Hello {
            protocol_version: 3,
            client_name: s("app"),
            role: ClientRole::App,
            replace: Some(StopMode::Now),
        },
        json!({
            "type": "hello",
            "protocol_version": 3,
            "client_name": "app",
            "role": {"type": "app"},
            "replace": "now"
        }),
    );
    round_trip(
        &ClientMessage::SubscribeWorkspaces { request_id: 4 },
        json!({"type": "subscribe_workspaces", "request_id": 4}),
    );

    let ids = (
        WorkspaceId(s("ws_1")),
        RootId(s("rt_1")),
        WorktreeId(s("wt_1")),
    );
    let wt = || WorktreeId(s("wt_1"));
    let commands: Vec<(DaemonCommand, Value)> = vec![
        (
            DaemonCommand::AddWorkspace {
                name: None,
                roots: vec![s("/a")],
            },
            json!({"type": "add_workspace", "name": null, "roots": ["/a"]}),
        ),
        (
            DaemonCommand::UpdateWorkspace {
                workspace_id: ids.0.clone(),
                name: Some(s("n")),
                settings: Some(WorkspaceSettings::default()),
            },
            json!({
                "type": "update_workspace",
                "workspace_id": "ws_1",
                "name": "n",
                "settings": {
                    "default_preset": "normal",
                    "auto_checks": false,
                    "runner_slots": 1,
                    "notify_checks_failed": true
                }
            }),
        ),
        (
            DaemonCommand::AddRoot {
                workspace_id: ids.0.clone(),
                path: s("/b"),
            },
            json!({"type": "add_root", "workspace_id": "ws_1", "path": "/b"}),
        ),
        (
            DaemonCommand::RemoveRoot {
                workspace_id: ids.0.clone(),
                root_id: ids.1.clone(),
            },
            json!({"type": "remove_root", "workspace_id": "ws_1", "root_id": "rt_1"}),
        ),
        (
            DaemonCommand::RemoveWorkspace {
                workspace_id: ids.0.clone(),
            },
            json!({"type": "remove_workspace", "workspace_id": "ws_1"}),
        ),
        (
            DaemonCommand::GetConfig {
                workspace_id: ids.0.clone(),
                root_id: ids.1.clone(),
            },
            json!({"type": "get_config", "workspace_id": "ws_1", "root_id": "rt_1"}),
        ),
        (
            DaemonCommand::TrustConfig {
                workspace_id: ids.0.clone(),
                root_id: ids.1.clone(),
                sha256: hex('a'),
            },
            json!({
                "type": "trust_config",
                "workspace_id": "ws_1",
                "root_id": "rt_1",
                "sha256": hex('a')
            }),
        ),
        (
            DaemonCommand::RefreshWorktree { worktree_id: wt() },
            json!({"type": "refresh_worktree", "worktree_id": "wt_1"}),
        ),
        (
            DaemonCommand::AcknowledgeBlock {
                block_id: BlockId(s("blk_1")),
            },
            json!({"type": "acknowledge_block", "block_id": "blk_1"}),
        ),
        (
            DaemonCommand::CreateWorktree {
                workspace_id: ids.0.clone(),
                root_id: ids.1.clone(),
                name: s("fix"),
                base: Some(s("main")),
            },
            json!({
                "type": "create_worktree",
                "workspace_id": "ws_1",
                "root_id": "rt_1",
                "name": "fix",
                "base": "main"
            }),
        ),
        (
            DaemonCommand::RemoveWorktree {
                worktree_id: wt(),
                discard_changes: true,
                branch: BranchDeletion::IfMerged,
            },
            json!({
                "type": "remove_worktree",
                "worktree_id": "wt_1",
                "discard_changes": true,
                "branch": "if_merged"
            }),
        ),
        (
            DaemonCommand::SetWorktreeBase {
                worktree_id: wt(),
                base: s("dev"),
            },
            json!({"type": "set_worktree_base", "worktree_id": "wt_1", "base": "dev"}),
        ),
        (
            DaemonCommand::GetDiff {
                worktree_id: wt(),
                scope: DiffScope::Uncommitted,
            },
            json!({"type": "get_diff", "worktree_id": "wt_1", "scope": "uncommitted"}),
        ),
        (
            DaemonCommand::GetFileDiff {
                worktree_id: wt(),
                scope: DiffScope::SinceBase,
                file: FileId(s("61")),
                context: DiffContext::Lines { n: 3 },
            },
            json!({
                "type": "get_file_diff",
                "worktree_id": "wt_1",
                "scope": "since_base",
                "file": "61",
                "context": {"type": "lines", "n": 3}
            }),
        ),
        (
            DaemonCommand::GetCommitInfo { worktree_id: wt() },
            json!({"type": "get_commit_info", "worktree_id": "wt_1"}),
        ),
        (
            DaemonCommand::Commit {
                worktree_id: wt(),
                request: CommitRequest {
                    files: vec![],
                    message: s("m"),
                    expected_head: Some(hex('1')),
                },
            },
            json!({
                "type": "commit",
                "worktree_id": "wt_1",
                "request": {"files": [], "message": "m", "expected_head": hex('1')}
            }),
        ),
        (
            DaemonCommand::PreparePush {
                worktree_id: wt(),
                remote: None,
            },
            json!({"type": "prepare_push", "worktree_id": "wt_1", "remote": null}),
        ),
        (
            DaemonCommand::Push {
                preview_id: PreviewId(s("pv_1")),
            },
            json!({"type": "push", "preview_id": "pv_1"}),
        ),
        (
            DaemonCommand::CreatePullRequest {
                worktree_id: wt(),
                request: PullRequestRequest {
                    base: s("main"),
                    title: s("t"),
                    body: s("b"),
                    draft: false,
                },
            },
            json!({
                "type": "create_pull_request",
                "worktree_id": "wt_1",
                "request": {"base": "main", "title": "t", "body": "b", "draft": false}
            }),
        ),
        (
            DaemonCommand::PrepareMerge {
                worktree_id: wt(),
                into: s("main"),
                mode: MergeMode::FfOnly,
            },
            json!({
                "type": "prepare_merge",
                "worktree_id": "wt_1",
                "into": "main",
                "mode": "ff_only"
            }),
        ),
        (
            DaemonCommand::Merge {
                preview_id: PreviewId(s("pv_2")),
            },
            json!({"type": "merge", "preview_id": "pv_2"}),
        ),
        (
            DaemonCommand::CancelGitOperation {
                op_id: GitOpId(s("op_1")),
            },
            json!({"type": "cancel_git_operation", "op_id": "op_1"}),
        ),
        (
            DaemonCommand::RunChecks {
                worktree_id: wt(),
                checks: Some(vec![s("fmt")]),
                thread_id: Some(ThreadId(s("thr_1"))),
            },
            json!({
                "type": "run_checks",
                "worktree_id": "wt_1",
                "checks": ["fmt"],
                "thread_id": "thr_1"
            }),
        ),
        (
            DaemonCommand::RunChecks {
                worktree_id: wt(),
                checks: None,
                thread_id: None,
            },
            json!({"type": "run_checks", "worktree_id": "wt_1", "checks": null, "thread_id": null}),
        ),
        (
            DaemonCommand::CancelCheckRun {
                run_id: CheckRunId(s("run_1")),
            },
            json!({"type": "cancel_check_run", "run_id": "run_1"}),
        ),
        (
            DaemonCommand::ListCheckRuns { worktree_id: wt() },
            json!({"type": "list_check_runs", "worktree_id": "wt_1"}),
        ),
        (
            DaemonCommand::OpenCheckOutput {
                run_id: CheckRunId(s("run_1")),
                position: 2,
            },
            json!({"type": "open_check_output", "run_id": "run_1", "position": 2}),
        ),
        (
            DaemonCommand::OpenTerminal {
                worktree_id: wt(),
                thread_id: None,
                cols: 80,
                rows: 24,
            },
            json!({
                "type": "open_terminal",
                "worktree_id": "wt_1",
                "thread_id": null,
                "cols": 80,
                "rows": 24
            }),
        ),
        (
            DaemonCommand::AttachTerminal {
                terminal_id: TerminalId(s("term_1")),
                cols: 100,
                rows: 30,
            },
            json!({"type": "attach_terminal", "terminal_id": "term_1", "cols": 100, "rows": 30}),
        ),
        (
            DaemonCommand::ResizeTerminal {
                terminal_id: TerminalId(s("term_1")),
                cols: 90,
                rows: 20,
            },
            json!({"type": "resize_terminal", "terminal_id": "term_1", "cols": 90, "rows": 20}),
        ),
        (
            DaemonCommand::DetachStream { stream_id: 6 },
            json!({"type": "detach_stream", "stream_id": 6}),
        ),
        (
            DaemonCommand::CloseTerminal {
                terminal_id: TerminalId(s("term_1")),
            },
            json!({"type": "close_terminal", "terminal_id": "term_1"}),
        ),
    ];
    for (command, expected) in commands {
        assert_eq!(command.authority(), Authority::HumanControl);
        round_trip(&command, expected.clone());
        round_trip(
            &ClientMessage::Command {
                request_id: 11,
                command,
            },
            json!({"type": "command", "request_id": 11, "command": expected}),
        );
    }

    let worktree = WorktreeSummary {
        worktree_id: wt(),
        workspace_id: ids.0.clone(),
        root_id: ids.1.clone(),
        path: s("/p"),
        kind: WorktreeKind::Discovered,
        branch: None,
        head: None,
        base: None,
        state: WorktreeState::Missing,
        git: None,
        checks: None,
        threads: vec![],
        updated_at_ms: 1,
    };
    let worktree_json = json!({
        "worktree_id": "wt_1",
        "workspace_id": "ws_1",
        "root_id": "rt_1",
        "path": "/p",
        "kind": "discovered",
        "branch": null,
        "head": null,
        "base": null,
        "state": {"type": "missing"},
        "git": null,
        "checks": null,
        "threads": [],
        "updated_at_ms": 1
    });
    let workspace = WorkspaceSummary {
        workspace_id: ids.0.clone(),
        name: s("w"),
        roots: vec![],
        settings: WorkspaceSettings::default(),
        created_at_ms: 1,
        updated_at_ms: 2,
    };
    let workspace_json = json!({
        "workspace_id": "ws_1",
        "name": "w",
        "roots": [],
        "settings": {
            "default_preset": "normal",
            "auto_checks": false,
            "runner_slots": 1,
            "notify_checks_failed": true
        },
        "created_at_ms": 1,
        "updated_at_ms": 2
    });
    let block = Block {
        block_id: BlockId(s("blk_1")),
        resource: BlockedResource::Root {
            root_id: ids.1.clone(),
        },
        kind: BlockKind::CleanupUnverified { message: s("m") },
        since_ms: 3,
    };
    let block_json = json!({
        "block_id": "blk_1",
        "resource": {"type": "root", "root_id": "rt_1"},
        "kind": {"type": "cleanup_unverified", "message": "m"},
        "since_ms": 3
    });
    let op = GitOpSummary {
        op_id: GitOpId(s("op_1")),
        worktree_id: wt(),
        kind: GitOpKind::Merge,
        state: GitOpState::Finished {
            outcome: GitOpOutcome::Merged { commit: hex('2') },
        },
        started_at_ms: 1,
        finished_at_ms: Some(2),
    };
    let op_json = json!({
        "op_id": "op_1",
        "worktree_id": "wt_1",
        "kind": "merge",
        "state": {"type": "finished", "outcome": {"type": "merged", "commit": hex('2')}},
        "started_at_ms": 1,
        "finished_at_ms": 2
    });
    let terminal = TerminalSummary {
        terminal_id: TerminalId(s("term_1")),
        worktree_id: wt(),
        thread_id: Some(ThreadId(s("thr_1"))),
        state: TerminalState::Closing,
        created_at_ms: 4,
    };
    let terminal_json = json!({
        "terminal_id": "term_1",
        "worktree_id": "wt_1",
        "thread_id": "thr_1",
        "state": {"type": "closing"},
        "created_at_ms": 4
    });
    let run = CheckRunSummary {
        run_id: CheckRunId(s("run_1")),
        seq: 1,
        workspace_id: ids.0.clone(),
        worktree_id: wt(),
        thread_id: None,
        trigger: CheckTrigger::Manual,
        state: CheckRunState::Running { position: 0 },
        results: vec![],
        complete: false,
        config_sha256: hex('9'),
        slot: None,
        changed_during_run: Some(true),
        cleanup: None,
        queued_at_ms: 1,
        started_at_ms: Some(2),
        finished_at_ms: None,
    };
    let run_json = json!({
        "run_id": "run_1",
        "seq": 1,
        "workspace_id": "ws_1",
        "worktree_id": "wt_1",
        "thread_id": null,
        "trigger": {"type": "manual"},
        "state": {"type": "running", "position": 0},
        "results": [],
        "complete": false,
        "config_sha256": hex('9'),
        "slot": null,
        "changed_during_run": true,
        "cleanup": null,
        "queued_at_ms": 1,
        "started_at_ms": 2,
        "finished_at_ms": null
    });

    let messages: Vec<(ServerMessage, Value)> = vec![
        (
            ServerMessage::WorkspaceUpdated { workspace },
            json!({"type": "workspace_updated", "workspace": workspace_json}),
        ),
        (
            ServerMessage::WorkspaceRemoved {
                workspace_id: ids.0.clone(),
            },
            json!({"type": "workspace_removed", "workspace_id": "ws_1"}),
        ),
        (
            ServerMessage::WorktreeUpdated { worktree },
            json!({"type": "worktree_updated", "worktree": worktree_json}),
        ),
        (
            ServerMessage::WorktreeRemoved { worktree_id: wt() },
            json!({"type": "worktree_removed", "worktree_id": "wt_1"}),
        ),
        (
            ServerMessage::BlockUpdated { block },
            json!({"type": "block_updated", "block": block_json}),
        ),
        (
            ServerMessage::BlockRemoved {
                block_id: BlockId(s("blk_1")),
            },
            json!({"type": "block_removed", "block_id": "blk_1"}),
        ),
        (
            ServerMessage::CheckRunUpdated { run },
            json!({"type": "check_run_updated", "run": run_json}),
        ),
        (
            ServerMessage::GitOpUpdated { op },
            json!({"type": "git_op_updated", "op": op_json}),
        ),
        (
            ServerMessage::TerminalUpdated { terminal },
            json!({"type": "terminal_updated", "terminal": terminal_json}),
        ),
        (
            ServerMessage::WorkspacesSynced,
            json!({"type": "workspaces_synced"}),
        ),
        (
            ServerMessage::StreamClosed {
                stream_id: 2,
                reason: StreamEnd::Lagged,
            },
            json!({"type": "stream_closed", "stream_id": 2, "reason": {"type": "lagged"}}),
        ),
        (
            ServerMessage::StreamInputDropped {
                stream_id: 2,
                bytes: 4096,
            },
            json!({"type": "stream_input_dropped", "stream_id": 2, "bytes": 4096}),
        ),
    ];
    for (message, expected) in messages {
        round_trip(&message, expected);
    }

    for (code, name) in [
        (ErrorCode::UnknownTarget, "unknown_target"),
        (ErrorCode::Precondition, "precondition"),
        (ErrorCode::GitFailed, "git_failed"),
        (ErrorCode::Untrusted, "untrusted"),
        (ErrorCode::LimitReached, "limit_reached"),
        (ErrorCode::Busy, "busy"),
        (ErrorCode::Blocked, "blocked"),
        (ErrorCode::DeadlineExceeded, "deadline_exceeded"),
    ] {
        round_trip(&code, json!(name));
    }
}

/// M2S1-13a.
#[test]
fn every_new_type_has_a_serde_shape() {
    workspace_shapes();
    git_shapes();
    checks_shapes();
    terminal_shapes();
    thread_and_policy_shapes();
    thread_summary_shapes();
    wire_shapes();
}

/// §3.4.
#[test]
fn start_thread_without_location_is_home() {
    let fake = json!({
        "type": "fake",
        "tokens_per_second": 10,
        "chunk_chars": 4,
        "duration_ms": 100,
        "tool_call_every_ms": 0
    });
    // M1 JSON, with no `location` key.
    let parsed: DaemonCommand = serde_json::from_value(json!({
        "type": "start_thread",
        "agent": fake,
        "message": null
    }))
    .unwrap();
    let DaemonCommand::StartThread {
        agent,
        message,
        location,
    } = &parsed
    else {
        panic!("not StartThread: {parsed:?}");
    };
    assert!(matches!(agent, AgentLaunch::Fake { .. }));
    assert_eq!(message, &None);
    assert_eq!(location, &LocationRequest::Home);

    // `Home` is left out when serializing, so M1 peers see the M1 shape.
    let back = serde_json::to_value(&parsed).unwrap();
    assert!(back.get("location").is_none(), "{back}");

    // A non-Home location is written and read back.
    let located = DaemonCommand::StartThread {
        agent: AgentLaunch::Native {
            provider: Provider::Codex,
            model: None,
            effort: None,
            preset: Preset::Normal,
        },
        message: Some(s("hi")),
        location: LocationRequest::Existing {
            worktree_id: WorktreeId(s("wt_1")),
        },
    };
    round_trip(
        &located,
        json!({
            "type": "start_thread",
            "agent": {"type": "native", "provider": "codex", "model": null, "effort": null, "preset": "normal"},
            "message": "hi",
            "location": {"type": "existing", "worktree_id": "wt_1"}
        }),
    );

    // An explicit `home` also parses, and is omitted again on output.
    let explicit: DaemonCommand = serde_json::from_value(json!({
        "type": "start_thread",
        "agent": {"type": "fake", "tokens_per_second": 10, "chunk_chars": 4, "duration_ms": 100, "tool_call_every_ms": 0},
        "message": null,
        "location": {"type": "home"}
    }))
    .unwrap();
    assert_eq!(explicit, parsed);
}

/// §3.4, S16.
#[test]
fn hello_without_replace() {
    // M1 JSON, with no `replace` key.
    let parsed: ClientMessage = serde_json::from_value(json!({
        "type": "hello",
        "protocol_version": 2,
        "client_name": "old-app",
        "role": {"type": "app"}
    }))
    .unwrap();
    assert_eq!(
        parsed,
        ClientMessage::Hello {
            protocol_version: 2,
            client_name: s("old-app"),
            role: ClientRole::App,
            replace: None,
        }
    );
    // `None` is left out when serializing.
    let back = serde_json::to_value(&parsed).unwrap();
    assert!(back.get("replace").is_none(), "{back}");
    assert_eq!(
        back,
        json!({
            "type": "hello",
            "protocol_version": 2,
            "client_name": "old-app",
            "role": {"type": "app"}
        })
    );

    // An explicit null parses as `None` too; both modes round-trip.
    let null: ClientMessage = serde_json::from_value(json!({
        "type": "hello",
        "protocol_version": 3,
        "client_name": "app",
        "role": {"type": "dev"},
        "replace": null
    }))
    .unwrap();
    assert!(matches!(null, ClientMessage::Hello { replace: None, .. }));
    for (mode, name) in [(StopMode::WhenIdle, "when_idle"), (StopMode::Now, "now")] {
        round_trip(
            &ClientMessage::Hello {
                protocol_version: 3,
                client_name: s("app"),
                role: ClientRole::App,
                replace: Some(mode),
            },
            json!({
                "type": "hello",
                "protocol_version": 3,
                "client_name": "app",
                "role": {"type": "app"},
                "replace": name
            }),
        );
    }

    // `Incompatible` keeps its shape (S16).
    round_trip(
        &ServerMessage::Incompatible {
            protocol_version: 3,
            message: s("m"),
            daemon_version: s("0.1.0"),
            daemon_pid: 42,
            running_turns: 1,
        },
        json!({
            "type": "incompatible",
            "protocol_version": 3,
            "message": "m",
            "daemon_version": "0.1.0",
            "daemon_pid": 42,
            "running_turns": 1
        }),
    );
}

// ---------------------------------------------------------------------------
// S14: the largest legal instance of every new response and message type
// ---------------------------------------------------------------------------

/// `n` control characters: each one is `\u0001` in JSON, six bytes for one.
fn ctl(n: usize) -> String {
    "\u{1}".repeat(n)
}

fn json_len<T: serde::Serialize>(value: &T) -> usize {
    serde_json::to_vec(value).unwrap().len()
}

fn response(value: Value) -> ServerMessage {
    ServerMessage::Response {
        request_id: u64::MAX,
        result: CommandResult::Ok { value },
    }
}

fn big_config_state() -> ConfigState {
    ConfigState::Present {
        sha256: hex('a'),
        trusted: true,
        errors: (0..MAX_CONFIG_ERRORS)
            .map(|_| ConfigError {
                line: Some(u32::MAX),
                message: ctl(MAX_CONFIG_ERROR_BYTES),
            })
            .collect(),
        checks: (0..MAX_CHECKS_PER_ROOT)
            .map(|_| ctl(MAX_CHECK_NAME_BYTES))
            .collect(),
        run_after: RunAfter::Done,
        notices: (0..MAX_NOTICES).map(|_| ctl(MAX_TEXT_BYTES)).collect(),
    }
}

fn big_git_summary() -> GitSummary {
    GitSummary {
        changed_files: u32::MAX,
        additions: u32::MAX,
        deletions: u32::MAX,
        untracked: u32::MAX,
        conflicted: u32::MAX,
        ahead_of_base: Some(u32::MAX),
        upstream: Some(UpstreamStatus {
            name: ctl(MAX_REF_BYTES),
            ahead: u32::MAX,
            behind: u32::MAX,
        }),
        operation: Some(GitOperation::CherryPick),
        overflow: true,
        computed_at_ms: u64::MAX,
    }
}

fn big_check_status() -> CheckStatus {
    CheckStatus::Error {
        message: ctl(MAX_CHECK_ERROR_BYTES),
    }
}

fn big_check_result() -> CheckResult {
    CheckResult {
        name: ctl(MAX_CHECK_NAME_BYTES),
        status: big_check_status(),
        duration_ms: Some(u64::MAX),
        output_bytes: u64::MAX,
        dropped_bytes: u64::MAX,
        log_error: true,
    }
}

fn big_run() -> CheckRunSummary {
    CheckRunSummary {
        run_id: CheckRunId(hex('r')),
        seq: u64::MAX,
        workspace_id: WorkspaceId(hex('w')),
        worktree_id: WorktreeId(hex('t')),
        thread_id: Some(ThreadId(hex('h'))),
        trigger: CheckTrigger::AfterTurn {
            thread_id: ThreadId(hex('h')),
            incarnation: u32::MAX,
            turn: u32::MAX,
        },
        state: CheckRunState::Finished {
            outcome: RunOutcome::Error {
                message: ctl(MAX_CHECK_ERROR_BYTES),
            },
        },
        results: (0..=MAX_CHECKS_PER_ROOT)
            .map(|_| big_check_result())
            .collect(),
        complete: true,
        config_sha256: hex('9'),
        slot: Some(u32::MAX),
        changed_during_run: Some(true),
        cleanup: Some(Cleanup::Unverified),
        queued_at_ms: u64::MAX,
        started_at_ms: Some(u64::MAX),
        finished_at_ms: Some(u64::MAX),
    }
}

fn big_worktree() -> WorktreeSummary {
    WorktreeSummary {
        worktree_id: WorktreeId(hex('t')),
        workspace_id: WorkspaceId(hex('w')),
        root_id: RootId(hex('r')),
        path: ctl(MAX_PATH_BYTES),
        kind: WorktreeKind::Discovered,
        branch: Some(ctl(MAX_REF_BYTES)),
        head: Some(hex('c')),
        base: Some(BaseRef {
            name: ctl(MAX_REF_BYTES),
            commit: hex('b'),
        }),
        state: WorktreeState::Failed {
            message: ctl(MAX_TEXT_BYTES),
        },
        git: Some(big_git_summary()),
        checks: Some(ChecksSummary {
            run_id: CheckRunId(hex('r')),
            outcome: Some(RunOutcome::Error {
                message: ctl(MAX_CHECK_ERROR_BYTES),
            }),
            complete: true,
            changed_during_run: Some(true),
            finished_at_ms: Some(u64::MAX),
        }),
        threads: (0..MAX_THREADS_LISTED_PER_WORKTREE)
            .map(|_| ThreadId(hex('h')))
            .collect(),
        updated_at_ms: u64::MAX,
    }
}

fn big_workspace() -> WorkspaceSummary {
    WorkspaceSummary {
        workspace_id: WorkspaceId(hex('w')),
        name: ctl(MAX_NAME_CHARS),
        roots: (0..MAX_ROOTS_PER_WORKSPACE)
            .map(|_| RootSummary {
                root_id: RootId(hex('r')),
                path: ctl(MAX_PATH_BYTES),
                config: big_config_state(),
                omitted_worktrees: u32::MAX,
            })
            .collect(),
        settings: WorkspaceSettings {
            default_preset: Preset::Trusted,
            auto_checks: true,
            runner_slots: MAX_RUNNER_SLOTS,
            notify_checks_failed: true,
        },
        created_at_ms: u64::MAX,
        updated_at_ms: u64::MAX,
    }
}

fn big_block(kind: BlockKind) -> Block {
    Block {
        block_id: BlockId(hex('k')),
        resource: BlockedResource::Path {
            path: ctl(MAX_PATH_BYTES),
        },
        kind,
        since_ms: u64::MAX,
    }
}

/// A file entry of the largest size: both paths at the cap, both ids their hex.
fn big_diff_file() -> DiffFile {
    DiffFile {
        id: FileId("f".repeat(MAX_PATH_BYTES * 2)),
        path: ctl(MAX_PATH_BYTES),
        old_id: Some(FileId("e".repeat(MAX_PATH_BYTES * 2))),
        old_path: Some(ctl(MAX_PATH_BYTES)),
        status: FileStatus::TypeChanged,
        additions: u32::MAX,
        deletions: u32::MAX,
        binary: true,
        too_large: true,
        symlink: true,
    }
}

/// The daemon's rule (S14): files are taken until the next would push the
/// serialized summary past `MAX_DIFF_SUMMARY_BYTES`.
fn big_diff_summary() -> DiffSummary {
    let mut summary = DiffSummary {
        scope: DiffScope::SinceBase,
        from_commit: Some(hex('e')),
        files: vec![],
        omitted_files: u32::MAX,
        additions: u32::MAX,
        deletions: u32::MAX,
    };
    for _ in 0..MAX_DIFF_FILES {
        summary.files.push(big_diff_file());
        if json_len(&summary) > MAX_DIFF_SUMMARY_BYTES {
            summary.files.pop();
            break;
        }
    }
    summary
}

fn big_hunk(lines: usize) -> Hunk {
    Hunk {
        old_start: u32::MAX,
        old_lines: u32::MAX,
        new_start: u32::MAX,
        new_lines: u32::MAX,
        header: ctl(MAX_TEXT_BYTES),
        lines: (0..lines)
            .map(|_| DiffLine {
                kind: LineKind::NoNewlineMarker,
                old_no: Some(u32::MAX),
                new_no: Some(u32::MAX),
                text: ctl(MAX_DIFF_LINE_BYTES),
                cut: true,
            })
            .collect(),
    }
}

/// Lines are taken until the next would push the serialized diff past
/// `MAX_FILE_DIFF_RESPONSE_BYTES`.
fn big_file_diff() -> FileDiff {
    let mut diff = FileDiff {
        id: FileId("f".repeat(MAX_PATH_BYTES * 2)),
        hunks: vec![big_hunk(0)],
        truncated: true,
        truncated_lines: u32::MAX,
    };
    loop {
        diff.hunks[0].lines.push(big_hunk(1).lines.remove(0));
        if json_len(&diff) > MAX_FILE_DIFF_RESPONSE_BYTES {
            diff.hunks[0].lines.pop();
            return diff;
        }
    }
}

fn big_op(outcome: GitOpOutcome) -> GitOpSummary {
    GitOpSummary {
        op_id: GitOpId(hex('o')),
        worktree_id: WorktreeId(hex('t')),
        kind: GitOpKind::Merge,
        state: GitOpState::Finished { outcome },
        started_at_ms: u64::MAX,
        finished_at_ms: Some(u64::MAX),
    }
}

fn assert_fits(name: &str, message: &ServerMessage) {
    let len = json_len(message);
    assert!(
        len <= MAX_RESPONSE_BYTES,
        "{name}: {len} bytes serialized, over MAX_RESPONSE_BYTES ({MAX_RESPONSE_BYTES})"
    );
    // And it still round-trips: the worst-case escapes are valid JSON.
    let back: ServerMessage =
        serde_json::from_slice(&serde_json::to_vec(message).unwrap()).unwrap();
    assert_eq!(&back, message, "{name}");
}

/// S14: the largest legal instance of every new response and message type, with worst-case escaping.
#[test]
fn s14_largest_instances_fit_max_response_bytes() {
    // The escaping really is the worst case: six bytes per control character.
    assert_eq!(json_len(&ctl(10)), 10 * 6 + 2);

    let updated = |m: ServerMessage| m;
    let cases: Vec<(&str, ServerMessage)> = vec![
        // Update messages on the control lane.
        (
            "WorkspaceUpdated",
            updated(ServerMessage::WorkspaceUpdated {
                workspace: big_workspace(),
            }),
        ),
        (
            "WorkspaceRemoved",
            ServerMessage::WorkspaceRemoved {
                workspace_id: WorkspaceId(hex('w')),
            },
        ),
        (
            "WorktreeRemoved",
            ServerMessage::WorktreeRemoved {
                worktree_id: WorktreeId(hex('t')),
            },
        ),
        (
            "BlockRemoved",
            ServerMessage::BlockRemoved {
                block_id: BlockId(hex('k')),
            },
        ),
        ("WorkspacesSynced", ServerMessage::WorkspacesSynced),
        (
            "WorktreeUpdated",
            updated(ServerMessage::WorktreeUpdated {
                worktree: big_worktree(),
            }),
        ),
        (
            "BlockUpdated(LockFile)",
            ServerMessage::BlockUpdated {
                block: big_block(BlockKind::LockFile {
                    path: ctl(MAX_PATH_BYTES),
                }),
            },
        ),
        (
            "BlockUpdated(MergeResidue)",
            ServerMessage::BlockUpdated {
                block: big_block(BlockKind::MergeResidue {
                    op_id: GitOpId(hex('o')),
                    message: ctl(MAX_TEXT_BYTES),
                }),
            },
        ),
        (
            "CheckRunUpdated",
            ServerMessage::CheckRunUpdated { run: big_run() },
        ),
        (
            "GitOpUpdated(Conflict)",
            ServerMessage::GitOpUpdated {
                op: big_op(GitOpOutcome::Conflict {
                    paths: (0..MAX_CONFLICT_PATHS)
                        .map(|_| ctl(MAX_PATH_BYTES))
                        .collect(),
                    omitted: u32::MAX,
                    cleaned: true,
                }),
            },
        ),
        (
            "GitOpUpdated(Failed)",
            ServerMessage::GitOpUpdated {
                op: big_op(GitOpOutcome::Failed {
                    message: ctl(MAX_TEXT_BYTES),
                    cleaned: true,
                }),
            },
        ),
        (
            "GitOpUpdated(PullRequest)",
            ServerMessage::GitOpUpdated {
                op: big_op(GitOpOutcome::PullRequest {
                    url: ctl(MAX_PATH_BYTES),
                }),
            },
        ),
        (
            "TerminalUpdated",
            ServerMessage::TerminalUpdated {
                terminal: TerminalSummary {
                    terminal_id: TerminalId(hex('m')),
                    worktree_id: WorktreeId(hex('t')),
                    thread_id: Some(ThreadId(hex('h'))),
                    state: TerminalState::Exited {
                        code: Some(i32::MIN),
                        end: TerminalEnd::DaemonRestarted,
                        cleanup: Cleanup::Unverified,
                    },
                    created_at_ms: u64::MAX,
                },
            },
        ),
        (
            "StreamClosed",
            ServerMessage::StreamClosed {
                stream_id: u32::MAX,
                reason: StreamEnd::Error {
                    message: ctl(MAX_TEXT_BYTES),
                },
            },
        ),
        (
            "StreamInputDropped",
            ServerMessage::StreamInputDropped {
                stream_id: u32::MAX,
                bytes: u64::MAX,
            },
        ),
        (
            "ThreadUpdated (checks_failed)",
            ServerMessage::ThreadUpdated {
                summary: ThreadSummary {
                    title: ctl(MAX_TEXT_BYTES),
                    attention_detail: Some(ctl(MAX_TEXT_BYTES)),
                    ..thread_summary(Some(CheckRunId(hex('r'))))
                },
            },
        ),
        // Command responses, wrapped as the daemon sends them.
        (
            "Response(WorkspaceSummary)",
            response(serde_json::to_value(big_workspace()).unwrap()),
        ),
        (
            "Response(WorktreeSummary)",
            response(serde_json::to_value(big_worktree()).unwrap()),
        ),
        (
            "Response(ConfigFile)",
            response(
                serde_json::to_value(ConfigFile {
                    // The complete file, at its cap: control characters are
                    // valid UTF-8 and one byte each.
                    text: Some(ctl(ATRIUM_TOML_MAX_BYTES)),
                    sha256: Some(hex('a')),
                    state: big_config_state(),
                })
                .unwrap(),
            ),
        ),
        (
            "Response(ConfigState)",
            response(serde_json::to_value(big_config_state()).unwrap()),
        ),
        (
            "Response(DiffSummary)",
            response(serde_json::to_value(big_diff_summary()).unwrap()),
        ),
        (
            "Response(FileDiff)",
            response(serde_json::to_value(big_file_diff()).unwrap()),
        ),
        (
            "Response(CommitInfo)",
            response(
                serde_json::to_value(CommitInfo {
                    author: ctl(MAX_TEXT_BYTES),
                    head: Some(hex('1')),
                    branch: Some(ctl(MAX_REF_BYTES)),
                    operation: Some(GitOperation::Bisect),
                    gh_installed: true,
                })
                .unwrap(),
            ),
        ),
        (
            "Response(PushPreview)",
            response(
                serde_json::to_value(PushPreview {
                    preview_id: PreviewId(hex('p')),
                    branch: ctl(MAX_REF_BYTES),
                    commit: hex('1'),
                    remote: ctl(MAX_REMOTE_NAME_BYTES),
                    url_display: ctl(MAX_PATH_BYTES),
                    dest_ref: ctl(MAX_REF_BYTES),
                    remote_tip: Some(hex('2')),
                    commits: Some(u32::MAX),
                    expires_at_ms: u64::MAX,
                })
                .unwrap(),
            ),
        ),
        (
            "Response(MergePreview)",
            response(
                serde_json::to_value(MergePreview {
                    preview_id: PreviewId(hex('p')),
                    branch: ctl(MAX_REF_BYTES),
                    branch_commit: hex('2'),
                    into: ctl(MAX_REF_BYTES),
                    into_commit: hex('3'),
                    main_worktree_id: WorktreeId(hex('t')),
                    mode: MergeMode::FfOnly,
                    blockers: (0..MAX_BLOCKERS).map(|_| ctl(MAX_TEXT_BYTES)).collect(),
                    omitted_blockers: u32::MAX,
                    expires_at_ms: u64::MAX,
                })
                .unwrap(),
            ),
        ),
        (
            "Response(GitOpSummary)",
            response(
                serde_json::to_value(big_op(GitOpOutcome::Conflict {
                    paths: (0..MAX_CONFLICT_PATHS)
                        .map(|_| ctl(MAX_PATH_BYTES))
                        .collect(),
                    omitted: u32::MAX,
                    cleaned: false,
                }))
                .unwrap(),
            ),
        ),
        (
            "Response(CheckRunSummary)",
            response(serde_json::to_value(big_run()).unwrap()),
        ),
        (
            "Response(StreamOpened)",
            response(
                serde_json::to_value(StreamOpened {
                    stream_id: u32::MAX,
                })
                .unwrap(),
            ),
        ),
        (
            "Response(TerminalSummary)",
            response(
                serde_json::to_value(TerminalSummary {
                    terminal_id: TerminalId(hex('m')),
                    worktree_id: WorktreeId(hex('t')),
                    thread_id: Some(ThreadId(hex('h'))),
                    state: TerminalState::Running,
                    created_at_ms: u64::MAX,
                })
                .unwrap(),
            ),
        ),
        (
            "Response(Err)",
            ServerMessage::Response {
                request_id: u64::MAX,
                result: CommandResult::Err {
                    code: ErrorCode::DeadlineExceeded,
                    message: ctl(MAX_TEXT_BYTES),
                },
            },
        ),
    ];
    // `Response(CheckRunList)` is `s14_check_run_list_fits_max_response_bytes`.
    for (name, message) in &cases {
        assert_fits(name, message);
    }

    // The diff types are bounded by their own serialized-size cuts (S14), which
    // sit under `MAX_RESPONSE_BYTES`; the instances above are built to the cut.
    assert!(json_len(&big_diff_summary()) <= MAX_DIFF_SUMMARY_BYTES);
    assert!(json_len(&big_file_diff()) <= MAX_FILE_DIFF_RESPONSE_BYTES);
    const { assert!(MAX_DIFF_SUMMARY_BYTES < MAX_RESPONSE_BYTES) };
    const { assert!(MAX_FILE_DIFF_RESPONSE_BYTES < MAX_RESPONSE_BYTES) };
}

/// S14, `ListCheckRuns`: it fits because of `MAX_CHECK_ERROR_BYTES` (CR-28).
#[test]
fn s14_check_run_list_fits_max_response_bytes() {
    let list = CheckRunList {
        runs: (0..CHECK_RUNS_KEPT_PER_WORKTREE
            + MAX_QUEUED_RUNS_PER_WORKSPACE
            + MAX_RUNNER_SLOTS as usize)
            .map(|_| big_run())
            .collect(),
    };
    assert_fits(
        "Response(CheckRunList)",
        &response(serde_json::to_value(list).unwrap()),
    );
}
