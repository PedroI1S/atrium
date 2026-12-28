//! Both stores of a daemon, with gates: a test names a call, and the next one
//! waits before or after it is done until the test lets it go, or fails. So a
//! test puts something exactly between two steps, with no clock.
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use atrium_agents::{AdapterError, AgentAdapter, Session, SessionConfig, Transport};
use atrium_core::*;
use atrium_host::BoxFuture;
use atrium_host::supervise::{ProcessId, ProcessIdentity, ProcessOwner};
use atrium_protocol::agent::{
    AgentEvent, AgentEventEnvelope, Provider, SessionCommand, TurnOutcome,
};
use atrium_protocol::checks::{CheckRunId, CheckRunSummary};
use atrium_protocol::git::GitOpSummary;
use atrium_protocol::policy::{EnforcementDescriptor, Rule, RuleId};
use atrium_protocol::thread::{ThreadId, ThreadSummary};
use atrium_protocol::wire::{EventId, StoredEvent};
use atrium_protocol::workspace::*;
use serde_json::Value;
use tokio::sync::{mpsc, watch};

use super::SOON;

#[derive(Clone)]
enum Rules {
    Before(Arc<Gate>),
    After(Arc<Gate>),
    Fail,
}

struct Gate {
    reached: watch::Sender<bool>,
    open: watch::Sender<bool>,
}

impl Gate {
    async fn pass(&self) {
        self.reached.send_replace(true);
        let _ = self.open.subscribe().wait_for(|open| *open).await;
    }
}

/// A call that is being held. It goes on when this is dropped.
pub(crate) struct Held(Arc<Gate>);

impl Held {
    pub(crate) async fn reached(&self) {
        let mut reached = self.0.reached.subscribe();
        let reached = tokio::time::timeout(SOON, reached.wait_for(|reached| *reached));
        reached.await.expect("the call comes").unwrap();
    }
}

impl Drop for Held {
    fn drop(&mut self) {
        self.0.open.send_replace(true);
    }
}

#[derive(Default)]
pub(crate) struct Gates(Mutex<HashMap<&'static str, Rules>>);

impl Gates {
    fn gate(&self, call: &'static str, rule: fn(Arc<Gate>) -> Rules) -> Held {
        let gate = Arc::new(Gate {
            reached: watch::channel(false).0,
            open: watch::channel(false).0,
        });
        self.0.lock().unwrap().insert(call, rule(gate.clone()));
        Held(gate)
    }

    /// The next calls wait before the store hears of them.
    pub(crate) fn before(&self, call: &'static str) -> Held {
        self.gate(call, Rules::Before)
    }

    /// The store does it at once, and whoever called hears of it late.
    pub(crate) fn after(&self, call: &'static str) -> Held {
        self.gate(call, Rules::After)
    }

    pub(crate) fn fail(&self, call: &'static str) {
        self.0.lock().unwrap().insert(call, Rules::Fail);
    }

    pub(crate) fn clear(&self, call: &'static str) {
        self.0.lock().unwrap().remove(call);
    }

    async fn pass<T>(
        &self,
        call: &'static str,
        done: impl Future<Output = StoreResult<T>>,
    ) -> StoreResult<T> {
        let rule = self.0.lock().unwrap().get(call).cloned();
        match rule {
            None => done.await,
            Some(Rules::Fail) => Err(std::io::Error::other("a full disk").into()),
            Some(Rules::Before(gate)) => {
                gate.pass().await;
                done.await
            }
            Some(Rules::After(gate)) => {
                let result = done.await;
                gate.pass().await;
                result
            }
        }
    }

    pub(crate) fn install(options: &mut crate::Options) -> Arc<Self> {
        let gates = Arc::new(Self::default());
        let ours = gates.clone();
        options.workspaces_wrapper = Some(Arc::new(move |store| {
            let gates = ours.clone();
            Arc::new(Gated { store, gates })
        }));
        let ours = gates.clone();
        options.store_wrapper = Some(Arc::new(move |store| {
            let gates = ours.clone();
            Arc::new(Gated { store, gates })
        }));
        gates
    }
}

struct Gated<S: ?Sized> {
    gates: Arc<Gates>,
    store: Arc<S>,
}

macro_rules! gated {
    ($($name:ident($($arg:ident: $of:ty),*) -> $result:ty;)*) => {
        $(fn $name(&self, $($arg: $of),*) -> BoxFuture<'_, StoreResult<$result>> {
            let done = self.store.$name($($arg),*);
            Box::pin(self.gates.pass(stringify!($name), done))
        })*
    };
}

impl WorkspaceStore for Gated<dyn WorkspaceStore> {
    gated! {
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
        process_intent(owner: &ProcessOwner) -> ProcessId;
        process_clear(id: ProcessId) -> ();
        process_retire_unverified(id: ProcessId, blocks: &[Block]) -> ();
        processes() -> Vec<ProcessRecord>;
        add_block(block: &Block) -> ();
        remove_block(id: &BlockId) -> ();
        blocks() -> Vec<Block>;
    }

    /// The gate `confirm_check` is for the processes of checks: git's are
    /// recorded too.
    fn process_confirm(
        &self,
        id: ProcessId,
        identity: &ProcessIdentity,
    ) -> BoxFuture<'_, StoreResult<()>> {
        let identity = identity.clone();
        Box::pin(async move {
            let rows = self.store.processes().await?;
            let check = rows
                .iter()
                .any(|row| row.id == id && matches!(row.owner, ProcessOwner::CheckRun { .. }));
            let call = if check {
                "confirm_check"
            } else {
                "confirm_git"
            };
            let done = self.store.process_confirm(id, &identity);
            self.gates.pass(call, done).await
        })
    }
}

impl Store for Gated<dyn Store> {
    gated! {
        create_thread(new: NewThread) -> ThreadSummary;
        begin_incarnation(thread: &ThreadId) -> u32;
        set_process(
            thread: &ThreadId, incarnation: u32, process: Option<ProcessIdentity>
        ) -> ();
        append(
            thread: &ThreadId, incarnation: u32, events: Vec<AgentEventEnvelope>
        ) -> Vec<StoredEvent>;
        signal(thread: &ThreadId, signal: Signal) -> ThreadSummary;
        events_after(
            thread: &ThreadId, after: Option<EventId>, limit: usize
        ) -> Vec<StoredEvent>;
        last_event(thread: &ThreadId) -> Option<EventId>;
        thread(thread: &ThreadId) -> Option<ThreadSummary>;
        threads() -> Vec<ThreadSummary>;
        archive(thread: &ThreadId) -> ();
        rename(thread: &ThreadId, title: &str) -> ThreadSummary;
        mark_read(thread: &ThreadId) -> ();
        set_enforcement(
            thread: &ThreadId, incarnation: u32, descriptor: EnforcementDescriptor
        ) -> ();
        resume_id(thread: &ThreadId) -> Option<String>;
        launch(thread: &ThreadId) -> Option<NewThread>;
        open_items(thread: &ThreadId, incarnation: u32) -> OpenItems;
        live_processes() -> Vec<(ThreadId, u32, ProcessIdentity)>;
        unfinished_incarnations() -> Vec<(ThreadId, u32)>;
        rules() -> (u64, Vec<Rule>);
        create_rule(rule: Rule) -> Rule;
        delete_rule(rule: &RuleId) -> ();
        settings() -> Vec<(String, Value)>;
        set_setting(key: &str, value: Value) -> ();
        snapshot(dir: &Path) -> PathBuf;
    }

    fn storage_status(&self) -> StorageStatus {
        self.store.storage_status()
    }

    fn requests(&self) -> Arc<dyn RequestStore> {
        self.store.requests()
    }

    fn workspaces(&self) -> Arc<dyn WorkspaceStore> {
        self.store.workspaces()
    }
}

/// An agent that only tells the test where it was started. Its session lasts
/// until the test drops the [`Started`], whatever it is told.
pub(crate) struct Agent(mpsc::UnboundedSender<Started>);

pub(crate) struct Started {
    pub(crate) config: SessionConfig,
    seq: u64,
    events: mpsc::Sender<AgentEventEnvelope>,
    _commands: mpsc::Receiver<SessionCommand>,
}

impl Agent {
    pub(crate) fn install(options: &mut crate::Options) -> mpsc::UnboundedReceiver<Started> {
        let (agent, started) = mpsc::unbounded_channel();
        options.adapters = vec![Arc::new(Self(agent))];
        started
    }
}

impl Started {
    async fn emit(&mut self, event: AgentEvent) {
        let envelope = AgentEventEnvelope {
            incarnation: 0,
            seq: self.seq,
            at_ms: 1,
            event,
        };
        self.seq += 1;
        self.events.send(envelope).await.unwrap();
    }

    /// What a thread needs to be resumed later.
    pub(crate) async fn named(&mut self) {
        let event = AgentEvent::SessionStarted {
            provider: Provider::Claude,
            native_session_id: "native".into(),
            model: None,
            tools: Vec::new(),
            enforcement: descriptor(),
        };
        self.emit(event).await;
    }

    /// A turn that goes on until the test drops this.
    pub(crate) async fn busy(&mut self, turn: u32) {
        self.emit(AgentEvent::TurnStarted { turn }).await;
    }

    pub(crate) async fn turn(&mut self, turn: u32) {
        self.busy(turn).await;
        let outcome = TurnOutcome::Completed;
        let usage = None;
        self.emit(AgentEvent::TurnCompleted {
            turn,
            outcome,
            usage,
        })
        .await;
    }
}

fn descriptor() -> EnforcementDescriptor {
    let none = Vec::new;
    EnforcementDescriptor::evaluate(Provider::Claude, None, false, none(), vec![], vec![])
}

impl AgentAdapter for Agent {
    fn provider(&self) -> Provider {
        Provider::Claude
    }

    fn tested_versions(&self) -> &'static [&'static str] {
        &[]
    }

    fn probe<'a>(&'a self, _: &'a SessionConfig) -> BoxFuture<'a, EnforcementDescriptor> {
        Box::pin(async { descriptor() })
    }

    fn start(
        &self,
        config: SessionConfig,
        _: Transport,
    ) -> BoxFuture<'_, Result<Session, AdapterError>> {
        Box::pin(async move {
            let (events, receiver) = mpsc::channel(atrium_agents::EVENT_BUFFER);
            let (commands, inbox) = mpsc::channel(atrium_agents::COMMAND_BUFFER);
            let _ = self.0.send(Started {
                config,
                seq: 0,
                events,
                _commands: inbox,
            });
            Ok(Session {
                descriptor: descriptor(),
                process: None,
                events: receiver,
                commands,
            })
        })
    }
}
