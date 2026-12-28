//! Who is told what: live subscribers of each thread, the connections that
//! follow the inbox, and the thread list they are shown.
//!
//! Everything here is behind one mutex and never waits. The thread list is a
//! copy of the store's summaries, refreshed by the daemon when something
//! that shows in a summary changed, so ranking the inbox never reads the
//! store.

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use atrium_core::attention;
use atrium_protocol::git::{GitOpId, GitOpState, GitOpSummary};
use atrium_protocol::limits::MAX_THREADS_LISTED_PER_WORKTREE;
use atrium_protocol::terminal::TerminalSummary;
use atrium_protocol::thread::Location;
use atrium_protocol::thread::{InboxItem, ThreadId, ThreadState, ThreadSummary};
use atrium_protocol::wire::{ServerMessage, StoredEvent};
use atrium_protocol::workspace::*;
use serde_json::{Value, json};

use crate::codec;
use crate::conn::{Coalesce, Conn, ConnId, GoLive, Pushed, SubId};

/// A transition the user should hear about.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Notification {
    pub thread_id: ThreadId,
    pub title: String,
    pub reason: NotifyReason,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NotifyReason {
    Approval,
    Question,
    Failed,
    /// M2 stage 1 (S12). Gated by the workspace's `notify_checks_failed`
    /// before it is posted (M2S1-07a, M2S1-08).
    ChecksFailed,
}

#[derive(Debug, Clone, Copy)]
struct NotifySwitches {
    approval: bool,
    question: bool,
    failed: bool,
}

impl Default for NotifySwitches {
    fn default() -> Self {
        Self {
            approval: true,
            question: true,
            failed: true,
        }
    }
}

impl NotifySwitches {
    fn enabled(self, reason: NotifyReason) -> bool {
        match reason {
            NotifyReason::Approval => self.approval,
            NotifyReason::Question => self.question,
            NotifyReason::Failed => self.failed,
            NotifyReason::ChecksFailed => true,
        }
    }

    fn set(&mut self, key: &str, enabled: bool) {
        match key {
            crate::commands::NOTIFY_APPROVAL_SETTING => self.approval = enabled,
            crate::commands::NOTIFY_QUESTION_SETTING => self.question = enabled,
            crate::commands::NOTIFY_FAILED_SETTING => self.failed = enabled,
            _ => {}
        }
    }
}

#[derive(Default)]
pub(crate) struct Hub {
    pub(crate) ws: WorkspaceFeed,
    /// Connections that asked for the inbox.
    inbox: HashMap<ConnId, Arc<Conn>>,
    /// Live subscriptions by thread.
    live: HashMap<ThreadId, Vec<(Arc<Conn>, SubId)>>,
    /// Every thread that isn't archived.
    threads: BTreeMap<ThreadId, ThreadSummary>,
    ranked: Vec<InboxItem>,
    /// The thread each connection says the user is looking at.
    focus: HashMap<ConnId, ThreadId>,
    storage_full_since: Option<u64>,
    notified: HashMap<ThreadId, u64>,
    notify: NotifySwitches,
    connections: HashMap<ConnId, Arc<Conn>>,
}

impl Hub {
    pub(crate) fn load(&mut self, threads: Vec<ThreadSummary>) {
        self.threads = threads
            .into_iter()
            .map(|summary| (summary.thread_id.clone(), summary))
            .collect();
        self.ranked = self.rank();
        for id in self.ws.trees.keys().cloned().collect::<Vec<_>>() {
            self.refresh_members(&id);
        }
    }

    pub(crate) fn load_notify_settings(&mut self, settings: &[(String, Value)]) {
        self.notify = NotifySwitches::default();
        for (key, value) in settings {
            if let Some(enabled) = value.as_bool() {
                self.notify.set(key, enabled);
            }
        }
    }

    pub(crate) fn set_notify_setting(&mut self, key: &str, enabled: bool) {
        self.notify.set(key, enabled);
    }

    fn rank(&self) -> Vec<InboxItem> {
        let threads: Vec<ThreadSummary> = self.threads.values().cloned().collect();
        attention::rank_inbox(&threads, self.storage_full_since)
    }

    pub(crate) fn add_conn(&mut self, conn: &Arc<Conn>) {
        self.connections.insert(conn.id, conn.clone());
    }

    /// Closes every connection once its answers are written (the daemon is
    /// stopping).
    pub(crate) fn finish_all(&mut self) {
        for conn in self.connections.values() {
            conn.finish();
        }
    }

    /// The connection is gone: nothing more is queued for it.
    pub(crate) fn remove_conn(&mut self, id: ConnId) {
        self.connections.remove(&id);
        self.inbox.remove(&id);
        self.ws.followers.remove(&id);
        self.focus.remove(&id);
        self.live.retain(|_, subs| {
            subs.retain(|(conn, _)| conn.id != id);
            !subs.is_empty()
        });
    }

    pub(crate) fn inbox(&self) -> &[InboxItem] {
        &self.ranked
    }

    pub(crate) fn thread(&self, thread: &ThreadId) -> Option<&ThreadSummary> {
        self.threads.get(thread)
    }

    /// Answers `SubscribeInbox` with everything, and sends the changes from
    /// now on. The answer is queued here, under the lock, so no update can
    /// come before it or be missed after it.
    pub(crate) fn subscribe_inbox(&mut self, conn: &Arc<Conn>, request_id: u64) {
        let mut threads: Vec<&ThreadSummary> = self.threads.values().collect();
        threads.sort_by_key(|summary| std::cmp::Reverse(summary.created_at_ms));
        conn.ok(
            request_id,
            json!({ "threads": threads, "inbox": self.ranked }),
        );
        self.inbox.insert(conn.id, conn.clone());
    }

    fn to_inbox(&self, message: &ServerMessage, key: Coalesce) {
        if self.inbox.is_empty() {
            return;
        }
        let Some(frame) = codec::encode(message) else {
            return;
        };
        for conn in self.inbox.values() {
            conn.control_frame(frame.clone(), key.clone());
        }
    }

    fn refresh_inbox(&mut self) {
        let ranked = self.rank();
        if ranked != self.ranked {
            self.ranked = ranked;
            self.to_inbox(
                &ServerMessage::InboxUpdated {
                    items: self.ranked.clone(),
                },
                Coalesce::Inbox,
            );
        }
    }

    /// A thread was created.
    pub(crate) fn thread_added(&mut self, summary: ThreadSummary) {
        self.threads
            .insert(summary.thread_id.clone(), summary.clone());
        if let Location::Worktree { worktree_id, .. } = &summary.location {
            self.refresh_members(worktree_id);
        }
        self.to_inbox(
            &ServerMessage::ThreadUpdated {
                summary: summary.clone(),
            },
            Coalesce::Thread(summary.thread_id),
        );
        self.refresh_inbox();
    }

    /// A listed thread's summary as the store has it now. Nothing happens
    /// for a thread that isn't listed (archived meanwhile) or didn't change.
    /// Returns the notification to post, if the change calls for one.
    pub(crate) fn thread_changed(
        &mut self,
        summary: ThreadSummary,
        now_ms: u64,
    ) -> Option<Notification> {
        let id = summary.thread_id.clone();
        let previous = self.threads.get(&id)?;
        if *previous == summary {
            return None;
        }
        let reason = match &summary.state {
            ThreadState::NeedsApproval => Some(NotifyReason::Approval),
            ThreadState::NeedsInput => Some(NotifyReason::Question),
            ThreadState::Failed { .. } => Some(NotifyReason::Failed),
            _ => None,
        };
        let focused = self.focus.values().any(|focused| *focused == id);
        let notify = reason
            .filter(|r| {
                self.notify.enabled(*r)
                    && attention::should_notify(
                        &previous.state,
                        &summary.state,
                        focused,
                        self.notified.get(&id).copied(),
                        now_ms,
                    )
            })
            .or_else(|| {
                crate::checks::should_notify(
                    &self.ws,
                    previous,
                    &summary,
                    focused,
                    self.notified.get(&id).copied(),
                    now_ms,
                )
                .then_some(NotifyReason::ChecksFailed)
            });
        self.threads.insert(id.clone(), summary.clone());
        self.to_inbox(
            &ServerMessage::ThreadUpdated {
                summary: summary.clone(),
            },
            Coalesce::Thread(id.clone()),
        );
        self.refresh_inbox();
        notify.map(|reason| {
            self.notified.insert(id.clone(), now_ms);
            Notification {
                thread_id: id,
                title: summary.title,
                reason,
            }
        })
    }

    /// A thread was archived: it leaves the list for everyone.
    pub(crate) fn thread_removed(&mut self, thread: &ThreadId) {
        let Some(removed) = self.threads.remove(thread) else {
            return;
        };
        if let Location::Worktree { worktree_id, .. } = removed.location {
            self.refresh_members(&worktree_id);
        }
        self.notified.remove(thread);
        self.focus.retain(|_, focused| focused != thread);
        self.to_inbox(
            &ServerMessage::ThreadRemoved {
                thread_id: thread.clone(),
            },
            Coalesce::Thread(thread.clone()),
        );
        self.refresh_inbox();
    }

    /// Since when the store is read-only, for the inbox's storage-full item.
    pub(crate) fn set_storage_full(&mut self, since_ms: Option<u64>) {
        if self.storage_full_since.is_some() == since_ms.is_some() {
            return;
        }
        self.storage_full_since = since_ms;
        self.refresh_inbox();
    }

    pub(crate) fn set_focus(&mut self, conn: ConnId, thread: Option<ThreadId>) {
        match thread {
            Some(thread) => {
                self.focus.insert(conn, thread);
            }
            None => {
                self.focus.remove(&conn);
            }
        }
    }

    /// A subscription has everything stored and is pushed to from now on.
    /// Called with the publish lock held, so no event falls between what it
    /// read from the store and what is pushed.
    fn register_live(&mut self, conn: &Arc<Conn>, sub: SubId, thread: &ThreadId) {
        let subs = self.live.entry(thread.clone()).or_default();
        // A connection has one subscription per thread: what it had before
        // is over, and would otherwise stay listed until the next event.
        subs.retain(|(other, _)| other.id != conn.id);
        subs.push((conn.clone(), sub));
    }

    pub(crate) fn go_live(&mut self, conn: &Arc<Conn>, sub: SubId, thread: &ThreadId) -> bool {
        if !conn.go_live(sub) {
            return false;
        }
        self.register_live(conn, sub, thread);
        true
    }

    /// Queues `ReplayDone` and registers `sub` as live atomically under the
    /// publish lock, returning `Err(done)` when the connection's event lane has
    /// no room for `done` right now.
    pub(crate) fn go_live_with_done(
        &mut self,
        conn: &Arc<Conn>,
        sub: SubId,
        thread: &ThreadId,
        done: codec::Frame,
    ) -> Result<bool, codec::Frame> {
        match conn.go_live_with_done(sub, done) {
            GoLive::Live => {
                self.register_live(conn, sub, thread);
                Ok(true)
            }
            GoLive::Gone => Ok(false),
            GoLive::Full(done) => Err(done),
        }
    }

    /// Sends newly stored events to the thread's live subscribers.
    pub(crate) fn publish(&mut self, thread: &ThreadId, events: &[StoredEvent]) {
        let Some(subs) = self.live.get_mut(thread) else {
            return;
        };
        for event in events {
            if subs.is_empty() {
                break;
            }
            // Encoded once, whatever the number of subscribers.
            let Some(frame) = encode_event(event) else {
                continue;
            };
            subs.retain(|(conn, sub)| conn.push_live(*sub, event.id, &frame) == Pushed::Queued);
        }
        if subs.is_empty() {
            self.live.remove(thread);
        }
    }
}

/// `ServerMessage::Event` for a stored event, without cloning it.
pub(crate) fn encode_event(event: &StoredEvent) -> Option<codec::Frame> {
    use atrium_protocol::wire::{FrameKind, MAX_FRAME_LEN};
    #[derive(serde::Serialize)]
    struct Event<'a> {
        r#type: &'static str,
        event: &'a StoredEvent,
    }
    let mut frame = vec![0, 0, 0, 0, FrameKind::Control as u8];
    serde_json::to_writer(
        &mut frame,
        &Event {
            r#type: "event",
            event,
        },
    )
    .ok()?;
    let len = frame.len() - 4;
    if len > MAX_FRAME_LEN as usize {
        return None;
    }
    frame[..4].copy_from_slice(&(len as u32).to_be_bytes());
    Some(frame.into())
}

/// The value of a `ListInbox` response.
pub(crate) fn inbox_value(items: &[InboxItem]) -> Value {
    serde_json::to_value(items).unwrap_or(Value::Null)
}

/// The socket snapshot and live stream share one cut under the hub lock.
/// Store writes are ordered by workspaces::Edit, never awaited here.
#[derive(Default)]
pub(crate) struct WorkspaceFeed {
    followers: HashMap<ConnId, Arc<Conn>>,
    pub(crate) spaces: BTreeMap<WorkspaceId, WorkspaceSummary>,
    pub(crate) trees: BTreeMap<WorktreeId, WorktreeSummary>,
    pub(crate) blocks: BTreeMap<BlockId, Block>,
    // SQLite loads in (created_ms, rowid) order. Preserve insertion
    // order within a timestamp, including across Running → Exited.
    terminals: Vec<TerminalSummary>,
    running: BTreeMap<GitOpId, GitOpSummary>,
    latest: BTreeMap<WorktreeId, GitOpSummary>,
    /// A worktree was posted or removed: for a session that waits for its
    /// worktree to be created.
    pub(crate) trees_changed: Arc<tokio::sync::Notify>,
}

impl Hub {
    pub(crate) fn members(&self, id: &WorktreeId) -> Vec<ThreadId> {
        let mut threads: Vec<_> = self
            .threads
            .values()
            .filter(|t| matches!(&t.location,Location::Worktree{worktree_id,..} if worktree_id==id))
            .collect();
        threads.sort_by_key(|t| std::cmp::Reverse(t.created_at_ms));
        threads.into_iter().map(|t| t.thread_id.clone()).collect()
    }

    fn refresh_members(&mut self, id: &WorktreeId) {
        let mut threads = self.members(id);
        threads.truncate(MAX_THREADS_LISTED_PER_WORKTREE);
        if let Some(mut worktree) = self.ws.trees.get(id).cloned()
            && worktree.threads != threads
        {
            worktree.threads = threads;
            self.ws.post(ServerMessage::WorktreeUpdated { worktree });
        }
    }
}

impl WorkspaceFeed {
    pub(crate) fn subscribe(&mut self, conn: &Arc<Conn>, request_id: u64) {
        use ServerMessage::*;
        conn.ok(request_id, json!({}));
        let send = |msg| conn.control(&msg, Coalesce::Keep);
        for workspace in self.spaces.values().cloned() {
            send(WorkspaceUpdated { workspace });
        }
        for worktree in self.trees.values().cloned() {
            send(WorktreeUpdated { worktree });
        }
        for terminal in self.terminals.iter().cloned() {
            send(TerminalUpdated { terminal });
        }
        for block in self.blocks.values().cloned() {
            send(BlockUpdated { block });
        }
        for op in self.running.values().chain(self.latest.values()).cloned() {
            send(GitOpUpdated { op });
        }
        send(WorkspacesSynced);
        self.followers.insert(conn.id, conn.clone());
    }

    /// Call only after persistence, with the workspace edit guard still held.
    pub(crate) fn post(&mut self, message: ServerMessage) {
        use ServerMessage::*;
        match &message {
            WorkspaceUpdated { workspace: w } => {
                self.spaces.insert(w.workspace_id.clone(), w.clone());
            }
            WorkspaceRemoved { workspace_id } => {
                self.spaces.remove(workspace_id);
            }
            WorktreeUpdated { worktree: t } => {
                self.trees.insert(t.worktree_id.clone(), t.clone());
                self.trees_changed.notify_waiters();
            }
            WorktreeRemoved { worktree_id } => {
                self.trees.remove(worktree_id);
                self.trees_changed.notify_waiters();
                self.terminals.retain(|t| &t.worktree_id != worktree_id);
                self.latest.remove(worktree_id);
                self.running.retain(|_, op| &op.worktree_id != worktree_id);
            }
            TerminalUpdated { terminal: t } => {
                if let Some(old) = self
                    .terminals
                    .iter_mut()
                    .find(|v| v.terminal_id == t.terminal_id)
                {
                    *old = t.clone();
                } else {
                    self.terminals.push(t.clone());
                }
                // Match the store's global exited-history bound. 07b can
                // also post recovered summaries through this same feed.
                let exited = || {
                    self.terminals.iter().enumerate().filter(|(_, t)| {
                        matches!(
                            t.state,
                            atrium_protocol::terminal::TerminalState::Exited { .. }
                        )
                    })
                };
                if exited().count() > atrium_protocol::limits::TERMINALS_EXITED_KEPT
                    && let Some((old, _)) = exited().min_by_key(|(_, t)| t.created_at_ms)
                {
                    self.terminals.remove(old);
                }
            }
            BlockUpdated { block: b } => {
                self.blocks.insert(b.block_id.clone(), b.clone());
            }
            BlockRemoved { block_id } => {
                self.blocks.remove(block_id);
            }
            GitOpUpdated { op } => {
                if matches!(op.state, GitOpState::Running) {
                    self.running.insert(op.op_id.clone(), op.clone());
                } else {
                    self.running.remove(&op.op_id);
                    if self
                        .latest
                        .get(&op.worktree_id)
                        .is_none_or(|old| old.started_at_ms <= op.started_at_ms)
                    {
                        self.latest.insert(op.worktree_id.clone(), op.clone());
                    }
                }
            }
            CheckRunUpdated { .. } => {}
            _ => unreachable!("not a workspace update"),
        }
        self.broadcast(&message);
    }

    /// A failed write can end an already answered operation without
    /// changing the durable snapshot.
    pub(crate) fn broadcast(&self, message: &ServerMessage) {
        if !self.followers.is_empty()
            && let Some(frame) = codec::encode(message)
        {
            for conn in self.followers.values() {
                conn.control_frame(frame.clone(), Coalesce::Keep);
            }
        }
    }
}

#[cfg(test)]
#[test]
fn exited_terminal_ties_use_insertion_order_even_after_updates() {
    use atrium_protocol::terminal::{TerminalEnd, TerminalId, TerminalState};
    use atrium_protocol::thread::Cleanup;
    let mut feed = WorkspaceFeed::default();
    let count = atrium_protocol::limits::TERMINALS_EXITED_KEPT;
    let terminal = |n: usize| TerminalSummary {
        terminal_id: TerminalId(format!("term_{n:016x}")),
        worktree_id: WorktreeId("wt_0000000000000001".into()),
        thread_id: None,
        state: TerminalState::Running,
        created_at_ms: 42,
    };
    for n in (0..=count).rev() {
        feed.post(ServerMessage::TerminalUpdated {
            terminal: terminal(n),
        });
    }
    for n in 0..=count {
        let mut terminal = terminal(n);
        terminal.state = TerminalState::Exited {
            code: Some(0),
            end: TerminalEnd::Closed,
            cleanup: Cleanup::Verified,
        };
        feed.post(ServerMessage::TerminalUpdated { terminal });
    }
    assert_eq!(feed.terminals.len(), count);
    let oldest = terminal(count).terminal_id;
    assert!(feed.terminals.iter().all(|t| t.terminal_id != oldest));
}
