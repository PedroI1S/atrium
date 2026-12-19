//! What the git and worktree tests share (M2S1-07a, stage B). Declare it
//! after `mod common;` and `mod m2s1_support;`.
#![allow(dead_code)]

use crate::common::{Rig, Wire, soon};
use crate::m2s1_support::*;
use atrium_protocol::git::*;
use atrium_protocol::wire::{DaemonCommand as Cmd, ServerMessage as Msg};
use atrium_protocol::workspace::*;
use std::collections::BTreeMap;
use std::fs;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// For what a busy machine can make slow. No test depends on its length.
const PATIENCE: Duration = Duration::from_secs(90);

/// A folder where Atrium may create worktrees: it refuses one below a
/// folder that others can write to, such as `/tmp`.
pub fn private_folder() -> tempfile::TempDir {
    let folder = tempfile::Builder::new()
        .prefix("b")
        .tempdir_in(env!("CARGO_TARGET_TMPDIR"))
        .unwrap();
    fs::set_permissions(folder.path(), fs::Permissions::from_mode(0o700)).unwrap();
    folder
}

pub async fn private_rig() -> Rig {
    let mut rig = Rig::in_folder(private_folder());
    fs::set_permissions(&rig.home, fs::Permissions::from_mode(0o700)).unwrap();
    rig.boot(|_| {}).await;
    rig
}

pub fn script(path: &Path, body: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, format!("#!/bin/sh\n{body}\n")).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
}

/// The daemon finds `git` and `gh` on the process's PATH, so a test that
/// replaces them runs again in a process of its own. `None` in the parent,
/// once the child passed. `git` logs each call; a test may add to it with
/// `git_also`, which runs first. `gh` is always a fake: the real one is never
/// called.
pub struct Tools {
    dir: PathBuf,
}

pub async fn isolated(test: &str, git_also: &str, gh: &str) -> Option<Tools> {
    const CHILD: &str = "ATRIUM_TEST_TOOLS";
    if let Some(dir) = std::env::var_os(CHILD) {
        return Some(Tools { dir: dir.into() });
    }
    let path = std::env::var_os("PATH").unwrap();
    let real = std::env::split_paths(&path)
        .map(|dir| dir.join("git"))
        .find(|git| git.is_file())
        .unwrap();
    let folder = private_folder();
    let (dir, bin) = (folder.path(), folder.path().join("bin"));
    let shown = dir.display();
    let real = real.display();
    script(
        &bin.join("git"),
        &format!(
            "printf '%s|%s\\n' \"$PWD\" \"$*\" >> '{shown}/log'\nreal='{real}'\n{git_also}\n\
             exec '{real}' \"$@\""
        ),
    );
    script(&bin.join("gh"), gh);
    let mut dirs = vec![bin];
    dirs.extend(std::env::split_paths(&path));
    let status = tokio::time::timeout(
        3 * PATIENCE,
        tokio::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", test, "--nocapture"])
            .env_clear()
            .env("PATH", std::env::join_paths(dirs).unwrap())
            .env("HOME", dir)
            .env(CHILD, dir)
            .kill_on_drop(true)
            .status(),
    )
    .await
    .unwrap()
    .unwrap();
    assert!(status.success());
    None
}

impl Tools {
    pub fn path(&self, name: &str) -> PathBuf {
        self.dir.join(name)
    }
    /// The calls to git since the last look, those of the test included.
    pub fn calls(&self) -> Vec<String> {
        let log = self.path("log");
        let calls = fs::read_to_string(&log).unwrap_or_default();
        fs::write(&log, "").unwrap();
        calls.lines().map(str::to_owned).collect()
    }
}

/// A subscribed client and what it was told.
pub struct Watch {
    wire: Wire,
    pub trees: BTreeMap<WorktreeId, WorktreeSummary>,
    pub blocks: BTreeMap<BlockId, Block>,
    pub ops: BTreeMap<GitOpId, GitOpSummary>,
}

impl Watch {
    pub async fn new(rig: &Rig) -> Self {
        let mut wire = rig.dev().await;
        let snap = snapshot(&mut wire).await;
        Self {
            wire,
            trees: snap
                .trees
                .into_iter()
                .map(|t| (t.worktree_id.clone(), t))
                .collect(),
            blocks: snap
                .blocks
                .into_iter()
                .map(|b| (b.block_id.clone(), b))
                .collect(),
            ops: snap.ops.into_iter().map(|o| (o.op_id.clone(), o)).collect(),
        }
    }

    async fn until<T>(&mut self, mut find: impl FnMut(&Self) -> Option<T>) -> T {
        tokio::time::timeout(PATIENCE, async {
            loop {
                if let Some(found) = find(self) {
                    return found;
                }
                match self.wire.read_frame().await.expect("still connected") {
                    Msg::WorktreeUpdated { worktree } => {
                        self.trees.insert(worktree.worktree_id.clone(), worktree);
                    }
                    Msg::WorktreeRemoved { worktree_id } => {
                        self.trees.remove(&worktree_id);
                    }
                    Msg::BlockUpdated { block } => {
                        self.blocks.insert(block.block_id.clone(), block);
                    }
                    Msg::BlockRemoved { block_id } => {
                        self.blocks.remove(&block_id);
                    }
                    Msg::GitOpUpdated { op } => {
                        self.ops.insert(op.op_id.clone(), op);
                    }
                    _ => {}
                }
            }
        })
        .await
        .expect("it should have been posted by now")
    }

    pub async fn outcome(&mut self, id: &GitOpId) -> GitOpOutcome {
        self.until(|w| match &w.ops.get(id)?.state {
            GitOpState::Finished { outcome } => Some(outcome.clone()),
            GitOpState::Running => None,
        })
        .await
    }

    /// The worktree once it is neither being created nor removed.
    pub async fn settled(&mut self, id: &WorktreeId) -> WorktreeSummary {
        self.until(|w| {
            let tree = w.trees.get(id)?;
            let busy = matches!(
                tree.state,
                WorktreeState::Creating | WorktreeState::Removing
            );
            (!busy).then(|| tree.clone())
        })
        .await
    }

    /// Forgets that the worktree had failed: the next wait is for what comes
    /// after the command just accepted.
    pub fn forget_failure(&mut self, id: &WorktreeId) {
        self.trees.get_mut(id).unwrap().state = WorktreeState::Removing;
    }

    /// `Ok` once it is removed, `Err` with the message if that failed.
    pub async fn removed(&mut self, id: &WorktreeId) -> Result<(), String> {
        self.until(|w| match w.trees.get(id) {
            None => Some(Ok(())),
            Some(tree) => match &tree.state {
                WorktreeState::Failed { message } => Some(Err(message.clone())),
                _ => None,
            },
        })
        .await
    }

    pub async fn block(&mut self) -> Block {
        self.until(|w| w.blocks.values().next().cloned()).await
    }

    pub async fn disconnected(mut self) {
        tokio::time::timeout(PATIENCE, async {
            while self.wire.read_frame().await.is_some() {}
        })
        .await
        .expect("the daemon should have stopped by now");
    }
}

pub fn file_id(path: &str) -> FileId {
    FileId(
        path.as_bytes()
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect(),
    )
}

pub fn commit_cmd(tree: &WorktreeId, files: &[&str], head: Option<&str>) -> Cmd {
    Cmd::Commit {
        worktree_id: tree.clone(),
        request: CommitRequest {
            files: files.iter().map(|f| file_id(f)).collect(),
            message: "a message".into(),
            expected_head: head.map(str::to_owned),
        },
    }
}

pub fn create_cmd(ws: &WorkspaceSummary, name: &str, base: Option<&str>) -> Cmd {
    Cmd::CreateWorktree {
        workspace_id: ws.workspace_id.clone(),
        root_id: ws.roots[0].root_id.clone(),
        name: name.into(),
        base: base.map(str::to_owned),
    }
}

pub fn remove_cmd(tree: &WorktreeId, discard_changes: bool, branch: BranchDeletion) -> Cmd {
    Cmd::RemoveWorktree {
        worktree_id: tree.clone(),
        discard_changes,
        branch,
    }
}

/// Starts an operation: its answer is the `Running` summary.
pub async fn start(wire: &mut Wire, cmd: Cmd) -> GitOpSummary {
    let op: GitOpSummary = serde_json::from_value(wire.ok(cmd).await).unwrap();
    assert_eq!(op.state, GitOpState::Running);
    op
}

pub async fn run(wire: &mut Wire, watch: &mut Watch, cmd: Cmd) -> GitOpOutcome {
    let op = start(wire, cmd).await;
    watch.outcome(&op.op_id).await
}

pub async fn push_preview(wire: &mut Wire, tree: &WorktreeId) -> PushPreview {
    let cmd = Cmd::PreparePush {
        worktree_id: tree.clone(),
        remote: None,
    };
    serde_json::from_value(wire.ok(cmd).await).unwrap()
}

pub async fn merge_preview(wire: &mut Wire, tree: &WorktreeId, into: &str) -> MergePreview {
    let cmd = Cmd::PrepareMerge {
        worktree_id: tree.clone(),
        into: into.into(),
        mode: MergeMode::NoFf,
    };
    serde_json::from_value(wire.ok(cmd).await).unwrap()
}

/// Creates a worktree and waits until it is ready.
pub async fn created(
    wire: &mut Wire,
    watch: &mut Watch,
    ws: &WorkspaceSummary,
    name: &str,
) -> WorktreeSummary {
    let tree: WorktreeSummary =
        serde_json::from_value(wire.ok(create_cmd(ws, name, None)).await).unwrap();
    assert_eq!(tree.state, WorktreeState::Creating);
    let tree = watch.settled(&tree.worktree_id).await;
    assert_eq!(tree.state, WorktreeState::Ready);
    tree
}

pub fn main_of(watch: &Watch) -> WorktreeId {
    let mut trees = watch.trees.values();
    let main = trees.find(|t| t.kind == WorktreeKind::Main).unwrap();
    main.worktree_id.clone()
}

pub fn tree_at(watch: &Watch, path: &Path) -> WorktreeId {
    let mut trees = watch.trees.values();
    let tree = trees.find(|t| Path::new(&t.path) == path).unwrap();
    tree.worktree_id.clone()
}

pub async fn head(dir: &Path) -> String {
    git(dir, &["rev-parse", "HEAD"]).await
}

pub async fn commit_file(dir: &Path, name: &str, text: &str) -> String {
    fs::write(dir.join(name), text).unwrap();
    git(dir, &["add", "--", name]).await;
    git(dir, &["commit", "-m", name]).await;
    head(dir).await
}

/// A bare repository beside the home folder, added as `origin`.
pub async fn remote(rig: &Rig, root: &Path) -> PathBuf {
    let path = rig.folder.path().canonicalize().unwrap().join("remote.git");
    fs::create_dir(&path).unwrap();
    git(&path, &["init", "--bare", "-b", "dev"]).await;
    let url = format!("file://{}", path.display());
    git(root, &["remote", "add", "origin", &url]).await;
    path
}

/// A repository with a linked worktree on `feature`, one commit ahead.
pub async fn with_feature(rig: &Rig) -> (PathBuf, PathBuf) {
    let root = repo(rig, "main").await;
    let feature = rig.home.canonicalize().unwrap().join("feature");
    let shown = feature.to_str().unwrap();
    git(&root, &["worktree", "add", "-b", "feature", shown]).await;
    commit_file(&feature, "feature.txt", "feature\n").await;
    (root, feature)
}

/// A hook that says that it runs (`<name>-started`) and then waits for
/// `<name>-go`, both beside the home folder.
pub struct Gate {
    started: PathBuf,
    go: PathBuf,
}

impl Gate {
    pub fn hook(rig: &Rig, root: &Path, name: &str) -> Self {
        let gate = Self::new(rig, name);
        script(&root.join(".git/hooks").join(name), &gate.body());
        gate
    }
    pub fn new(rig: &Rig, name: &str) -> Self {
        let dir = rig.folder.path().canonicalize().unwrap();
        Self {
            started: dir.join(format!("{name}-started")),
            go: dir.join(format!("{name}-go")),
        }
    }
    pub fn body(&self) -> String {
        // Bounded, so that a test that fails leaves no process for long.
        format!(
            "echo $$ > '{0}.tmp'; mv '{0}.tmp' '{0}'; n=0; \
             while ! test -e '{1}' && test $n -lt 6000; do sleep 0.02; n=$((n+1)); done",
            self.started.display(),
            self.go.display()
        )
    }
    /// Waits until the hook runs. Its process.
    pub async fn started(&self) -> u32 {
        tokio::time::timeout(PATIENCE, async {
            while !self.started.exists() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("the hook should run by now");
        let pid = fs::read_to_string(&self.started).unwrap();
        pid.trim().parse().unwrap()
    }
    pub fn go(&self) {
        fs::write(&self.go, "").unwrap();
    }
    pub fn again(&self) {
        let _ = fs::remove_file(&self.started);
        let _ = fs::remove_file(&self.go);
    }
}

pub async fn until_async(mut check: impl AsyncFnMut() -> bool) {
    tokio::time::timeout(PATIENCE, async {
        while !check().await {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("it should have happened by now");
}

pub async fn process_gone(pid: u32) {
    soon(async {
        // An error isn't an answer: a process can't be read while it ends.
        while !matches!(atrium_host::supervise::identify(pid), Ok(None)) {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await;
}

/// Every file below a folder, with its content: what a test compares to say
/// that nothing was touched.
pub fn contents(dir: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    let mut all = BTreeMap::new();
    let mut dirs = vec![dir.to_owned()];
    while let Some(dir) = dirs.pop() {
        for entry in fs::read_dir(&dir).unwrap() {
            let path = entry.unwrap().path();
            let meta = fs::symlink_metadata(&path).unwrap();
            if meta.is_dir() {
                dirs.push(path.clone());
                all.insert(path, b"dir".to_vec());
            } else if meta.is_file() {
                all.insert(path.clone(), fs::read(&path).unwrap());
            } else {
                all.insert(path.clone(), path.as_os_str().as_bytes().to_vec());
            }
        }
    }
    all
}
