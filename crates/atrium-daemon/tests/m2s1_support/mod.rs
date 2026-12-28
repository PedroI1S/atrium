//! Socket fixtures shared by 07a. Declare both `mod common;` and
//! `mod m2s1_support;` in each test binary. No process-global env changes.
#![allow(dead_code)]

pub mod checks;

use crate::common::{Rig, Wire, soon};
use atrium_core::store::SqliteStore;
use atrium_core::{Store, WorkspaceStore};
use atrium_protocol::wire::{
    ClientMessage, CommandResult, DaemonCommand as Cmd, ServerMessage as Msg,
};
use atrium_protocol::workspace::*;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// Runs one test of this program again, in an environment of its own. One that
/// no test has the name of would succeed too.
pub async fn passes(test: &str, env: &[(&str, &std::ffi::OsStr)], limit: std::time::Duration) {
    let child = tokio::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", test, "--nocapture"])
        .env_clear()
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .envs(env.iter().copied())
        .kill_on_drop(true)
        .output();
    let output = tokio::time::timeout(limit, child).await.unwrap().unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        output.status.success() && stdout.contains("1 passed"),
        "{stdout}\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

pub async fn git(dir: &Path, args: &[&str]) -> String {
    let output = soon(
        tokio::process::Command::new("git")
            .kill_on_drop(true)
            .env_clear()
            .env("PATH", std::env::var_os("PATH").unwrap())
            .env("HOME", dir)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_TERMINAL_PROMPT", "0")
            .current_dir(dir)
            .args(args)
            .output(),
    )
    .await
    .unwrap();
    assert!(output.status.success(), "{args:?} {output:?}");
    String::from_utf8(output.stdout)
        .unwrap()
        .trim_end()
        .to_owned()
}

pub async fn repo(rig: &Rig, name: &str) -> PathBuf {
    let path = rig.home.join(name);
    std::fs::create_dir_all(&path).unwrap();
    let path = path.canonicalize().unwrap();
    git(&path, &["init", "-b", "dev"]).await;
    git(&path, &["config", "user.email", "test@example.invalid"]).await;
    git(&path, &["config", "user.name", "Test"]).await;
    git(&path, &["commit", "--allow-empty", "-m", "base"]).await;
    path
}

pub fn add_cmd(path: &Path) -> Cmd {
    Cmd::AddWorkspace {
        name: None,
        roots: vec![path.to_str().unwrap().into()],
    }
}

pub async fn add(wire: &mut Wire, path: &Path) -> WorkspaceSummary {
    serde_json::from_value(wire.ok(add_cmd(path)).await).unwrap()
}

pub async fn config(wire: &mut Wire, ws: &WorkspaceSummary) -> ConfigFile {
    serde_json::from_value(
        wire.ok(Cmd::GetConfig {
            workspace_id: ws.workspace_id.clone(),
            root_id: ws.roots[0].root_id.clone(),
        })
        .await,
    )
    .unwrap()
}

pub fn trust_cmd(ws: &WorkspaceSummary, sha256: String) -> Cmd {
    Cmd::TrustConfig {
        workspace_id: ws.workspace_id.clone(),
        root_id: ws.roots[0].root_id.clone(),
        sha256,
    }
}

#[derive(Default, Debug)]
pub struct Snapshot {
    pub workspaces: Vec<WorkspaceSummary>,
    pub trees: Vec<WorktreeSummary>,
    pub blocks: Vec<Block>,
    pub terminals: Vec<atrium_protocol::terminal::TerminalSummary>,
    pub ops: Vec<atrium_protocol::git::GitOpSummary>,
}

pub async fn snapshot(wire: &mut Wire) -> Snapshot {
    soon(read_snapshot(wire)).await
}

async fn read_snapshot(wire: &mut Wire) -> Snapshot {
    let request_id = wire.request_id();
    wire.send(&ClientMessage::SubscribeWorkspaces { request_id })
        .await;
    assert_eq!(
        wire.next().await,
        Msg::Response {
            request_id,
            result: CommandResult::Ok {
                value: serde_json::json!({})
            }
        }
    );
    let mut snap = Snapshot::default();
    let mut order = 0;
    loop {
        let next = match wire.next().await {
            Msg::WorkspaceUpdated { workspace } => {
                snap.workspaces.push(workspace);
                1
            }
            Msg::WorktreeUpdated { worktree } => {
                snap.trees.push(worktree);
                2
            }
            Msg::TerminalUpdated { terminal } => {
                snap.terminals.push(terminal);
                3
            }
            Msg::BlockUpdated { block } => {
                snap.blocks.push(block);
                4
            }
            Msg::GitOpUpdated { op } => {
                snap.ops.push(op);
                5
            }
            Msg::WorkspacesSynced => return snap,
            other => panic!("unexpected snapshot event {other:?}"),
        };
        assert!(next >= order);
        order = next;
    }
}

pub async fn view(rig: &Rig) -> Snapshot {
    snapshot(&mut rig.dev().await).await
}

/// Open the real SQLite store between daemon boots to stage a crash boundary.
pub async fn db(rig: &Rig) -> Arc<dyn WorkspaceStore> {
    assert!(rig.daemon.is_none());
    soon(SqliteStore::open(&rig.paths.store, Default::default()))
        .await
        .unwrap()
        .workspaces()
}

/// For staging durable rows *after* recovery without a second writer.
pub async fn boot_with_store(rig: &mut Rig) -> Arc<dyn WorkspaceStore> {
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    rig.boot(|opts| {
        let tx = tx.clone();
        opts.store_wrapper = Some(Arc::new(move |s| {
            tx.send(s.workspaces()).unwrap();
            s
        }));
    })
    .await;
    soon(rx.recv()).await.unwrap()
}
