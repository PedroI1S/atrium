//! Fixtures for check runs and worktree threads (stage C).
use super::*;
use crate::common::{Script, folder};
use atrium_protocol::agent::Provider;
use atrium_protocol::checks::*;
use atrium_protocol::policy::Preset;
use atrium_protocol::thread::ThreadSummary;
use atrium_protocol::wire::{AgentLaunch, ErrorCode, LocationRequest};
use std::time::Duration;

/// Checks inherit the daemon's environment, `HOME` included, and here the
/// daemon runs in the test's process. So a test whose checks run goes again in
/// a child of its own, with nothing but `PATH` and a temporary `HOME`. False
/// in the parent, once the child passed.
pub async fn isolated(test: &str) -> bool {
    const CHILD: &str = "ATRIUM_TEST_ISOLATED";
    if std::env::var_os(CHILD).is_some() {
        return true;
    }
    let home = folder();
    let output = tokio::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", test, "--nocapture", "--include-ignored"])
        .env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap())
        .env("HOME", home.path())
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env(CHILD, "1")
        .kill_on_drop(true)
        .output();
    // Its own waits end first, and say what for.
    let output = tokio::time::timeout(crate::common::SOON * 6, output)
        .await
        .expect("the isolated test ends")
        .unwrap();
    let shown = |bytes: &[u8]| String::from_utf8_lossy(bytes).into_owned();
    let stdout = shown(&output.stdout);
    assert!(
        output.status.success() && stdout.contains("1 passed"),
        "{stdout}\n{}",
        shown(&output.stderr)
    );
    false
}

/// A file in the isolated child's `HOME`, which checks know as `$HOME/name`.
pub fn home(name: &str) -> PathBuf {
    let home = PathBuf::from(std::env::var_os("HOME").unwrap());
    assert!(
        home.starts_with("/tmp") && std::env::var_os("ATRIUM_TEST_ISOLATED").is_some(),
        "only an isolated test has a HOME of its own"
    );
    home.join(name)
}

/// The shell command of a check that runs until `open(gate)`. It also ends
/// when the test's `HOME` is removed, so a failed test leaves no process.
pub fn waits(gate: &str) -> String {
    format!("while test -d $HOME && ! test -e $HOME/{gate}; do sleep 0.02; done")
}

/// Says what an isolated test waits for next. The parent shows it if the test
/// fails, so a wait that runs out somewhere else has a name.
pub fn step(what: &str) {
    eprintln!("next: {what}");
}

/// Polls until `check` holds, and says what didn't come.
pub async fn wait(what: &str, mut check: impl FnMut() -> bool) {
    let held = tokio::time::timeout(crate::common::SOON, async {
        while !check() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    });
    assert!(held.await.is_ok(), "still waiting for {what}");
}

/// A queued run that no daemon made, number `n`, with one check.
pub fn record(ws: &WorkspaceSummary, tree: &WorktreeId, n: u64) -> atrium_core::RunRecord {
    let sha256 = "1".repeat(64);
    let check = CheckDef {
        name: "ok".into(),
        command: "true".into(),
        timeout_s: 60,
    };
    atrium_core::RunRecord {
        config: RunConfig {
            sha256: sha256.clone(),
            checks: vec![check],
            prepare: None,
            env: vec![],
            fail_fast: false,
        },
        selected: vec!["ok".into()],
        summary: CheckRunSummary {
            run_id: CheckRunId(format!("run_{n:016x}")),
            seq: 0,
            workspace_id: ws.workspace_id.clone(),
            worktree_id: tree.clone(),
            thread_id: None,
            trigger: CheckTrigger::Manual,
            state: CheckRunState::Queued,
            results: vec![CheckResult {
                name: "ok".into(),
                status: CheckStatus::Pending,
                duration_ms: None,
                output_bytes: 0,
                dropped_bytes: 0,
                log_error: false,
            }],
            complete: true,
            config_sha256: sha256,
            slot: None,
            changed_during_run: None,
            cleanup: None,
            queued_at_ms: n,
            started_at_ms: None,
            finished_at_ms: None,
        },
    }
}

/// Stores `record` as queued, then as passed. The folders to unlink.
pub async fn passed(store: &dyn WorkspaceStore, run: &atrium_core::RunRecord) -> Vec<PathBuf> {
    store.insert_run(run).await.unwrap();
    let mut run = run.summary.clone();
    run.results[0].status = CheckStatus::Passed;
    run.finished_at_ms = Some(run.queued_at_ms + 1);
    run.state = CheckRunState::Finished {
        outcome: RunOutcome::Passed,
    };
    store.finish_run(&run).await.unwrap()
}

pub fn open(gate: &str) {
    std::fs::write(home(gate), "").unwrap();
}

/// One workspace with one repository, whose `atrium.toml` is trusted.
pub struct Project {
    pub rig: Rig,
    pub wire: Wire,
    pub path: PathBuf,
    pub ws: WorkspaceSummary,
    /// The main checkout.
    pub tree: WorktreeId,
}

impl Project {
    pub async fn new(toml: &str) -> Self {
        Self::on(Rig::start().await, toml).await
    }

    pub async fn on(rig: Rig, toml: &str) -> Self {
        let mut wire = rig.dev().await;
        let path = repo(&rig, "main").await;
        let ws = add(&mut wire, &path).await;
        let trees = view(&rig).await.trees;
        let main = trees
            .into_iter()
            .find(|tree| tree.kind == WorktreeKind::Main && tree.workspace_id == ws.workspace_id);
        let tree = main.unwrap().worktree_id;
        let mut project = Self {
            rig,
            wire,
            path,
            ws,
            tree,
        };
        project.trust(toml).await;
        project
    }

    /// Its repository also has linked worktrees, one for each name.
    pub async fn with_trees<const N: usize>(
        toml: &str,
        names: [&str; N],
    ) -> (Self, [WorktreeSummary; N]) {
        let rig = Rig::start().await;
        let root = repo(&rig, "main").await;
        for name in names {
            let path = root.with_file_name(name);
            let path = path.to_str().unwrap();
            git(&root, &["worktree", "add", "-b", name, path]).await;
        }
        let project = Self::on(rig, toml).await;
        let trees = view(&project.rig).await.trees;
        let named = names.map(|name| {
            let mut trees = trees.iter();
            let tree = trees.find(|tree| Path::new(&tree.path).ends_with(name));
            tree.unwrap().clone()
        });
        (project, named)
    }

    pub async fn run_in(&mut self, tree: &WorktreeSummary) -> CheckRunSummary {
        let run = self.wire.ok(run_cmd(&tree.worktree_id, None)).await;
        serde_json::from_value(run).unwrap()
    }

    pub async fn finished_in(
        &mut self,
        tree: &WorktreeSummary,
        id: &CheckRunId,
    ) -> CheckRunSummary {
        let tree = &tree.worktree_id;
        run_when(&mut self.wire, tree, id, |run| outcome(run).is_some()).await
    }

    pub fn write(&self, toml: &str) {
        std::fs::write(self.path.join("atrium.toml"), toml).unwrap();
    }

    pub async fn trust(&mut self, toml: &str) {
        self.write(toml);
        let sha256 = config(&mut self.wire, &self.ws).await.sha256.unwrap();
        self.wire.ok(trust_cmd(&self.ws, sha256)).await;
    }

    pub async fn settings(&mut self, change: impl FnOnce(&mut WorkspaceSettings)) {
        let mut settings = WorkspaceSettings::default();
        change(&mut settings);
        self.wire
            .ok(Cmd::UpdateWorkspace {
                workspace_id: self.ws.workspace_id.clone(),
                name: None,
                settings: Some(settings),
            })
            .await;
    }

    pub async fn run(&mut self, checks: Option<&[&str]>) -> CheckRunSummary {
        let run = self.wire.ok(run_cmd(&self.tree, checks)).await;
        serde_json::from_value(run).unwrap()
    }

    pub async fn refused(&mut self, checks: Option<&[&str]>) -> ErrorCode {
        self.wire.refused(run_cmd(&self.tree, checks)).await
    }

    pub async fn runs(&mut self) -> Vec<CheckRunSummary> {
        runs(&mut self.wire, &self.tree).await
    }

    pub async fn when(
        &mut self,
        id: &CheckRunId,
        check: impl Fn(&CheckRunSummary) -> bool,
    ) -> CheckRunSummary {
        run_when(&mut self.wire, &self.tree, id, check).await
    }

    pub async fn finished(&mut self, id: &CheckRunId) -> CheckRunSummary {
        self.when(id, |run| outcome(run).is_some()).await
    }

    /// A Normal thread in the main checkout, its session started.
    pub async fn thread(&mut self) -> (ThreadSummary, Script) {
        let started = self.wire.ok(in_tree(Preset::Normal, &self.tree)).await;
        let mut script = self.rig.script().await;
        script.started("native").await;
        (serde_json::from_value(started).unwrap(), script)
    }

    /// Boots the same home again and connects to it.
    pub async fn reboot(&mut self) {
        self.rig.boot(|_| {}).await;
        self.wire = self.rig.dev().await;
    }
}

pub fn run_cmd(tree: &WorktreeId, checks: Option<&[&str]>) -> Cmd {
    Cmd::RunChecks {
        worktree_id: tree.clone(),
        checks: checks.map(|names| names.iter().map(|name| (*name).to_owned()).collect()),
        thread_id: None,
    }
}

pub async fn runs(wire: &mut Wire, tree: &WorktreeId) -> Vec<CheckRunSummary> {
    let list = wire
        .ok(Cmd::ListCheckRuns {
            worktree_id: tree.clone(),
        })
        .await;
    serde_json::from_value::<CheckRunList>(list).unwrap().runs
}

pub async fn run_when(
    wire: &mut Wire,
    tree: &WorktreeId,
    id: &CheckRunId,
    check: impl Fn(&CheckRunSummary) -> bool,
) -> CheckRunSummary {
    soon(async {
        loop {
            let runs = runs(wire, tree).await;
            if let Some(run) = runs.into_iter().find(|run| run.run_id == *id && check(run)) {
                return run;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
}

pub fn outcome(run: &CheckRunSummary) -> Option<&RunOutcome> {
    match &run.state {
        CheckRunState::Finished { outcome } => Some(outcome),
        _ => None,
    }
}

pub fn names(run: &CheckRunSummary) -> Vec<&str> {
    run.results.iter().map(|r| r.name.as_str()).collect()
}

pub fn agent(preset: Preset) -> AgentLaunch {
    AgentLaunch::Native {
        provider: Provider::Claude,
        model: None,
        effort: None,
        preset,
    }
}

pub fn in_tree(preset: Preset, tree: &WorktreeId) -> Cmd {
    Cmd::StartThread {
        agent: agent(preset),
        message: None,
        location: LocationRequest::Existing {
            worktree_id: tree.clone(),
        },
    }
}
