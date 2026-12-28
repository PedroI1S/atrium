//! Agent sessions: starting an incarnation, pumping its events into the
//! store, and closing what it left open (contract §5, §6.1, §10).
//!
//! One task per session. It owns the adapter's event receiver, so events of
//! a thread are stored in the order the adapter produced them, a batch per
//! transaction. Whatever happens to the adapter (it fails to start, its
//! stream ends without `SessionEnded`, the store refuses a batch), the task
//! ends the same way: the incarnation's closing events are in the store,
//! built from the store's projections of what is still open, never from the
//! history.

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use atrium_agents::{
    AgentAdapter, PermissionPolicy, SHUTDOWN_GRACE, Session, SessionConfig, Transport,
};
use atrium_core::policy::{SessionGate, SessionGateConfig, StoreRules};
use atrium_core::{ApprovalLedger, RequestKey, Signal, StoreError, StoreResult};
use atrium_host::supervise::{self, CancelToken, ProcessIdentity};
use atrium_protocol::agent::{
    AgentEvent, AgentEventEnvelope, MessageBody, MessageKind, Provider, RequestOutcome,
    SessionCommand, ToolStatus, TurnOutcome,
};
use atrium_protocol::limits::COMMAND_DEADLINE;
use atrium_protocol::policy::Preset;
use atrium_protocol::thread::{Cleanup, Location, ThreadId, ThreadSummary};
use atrium_protocol::wire::{AgentLaunch, ErrorCode, EventId, LocationRequest, StoredEvent};
use atrium_protocol::workspace::{WorktreeId, WorktreeState, WorktreeSummary};
use tokio::sync::{mpsc, watch};
use tokio::time::Instant;

use crate::commands::Decision;
use crate::{Failure, Inner, Phase, commands, failure, fake, now_ms, store_failure};
use place::Place;

pub(crate) mod place;
#[cfg(test)]
mod tests;

/// How often a start that the store doesn't let go of is undone again.
const UNDO_EVERY: Duration = Duration::from_secs(2);

/// Events stored per transaction, at most.
const BATCH_EVENTS: usize = 256;

/// How long a session that was told to stop has to deliver its closing
/// events (the adapter's own cleanup is bounded by `SHUTDOWN_GRACE`). After
/// that the daemon lets go of it and closes the incarnation itself.
const STOP_PATIENCE: Duration = Duration::from_secs(SHUTDOWN_GRACE.as_secs() * 3);

/// How long a command may wait for room in a session's command queue.
const COMMAND_PATIENCE: Duration = Duration::from_secs(5);

/// A thread's running session, as the rest of the daemon sees it.
pub(crate) struct Live {
    /// Removal must see even a session whose thread isn't listed yet, or
    /// whose thread was archived while the session was ending.
    pub(crate) worktree: Option<WorktreeId>,
    incarnation: AtomicU32,
    /// `None` until the adapter has started.
    commands: Mutex<Option<mpsc::Sender<SessionCommand>>>,
    turn: AtomicBool,
    stop: watch::Sender<bool>,
    /// Set as soon as this incarnation stops or commits a terminal event
    /// (`Ended`, `Failed`, `Interrupted`), so a `ResumeThread` waits for
    /// teardown instead of racing with it.
    terminal: AtomicBool,
    /// Set once `run()` has removed `self` from `Inner::sessions` and finished
    /// its final store cleanup.
    done: watch::Sender<bool>,
    /// Held while events that end requests (a resolution, a turn's or the
    /// session's end) are stored and the ledger follows them, and while a
    /// resolution is checked by the ledger and passed to the session. So a
    /// resolution is either before such an event in the history, or
    /// refused: never accepted after it.
    pub(crate) requests: tokio::sync::Mutex<()>,
}

impl Live {
    fn new(location: &Location) -> Self {
        Self {
            worktree: match location {
                Location::Home => None,
                Location::Worktree { worktree_id, .. } => Some(worktree_id.clone()),
            },
            incarnation: AtomicU32::new(0),
            commands: Mutex::new(None),
            turn: AtomicBool::new(false),
            stop: watch::channel(false).0,
            terminal: AtomicBool::new(false),
            done: watch::channel(false).0,
            requests: tokio::sync::Mutex::new(()),
        }
    }

    pub(crate) fn incarnation(&self) -> u32 {
        self.incarnation.load(Ordering::Relaxed)
    }

    pub(crate) fn turn_running(&self) -> bool {
        self.turn.load(Ordering::Relaxed)
    }

    pub(crate) fn mark_terminal(&self) {
        self.terminal.store(true, Ordering::Release);
    }

    pub(crate) fn is_terminal(&self) -> bool {
        self.terminal.load(Ordering::Acquire)
    }

    fn finish(&self) {
        self.mark_terminal();
        self.done.send_replace(true);
    }

    pub(crate) async fn finished(&self) {
        let mut rx = self.done.subscribe();
        let _ = rx.wait_for(|done| *done).await;
    }

    fn sender(&self) -> Option<mpsc::Sender<SessionCommand>> {
        self.commands
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    fn set_sender(&self, sender: Option<mpsc::Sender<SessionCommand>>) {
        *self.commands.lock().unwrap_or_else(PoisonError::into_inner) = sender;
    }

    /// Tells the session to end. Works at any point of its life, the start
    /// included.
    pub(crate) fn stop(&self) {
        self.mark_terminal();
        self.stop.send_replace(true);
        if let Some(sender) = self.sender() {
            // A full queue is fine: the pump sees the flag and, if the
            // session doesn't end, lets go of it.
            let _ = sender.try_send(SessionCommand::Shutdown);
        }
    }

    /// Passes a command to the session.
    pub(crate) async fn send(&self, command: SessionCommand) -> Result<(), Failure> {
        let not_running = || failure(ErrorCode::NotRunning, "the session isn't running");
        let sender = self.sender().ok_or_else(not_running)?;
        match tokio::time::timeout(COMMAND_PATIENCE, sender.send(command)).await {
            Ok(Ok(())) => Ok(()),
            Ok(Err(_)) => Err(not_running()),
            Err(_) => Err(failure(
                ErrorCode::Internal,
                "the session isn't taking commands",
            )),
        }
    }
}

/// One incarnation's provider process, as the daemon knows it.
#[derive(Default)]
struct Process {
    /// Set as soon as the adapter reports the process (`on_spawn`).
    identity: Mutex<Option<ProcessIdentity>>,
    /// Orders the store's record of it: `true` once the incarnation is
    /// over, after which a report that comes late is not recorded.
    over: tokio::sync::Mutex<bool>,
}

impl Process {
    fn identity(&self) -> Option<ProcessIdentity> {
        self.identity
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    fn seen(&self, identity: &ProcessIdentity) {
        *self.identity.lock().unwrap_or_else(PoisonError::into_inner) = Some(identity.clone());
    }
}

pub(crate) enum Agent {
    Native(Arc<dyn AgentAdapter>),
    Fake(fake::Params),
}

/// How to start an incarnation.
pub(crate) struct Launch {
    pub(crate) agent: Agent,
    pub(crate) provider: Provider,
    pub(crate) model: Option<String>,
    pub(crate) effort: Option<String>,
    pub(crate) preset: Preset,
    /// The thread's own.
    pub(crate) location: Location,
    /// A workspace thread's command, which starts nothing past its deadline.
    pub(crate) decision: Option<Decision>,
    /// The thread isn't in the list yet. It is shown once its session has its
    /// place and its first state is stored, so whoever sees the thread can
    /// also stop it, and one that can't start is never seen.
    pub(crate) pending_title: Option<String>,
    /// The native session id to resume.
    pub(crate) resume: Option<String>,
    /// Sent as the first user message once the session has started.
    pub(crate) message: Option<String>,
}

/// How a session's event stream ended.
#[derive(Default)]
struct Pumped {
    /// `SessionEnded` was stored, with this exit code.
    ended: Option<Option<i32>>,
    /// A fatal error to record when the daemon closes the incarnation.
    error: Option<String>,
    /// Why it ended, for `SessionEnded.reason`.
    reason: Option<String>,
    /// The thread has a newer incarnation: nothing of this one is closed.
    stale: bool,
}

/// Whether a batch can change what a thread's summary shows. Streaming text
/// and tool output alone don't, so a long answer isn't a stream of updates.
fn shows_in_summary(events: &[StoredEvent], unread: bool) -> bool {
    events.iter().any(|stored| match &stored.envelope.event {
        // The first assistant text of a reply sets `unread`.
        AgentEvent::MessageDelta { kind, .. } => !unread && *kind != MessageKind::User,
        AgentEvent::ToolCallUpdated { .. }
        | AgentEvent::Usage { .. }
        | AgentEvent::ContextUpdated { .. }
        | AgentEvent::QuotaUpdated { .. }
        | AgentEvent::PlanUpdated { .. }
        | AgentEvent::Unmapped { .. } => false,
        _ => true,
    })
}

impl Inner {
    /// Waits for any finishing session on `thread` to finish tearing down, or
    /// refuses immediately if an active (non-terminal) session holds the slot.
    pub(crate) async fn wait_if_ending(
        &self,
        thread: &ThreadId,
        decision: Option<&Decision>,
    ) -> Result<(), Failure> {
        loop {
            let existing = self.sessions().get(thread).cloned();
            match existing {
                Some(live) if live.is_terminal() => ended(&live, decision).await?,
                Some(_) => {
                    return Err(failure(
                        ErrorCode::Invalid,
                        "the thread already has a session",
                    ));
                }
                None => return Ok(()),
            }
        }
    }

    /// A worktree that a session can start in. One that is being created
    /// counts: the session waits for it.
    fn usable(&self, worktree: &WorktreeId) -> Result<WorktreeSummary, Failure> {
        let tree = self
            .hub()
            .ws
            .trees
            .get(worktree)
            .cloned()
            .ok_or_else(crate::workspaces::unknown)?;
        match tree.state {
            WorktreeState::Ready | WorktreeState::Creating => Ok(tree),
            _ => Err(failure(ErrorCode::Precondition, "the worktree isn't ready")),
        }
    }

    /// Begins a new incarnation of `thread` and starts its session in the
    /// background. Returns the thread as it is while starting.
    pub(crate) async fn launch(
        self: &Arc<Self>,
        thread: &ThreadId,
        launch: Launch,
    ) -> Result<ThreadSummary, Failure> {
        self.launch_in(thread, launch, None).await
    }

    pub(crate) async fn launch_in(
        self: &Arc<Self>,
        thread: &ThreadId,
        launch: Launch,
        creation: Option<crate::worktrees::Creation>,
    ) -> Result<ThreadSummary, Failure> {
        let live = Arc::new(Live::new(&launch.location));
        let mut begun = None;
        let starting = async {
            if creation.is_none() {
                self.reserve(thread, &launch, &live).await?;
            }
            let incarnation = self
                .store
                .begin_incarnation(thread)
                .await
                .map_err(store_failure)?;
            begun = Some(incarnation);
            let summary = self
                .store
                .signal(thread, Signal::Starting)
                .await
                .map_err(store_failure)?;
            if let Some(mut creation) = creation {
                // The empty title still hides this thread, even on restart.
                // No worktree or session has been published yet.
                let decision = launch.decision.as_ref().expect("workspace start");
                let title = launch.pending_title.as_ref().expect("new thread");
                let edit = self.ws.edit_until(self, decision.until).await?;
                if matches!(launch.agent, Agent::Native(_)) {
                    crate::blocks::can_spawn(self)?;
                }
                let tracked = creation.admit(self, &edit, decision, true).await?;
                // The two stores have no joint transaction. A title failure
                // must end the accepted creation without touching the disk.
                let summary = match self.store.rename(thread, title).await {
                    Ok(summary) => summary,
                    Err(error) => {
                        let error = store_failure(error);
                        crate::worktrees::report_failure(
                            &edit,
                            &creation.workspace,
                            &mut creation.t,
                            &error,
                        )
                        .await;
                        return Err(error);
                    }
                };
                self.sessions().insert(thread.clone(), live.clone());
                creation.start(self, &edit, tracked);
                return Ok((incarnation, summary));
            }
            if let Some(decision) = &launch.decision {
                decision.act(self)?;
            }
            let summary = match &launch.pending_title {
                Some(title) => self
                    .store
                    .rename(thread, title)
                    .await
                    .map_err(store_failure)?,
                None => summary,
            };
            Ok((incarnation, summary))
        }
        .await;
        let (incarnation, summary) = match starting {
            Ok(started) => started,
            Err(refused) => {
                if launch.location != Location::Home {
                    self.undo(thread, begun, launch.pending_title.is_some())
                        .await;
                }
                self.release(thread, &live);
                return Err(refused);
            }
        };
        live.incarnation.store(incarnation, Ordering::Relaxed);
        if launch.pending_title.is_some() {
            self.thread_added(summary.clone()).await;
        } else {
            self.refresh_thread(thread).await;
        }
        tokio::spawn(run(self.clone(), thread.clone(), incarnation, live, launch));
        Ok(summary)
    }

    async fn reserve(
        self: &Arc<Self>,
        thread: &ThreadId,
        launch: &Launch,
        live: &Arc<Live>,
    ) -> Result<(), Failure> {
        if matches!(launch.agent, Agent::Native(_)) {
            crate::blocks::can_spawn(self)?;
        }
        let decision = launch.decision.as_ref();
        loop {
            let waiting = {
                // Removing a worktree looks for sessions under the same
                // lock: either it finds this one, or the worktree is gone
                // here (S13). Never held while a session ends.
                let _edit = match &launch.location {
                    Location::Home => None,
                    Location::Worktree {
                        workspace_id,
                        worktree_id,
                    } => {
                        let until = decision.map_or_else(
                            || std::time::Instant::now() + COMMAND_DEADLINE,
                            |decision| decision.until,
                        );
                        let edit = self.ws.edit_until(self, until).await?;
                        if let Some(decision) = decision {
                            crate::workspaces::available(self, decision.until)?;
                        }
                        if self.usable(worktree_id)?.workspace_id != *workspace_id {
                            return Err(crate::workspaces::unknown());
                        }
                        Some(edit)
                    }
                };
                let mut sessions = self.sessions();
                match sessions.get(thread) {
                    Some(existing) if existing.is_terminal() => Some(existing.clone()),
                    Some(_) => {
                        return Err(failure(
                            ErrorCode::Invalid,
                            "the thread already has a session",
                        ));
                    }
                    None => {
                        // Asked under this lock and after every wait. The
                        // phase is set before `stop_all` looks here: either
                        // this sees the stop, or `stop_all` this session.
                        if self.phase() != Phase::Running {
                            return Err(failure(ErrorCode::Invalid, "the daemon is stopping"));
                        }
                        sessions.insert(thread.clone(), live.clone());
                        None
                    }
                }
            };
            match waiting {
                Some(existing) => ended(&existing, decision).await?,
                None => break,
            }
        }
        // The other half is in `ArchiveThread`: it takes the thread off the
        // list and then looks for a session. One of the two sees the other.
        if launch.pending_title.is_none() && self.hub().thread(thread).is_none() {
            return Err(commands::unknown_thread());
        }
        Ok(())
    }

    /// Gives up the thread's place, if `live` still has it.
    fn release(&self, thread: &ThreadId, live: &Arc<Live>) {
        {
            let mut sessions = self.sessions();
            if sessions
                .get(thread)
                .is_some_and(|current| Arc::ptr_eq(current, live))
            {
                sessions.remove(thread);
            }
        }
        live.finish();
        self.quieter.notify_waiters();
    }

    /// Takes back what a workspace thread that didn't start has stored: its
    /// incarnation, and with `archive` the thread itself, which was never
    /// listed. What the store refuses now is tried again until it doesn't.
    async fn undo(self: &Arc<Self>, thread: &ThreadId, incarnation: Option<u32>, archive: bool) {
        if let Err(error) = self.try_undo(thread, incarnation, archive).await {
            eprintln!("atriumd: {thread:?} didn't start, and is still stored: {error}");
            self.undo_later(thread, incarnation, archive);
        }
    }

    fn undo_later(self: &Arc<Self>, thread: &ThreadId, incarnation: Option<u32>, archive: bool) {
        let (inner, thread) = (Arc::downgrade(self), thread.clone());
        let mut phase = self.phase.subscribe();
        tokio::spawn(async move {
            loop {
                tokio::select! {
                    _ = phase.wait_for(|phase| *phase == Phase::Stopping) => return,
                    () = tokio::time::sleep(UNDO_EVERY) => {}
                }
                let Some(inner) = inner.upgrade() else { return };
                let undone = inner.try_undo(&thread, incarnation, archive).await;
                if undone.is_ok() {
                    return;
                }
            }
        });
    }

    /// `Ok`: nothing is left to undo.
    async fn try_undo(
        &self,
        thread: &ThreadId,
        incarnation: Option<u32>,
        archive: bool,
    ) -> StoreResult<()> {
        let undone = async {
            if let Some(incarnation) = incarnation {
                let reason = Some("it didn't start in time".into());
                // SessionEnded also sets ended_ms in the same transaction.
                // A later signal could instead hit the next incarnation.
                self.close_incarnation(thread, incarnation, None, reason, None)
                    .await?;
            }
            if archive {
                self.store.archive(thread).await?;
            }
            StoreResult::Ok(())
        }
        .await;
        match undone {
            // A stale one was closed by the resume that came after it.
            Err(StoreError::UnknownThread(_) | StoreError::StaleIncarnation { .. }) => Ok(()),
            other => other,
        }
    }

    fn session_gate(
        &self,
        thread: &ThreadId,
        incarnation: u32,
        preset: Preset,
        provider: Provider,
        place: &Place,
    ) -> Arc<dyn atrium_agents::ToolGate> {
        let mut data_paths = self.data_paths.clone();
        // S15: check logs are never readable by agents.
        data_paths.extend(crate::checks::logs_dir(self));
        Arc::new(
            SessionGate::new(
                SessionGateConfig {
                    thread: thread.clone(),
                    incarnation,
                    cwd: place.cwd.clone(),
                    home: self.home.clone(),
                    atrium_data_paths: data_paths,
                    atrium_protected_paths: self.protected_paths.clone(),
                    preset,
                    provider,
                    folder: place.folder.clone(),
                    git_dirs: place.git_dirs.clone(),
                    workspace_id: place.workspace_id.clone(),
                },
                self.ledger.clone(),
                Arc::new(StoreRules(self.store.clone())),
            )
            .with_protected_prefixes(self.protected_prefixes.clone())
            .with_protected_prefixes_incomplete(self.unit_discovery_failed),
        )
    }

    fn session_config(
        self: &Arc<Self>,
        thread: &ThreadId,
        incarnation: u32,
        launch: &Launch,
        process: &Arc<Process>,
        place: &Place,
    ) -> SessionConfig {
        let gate = self.session_gate(thread, incarnation, launch.preset, launch.provider, place);
        // The process is recorded as soon as it exists, before the
        // handshake, so a daemon that dies meanwhile finds it at its next
        // start. The callback can't wait, so a task does the write.
        let (spawned, mut identities) = mpsc::unbounded_channel::<ProcessIdentity>();
        let (store, recorded, slot) = (self.store.clone(), thread.clone(), process.clone());
        tokio::spawn(async move {
            while let Some(identity) = identities.recv().await {
                let over = slot.over.lock().await;
                if !*over {
                    let _ = store
                        .set_process(&recorded, incarnation, Some(identity))
                        .await;
                }
            }
        });
        let slot = process.clone();
        SessionConfig {
            cwd: place.cwd.clone(),
            model: launch.model.clone(),
            effort: launch.effort.clone(),
            permissions: match launch.preset {
                Preset::Home => PermissionPolicy::ReadOnly,
                Preset::FullAccess => PermissionPolicy::FullAccess,
                Preset::Careful | Preset::Normal | Preset::Trusted => PermissionPolicy::Ask,
            },
            gate,
            // MCP servers are the daemon's to add, never the client's; M1
            // has none.
            mcp_servers: Vec::new(),
            resume: launch.resume.clone(),
            env: Vec::new(),
            program: None,
            on_spawn: Some(Arc::new(move |identity: &ProcessIdentity| {
                slot.seen(identity);
                let _ = spawned.send(identity.clone());
            })),
        }
    }

    /// Stores one batch and publishes it, under the publish lock, then lets
    /// the ledger and the thread list follow what was stored. `live` is the
    /// thread's session, when it has one.
    pub(crate) async fn store_batch(
        &self,
        thread: &ThreadId,
        incarnation: u32,
        batch: Vec<AgentEventEnvelope>,
        live: Option<&Live>,
    ) -> StoreResult<Vec<StoredEvent>> {
        // See `Live::requests`.
        let ends_requests = batch.iter().any(|envelope| {
            matches!(
                envelope.event,
                AgentEvent::RequestResolved { .. }
                    | AgentEvent::TurnCompleted { .. }
                    | AgentEvent::SessionEnded { .. }
            )
        });
        let _resolving = match live {
            Some(live) if ends_requests => Some(live.requests.lock().await),
            _ => None,
        };
        let terminal_in_batch = batch.iter().any(|envelope| {
            matches!(
                envelope.event,
                AgentEvent::SessionEnded { .. } | AgentEvent::Error { fatal: true, .. }
            )
        });
        let fatal_in_batch = batch
            .iter()
            .any(|envelope| matches!(envelope.event, AgentEvent::Error { fatal: true, .. }));
        if terminal_in_batch && let Some(live) = live {
            live.mark_terminal();
        }
        let stored = {
            let _publishing = self.publish.lock().await;
            let stored = self.store.append(thread, incarnation, batch).await?;
            self.hub().publish(thread, &stored);
            stored
        };
        if fatal_in_batch && let Some(live) = live {
            live.stop();
        }
        // The ledger's expiry is driven by what was stored (contract §5).
        for event in &stored {
            match &event.envelope.event {
                AgentEvent::RequestResolved {
                    request_id,
                    outcome: RequestOutcome::Cancelled | RequestOutcome::Expired,
                } => {
                    let key = RequestKey {
                        thread: thread.clone(),
                        incarnation,
                        request_id: request_id.clone(),
                    };
                    // Already final (answered, denied, redeemed) is fine.
                    let _ = self.ledger.withdraw(&key).await;
                }
                AgentEvent::TurnCompleted { turn, .. } => {
                    self.ledger.expire_turn(thread, incarnation, *turn).await;
                }
                AgentEvent::SessionEnded { .. } => {
                    self.ledger.expire_incarnation(thread, incarnation).await;
                }
                _ => {}
            }
        }
        let unread = self.hub().thread(thread).is_some_and(|shown| shown.unread);
        if shows_in_summary(&stored, unread) {
            self.refresh_thread(thread).await;
        }
        // S2: only a turn that a running session completed.
        if live.is_some() {
            for event in &stored {
                if let AgentEvent::TurnCompleted {
                    turn,
                    outcome: TurnOutcome::Completed,
                    ..
                } = event.envelope.event
                {
                    crate::checks::turn_completed(self, thread, incarnation, turn);
                }
            }
        }
        Ok(stored)
    }

    /// The thread's last stored event.
    async fn last_stored(&self, thread: &ThreadId) -> StoreResult<Option<StoredEvent>> {
        let Some(last) = self.store.last_event(thread).await? else {
            return Ok(None);
        };
        let before = last.0.checked_sub(1).map(EventId);
        let events = self.store.events_after(thread, before, 1).await?;
        Ok(events.into_iter().next())
    }

    /// Whether the incarnation's `SessionEnded` is stored.
    pub(crate) async fn incarnation_ended(
        &self,
        thread: &ThreadId,
        incarnation: u32,
    ) -> StoreResult<bool> {
        Ok(self.last_stored(thread).await?.is_some_and(|last| {
            last.envelope.incarnation == incarnation
                && matches!(last.envelope.event, AgentEvent::SessionEnded { .. })
        }))
    }

    /// Stores the closing events of an incarnation that didn't close itself,
    /// in the contract's order: an error (if any), open messages, open tool
    /// calls, pending requests, the open turn, `SessionEnded`. Does nothing
    /// (and returns `false`) if the incarnation's `SessionEnded` is already
    /// stored. The events continue the stored sequence, whatever the
    /// adapter had sent that wasn't stored.
    pub(crate) async fn close_incarnation(
        &self,
        thread: &ThreadId,
        incarnation: u32,
        error: Option<String>,
        reason: Option<String>,
        live: Option<&Live>,
    ) -> StoreResult<bool> {
        let mut seq = 0;
        if let Some(last) = self.last_stored(thread).await?
            && last.envelope.incarnation == incarnation
        {
            if matches!(last.envelope.event, AgentEvent::SessionEnded { .. }) {
                return Ok(false);
            }
            seq = last.envelope.seq.saturating_add(1);
        }
        let open = self.store.open_items(thread, incarnation).await?;
        let failed = error.is_some();
        let mut events = Vec::new();
        if let Some(message) = error {
            events.push(AgentEvent::Error {
                message,
                fatal: true,
                details: Vec::new(),
            });
        }
        for message in open.messages {
            events.push(AgentEvent::MessageCompleted {
                message_id: message.message_id,
                kind: message.kind,
                body: MessageBody::Streamed {
                    chars: message.chars,
                    deltas: message.deltas,
                    sha256: message.sha256,
                },
                elapsed_ms: None,
            });
        }
        for call_id in open.tool_calls {
            events.push(AgentEvent::ToolCallFinished {
                call_id,
                status: ToolStatus::Cancelled,
                output: None,
                error: None,
                truncated_bytes: 0,
            });
        }
        for request_id in open.requests {
            events.push(AgentEvent::RequestResolved {
                request_id,
                outcome: RequestOutcome::Cancelled,
            });
        }
        if let Some(turn) = open.turn {
            events.push(AgentEvent::TurnCompleted {
                turn,
                outcome: if failed {
                    TurnOutcome::Failed
                } else {
                    TurnOutcome::Interrupted
                },
                usage: None,
            });
        }
        events.push(AgentEvent::SessionEnded {
            exit_code: None,
            reason,
        });
        let at_ms = now_ms();
        let batch = events
            .into_iter()
            .zip(seq..)
            .map(|(event, seq)| AgentEventEnvelope {
                incarnation: 0,
                seq,
                at_ms,
                event,
            })
            .collect();
        // Closing events are accepted while the store is read-only.
        self.store_batch(thread, incarnation, batch, live).await?;
        Ok(true)
    }

    /// Reads a session's events into the store until its stream ends.
    async fn pump(
        &self,
        thread: &ThreadId,
        incarnation: u32,
        live: &Live,
        mut events: mpsc::Receiver<AgentEventEnvelope>,
    ) -> Pumped {
        let mut out = Pumped::default();
        let mut stop = live.stop.subscribe();
        let mut batch = Vec::new();
        // The store refused a batch because storage is full. The batch is
        // gone, closing events it held included, so the session's own
        // closing events can no longer be trusted to close everything:
        // nothing more of it is stored, the session is waited for, and the
        // daemon closes the incarnation from what the store has open.
        let mut closing_only = false;
        let mut deadline: Option<Instant> = None;
        loop {
            let received = tokio::select! {
                received = events.recv_many(&mut batch, BATCH_EVENTS) => received,
                _ = stop.wait_for(|stop| *stop), if deadline.is_none() => {
                    deadline = Some(Instant::now() + STOP_PATIENCE);
                    continue;
                }
                () = async { tokio::time::sleep_until(deadline.unwrap_or_else(Instant::now)).await },
                    if deadline.is_some() =>
                {
                    out.reason.get_or_insert_with(|| "the session didn't stop in time".into());
                    break;
                }
            };
            if received == 0 {
                break;
            }
            let mut ended = None;
            for (at, envelope) in batch.iter().enumerate() {
                match &envelope.event {
                    AgentEvent::TurnStarted { .. } => live.turn.store(true, Ordering::Relaxed),
                    AgentEvent::TurnCompleted { .. } => live.turn.store(false, Ordering::Relaxed),
                    AgentEvent::SessionEnded { exit_code, .. } => {
                        live.turn.store(false, Ordering::Relaxed);
                        ended = Some((at, *exit_code));
                        break;
                    }
                    _ => {}
                }
            }
            // `SessionEnded` is always the last event.
            if let Some((at, _)) = ended {
                batch.truncate(at + 1);
            }
            if closing_only {
                batch.clear();
            }
            if !batch.is_empty() {
                match self
                    .store_batch(thread, incarnation, std::mem::take(&mut batch), Some(live))
                    .await
                {
                    Ok(_) => {
                        if let Some((_, exit_code)) = ended {
                            out.ended = Some(exit_code);
                        }
                    }
                    Err(StoreError::StaleIncarnation { .. }) => {
                        out.stale = true;
                        break;
                    }
                    // Not an error of the session's: the thread is
                    // interrupted, and resumable when space returns. Its
                    // closing events are still accepted.
                    Err(StoreError::ReadOnly { .. }) => {
                        closing_only = true;
                        out.reason.get_or_insert_with(|| "storage is full".into());
                        live.mark_terminal();
                        if self
                            .store
                            .signal(thread, Signal::StorageReadOnly)
                            .await
                            .is_ok()
                        {
                            self.refresh_thread(thread).await;
                        }
                        live.stop();
                    }
                    // The batch is lost (an event over `MAX_EVENT_BYTES`, a
                    // store that fails): what follows would be a history
                    // with a hole in it. The session is let go of here, and
                    // the daemon closes the incarnation with the error.
                    Err(other) => {
                        out.error = Some(format!("an event couldn't be stored: {other}"));
                        break;
                    }
                }
            }
            self.quieter.notify_waiters();
            if ended.is_some() {
                break;
            }
        }
        out
    }
}

/// Waits for a session to end, at most until the command's deadline.
async fn ended(session: &Live, decision: Option<&Decision>) -> Result<(), Failure> {
    let Some(decision) = decision else {
        session.finished().await;
        return Ok(());
    };
    tokio::time::timeout_at(decision.until.into(), session.finished())
        .await
        .map_err(|_| crate::workspaces::deadline())
}

/// One session, from the adapter's start to the incarnation's end.
async fn run(
    inner: Arc<Inner>,
    thread: ThreadId,
    incarnation: u32,
    live: Arc<Live>,
    mut launch: Launch,
) {
    /// What became of the thread's first message.
    #[derive(PartialEq)]
    enum First {
        Taken,
        /// The session didn't take it in time.
        NotTaken,
        /// The session was told to stop before it took it.
        Stopped,
    }
    enum Started {
        Session(Session),
        Stopped,
        Failed(String),
    }
    struct SessionGuard {
        inner: Arc<Inner>,
        thread: ThreadId,
        live: Arc<Live>,
    }

    impl Drop for SessionGuard {
        fn drop(&mut self) {
            self.inner.release(&self.thread, &self.live);
        }
    }

    let _guard = SessionGuard {
        inner: inner.clone(),
        thread: thread.clone(),
        live: live.clone(),
    };
    let mut stop = live.stop.subscribe();
    let process = Arc::new(Process::default());
    let place = if launch.location == Location::Home {
        Some(Ok(Place::home(&inner)))
    } else {
        let cancel = CancelToken::default();
        let resolving = place::resolve(&inner, &launch.location, cancel.clone());
        tokio::pin!(resolving);
        let resolved = tokio::select! {
            place = &mut resolving => Some(place),
            _ = stop.wait_for(|stop| *stop) => None,
        };
        if resolved.is_none() {
            // Never drop it: its git process is still being cleaned up.
            cancel.cancel();
            let _ = resolving.await;
        }
        resolved
    };
    let started = match (&launch.agent, &place) {
        (_, None) => Started::Stopped,
        // Archived, or the daemon stops: the agent isn't started to be killed.
        _ if *stop.borrow() => Started::Stopped,
        (_, Some(Err(error))) => Started::Failed(error.clone()),
        (Agent::Fake(params), Some(Ok(place))) => {
            let gate =
                inner.session_gate(&thread, incarnation, launch.preset, launch.provider, place);
            Started::Session(fake::start(*params, launch.message.take(), gate))
        }
        (Agent::Native(_), _) if crate::blocks::can_spawn(&inner).is_err() => {
            Started::Failed("Process starts blocked pending cleanup".into())
        }
        (Agent::Native(adapter), Some(Ok(place))) => {
            let config = inner.session_config(&thread, incarnation, &launch, &process, place);
            tokio::select! {
                started = adapter.start(config, Transport::Local) => match started {
                    Ok(session) => Started::Session(session),
                    Err(error) => Started::Failed(error.to_string()),
                },
                // Dropping the start drops the adapter's child with it.
                _ = stop.wait_for(|stop| *stop) => Started::Stopped,
            }
        }
    };
    let mut first_message_lost = false;
    let mut pumped = match started {
        Started::Session(session) => {
            let Session {
                descriptor,
                process: reported,
                events,
                commands,
            } = session;
            let _ = inner
                .store
                .set_enforcement(&thread, incarnation, descriptor)
                .await;
            if let Some(reported) = reported {
                process.seen(&reported);
                let _ = inner
                    .store
                    .set_process(&thread, incarnation, Some(reported))
                    .await;
            }
            let mut first = None;
            match launch.message.take().filter(|_| !*stop.borrow()) {
                // The message the thread was started with is the first
                // command its session gets: the session takes nobody
                // else's until this one is handed over or given up. That
                // happens beside the pump, and is bounded, so a session
                // that takes no commands holds up neither its own events
                // nor a stop.
                Some(text) => {
                    let (commands, live) = (commands.clone(), live.clone());
                    let mut stop = stop.clone();
                    first = Some(tokio::spawn(async move {
                        let message = SessionCommand::SendUserMessage { text };
                        let handed = tokio::select! {
                            sent = tokio::time::timeout(COMMAND_PATIENCE, commands.send(message)) => {
                                if matches!(sent, Ok(Ok(()))) {
                                    First::Taken
                                } else {
                                    First::NotTaken
                                }
                            }
                            _ = stop.wait_for(|stop| *stop) => First::Stopped,
                        };
                        live.set_sender(Some(commands));
                        if handed != First::Taken {
                            live.stop();
                        }
                        handed
                    }));
                }
                None => {
                    live.set_sender(Some(commands.clone()));
                    if *stop.borrow() {
                        // Asked to stop while it was starting.
                        let _ = commands.try_send(SessionCommand::Shutdown);
                    }
                }
            }
            drop(commands);
            let pumped = inner.pump(&thread, incarnation, &live, events).await;
            if let Some(first) = first {
                // Still waiting when the session is over: given up (and
                // its hold on the command channel with it), which is a
                // message the session never got.
                first.abort();
                first_message_lost = !matches!(first.await, Ok(First::Taken | First::Stopped));
            }
            pumped
        }
        Started::Stopped => Pumped {
            reason: Some("stopped before the session started".into()),
            ..Pumped::default()
        },
        Started::Failed(error) => Pumped {
            error: Some(error),
            ..Pumped::default()
        },
    };
    live.mark_terminal();
    live.set_sender(None);
    live.turn.store(false, Ordering::Relaxed);
    if first_message_lost {
        if pumped.ended.is_none() {
            pumped
                .error
                .get_or_insert_with(|| "the session didn't take its first message".into());
        } else {
            // The session ended by itself first: its history is closed,
            // and can't say so.
            eprintln!("atriumd: {thread:?} ended before it took its first message");
        }
    }
    if !pumped.stale {
        let mut unfinished = false;
        let ending = match pumped.ended {
            Some(code) => Signal::Exited { code },
            // The adapter didn't end its session (it failed to start, its
            // stream stopped, it didn't stop in time), so nothing says its
            // process is gone: the daemon checks, kills what is left of
            // its group, and says so when it can't tell.
            None => {
                let cleanup = match process.identity() {
                    Some(identity) => {
                        tokio::task::spawn_blocking(move || supervise::kill_recorded(&identity))
                            .await
                            .unwrap_or(Cleanup::Unverified)
                    }
                    None => Cleanup::Verified,
                };
                // Before the closing events: the `SessionEnded` among them
                // settles the thread's state, and "couldn't tell" must not
                // be lost under it.
                if cleanup == Cleanup::Unverified {
                    let _ = inner
                        .store
                        .signal(&thread, Signal::Recovered { cleanup })
                        .await;
                }
                let closed = inner
                    .close_incarnation(
                        &thread,
                        incarnation,
                        pumped.error,
                        pumped.reason,
                        Some(&live),
                    )
                    .await;
                if let Err(error) = closed {
                    // Whatever comes first closes it: a resume of the
                    // thread, or the daemon's next start. Its process
                    // record stays until then.
                    unfinished = true;
                    eprintln!("atriumd: can't store the closing events of {thread:?}: {error}");
                }
                Signal::Exited { code: None }
            }
        };
        {
            let mut over = process.over.lock().await;
            *over = true;
            if !unfinished {
                let _ = inner.store.set_process(&thread, incarnation, None).await;
            }
        }
        if inner.store.signal(&thread, ending).await.is_ok() {
            inner.refresh_thread(&thread).await;
        }
    }
}

pub(crate) fn pending_start(thread: &ThreadSummary) -> bool {
    thread.location != Location::Home && thread.title.is_empty()
}

/// M1 recovery has closed every listed incarnation, including those without
/// events. Finish the rollback here. An accepted start has a title even if the
/// adapter hadn't sent its first event yet.
///
/// A full disk refuses the archive, and can be why there is something to take
/// back at all. It doesn't keep the daemon from starting: the thread stays
/// hidden ([`listed_at_start`]) and goes once there is space.
pub(crate) async fn recover_starts(inner: &Arc<Inner>) -> StoreResult<()> {
    for thread in inner.store.threads().await? {
        if pending_start(&thread) {
            match inner.store.archive(&thread.thread_id).await {
                Err(StoreError::ReadOnly { .. }) => {
                    inner.undo_later(&thread.thread_id, None, true);
                }
                archived => archived?,
            }
        }
    }
    Ok(())
}

/// The threads that the hub begins with: all but the starts that
/// [`recover_starts`] couldn't take back yet.
pub(crate) async fn listed_at_start(inner: &Inner) -> StoreResult<Vec<ThreadSummary>> {
    let mut threads = inner.store.threads().await?;
    threads.retain(|thread| !pending_start(thread));
    Ok(threads)
}

/// Stops every session and waits for them to end (the daemon is stopping).
pub(crate) async fn stop_all(inner: &Arc<Inner>) {
    let deadline = Instant::now() + STOP_PATIENCE + Duration::from_secs(2);
    loop {
        let quieter = inner.quieter.notified();
        tokio::pin!(quieter);
        quieter.as_mut().enable();
        let live: Vec<Arc<Live>> = inner.sessions().values().cloned().collect();
        if live.is_empty() {
            return;
        }
        for session in live {
            session.stop();
        }
        if tokio::time::timeout_at(deadline, quieter).await.is_err() {
            eprintln!("atriumd: sessions were still ending at exit");
            return;
        }
    }
}

/// `StartThread` in a worktree (§3.4). Answers as soon as the thread is
/// starting: for a new worktree, the session itself waits until that is ready
/// ([`place::resolve`]), and a creation that fails ends as the thread's error.
///
/// One decision covers a new worktree and the session. After admission
/// a failed title write leaves a failed record. Only the user removes it.
pub(crate) async fn start_in(
    inner: &Arc<Inner>,
    agent: AgentLaunch,
    message: Option<String>,
    location: LocationRequest,
) -> Result<serde_json::Value, Failure> {
    use crate::workspaces;
    // Its own task: a client that leaves must not stop between the new
    // worktree and its thread.
    commands::run_decided(inner, move |inner, decision| async move {
        let start = commands::prepare(&inner, agent, false)?;
        let (workspace_id, worktree_id, creation) = match location {
            LocationRequest::Home => return Err(workspaces::invalid("Not a worktree")),
            LocationRequest::Existing { worktree_id } => {
                workspaces::validate_id(&worktree_id.0, "wt_")?;
                (inner.usable(&worktree_id)?.workspace_id, worktree_id, None)
            }
            LocationRequest::NewWorktree {
                workspace_id,
                root_id,
                name,
                base,
            } => {
                let creation = crate::worktrees::plan(
                    &inner,
                    workspace_id.clone(),
                    root_id,
                    name,
                    base,
                    decision.until,
                )
                .await?;
                (workspace_id, creation.t.worktree_id.clone(), Some(creation))
            }
        };
        let location = Location::Worktree {
            workspace_id,
            worktree_id,
        };
        workspaces::available(&inner, decision.until)?;
        commands::start_thread(&inner, start, message, location, Some((decision, creation))).await
    })
    .await
}
