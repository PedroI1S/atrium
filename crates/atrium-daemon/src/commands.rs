//! Every `DaemonCommand` (`atrium_protocol::wire`). The connection's
//! authority was checked before any of this runs.

use std::collections::VecDeque;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use atrium_agents::{
    ApprovalTicket, BoxFuture, GateDecision, PermissionPolicy, SessionConfig, ToolCheck, ToolGate,
};
use atrium_core::history::{self, Redactor};
use atrium_core::{
    ApprovalLedger, LedgerError, NewThread, RequestKey, Signal, StorageStatus, Store,
};
use atrium_host::lifecycle;
use atrium_protocol::agent::{Provider, SessionCommand};
use atrium_protocol::limits::{COMMAND_DEADLINE, REPLAY_PAGE_EVENTS};
use atrium_protocol::policy::{
    ListedRule, Preset, RememberScope, Rule, RuleDraft, RuleId, RuleOrigin, RuleScope,
};
use atrium_protocol::thread::{Location, ThreadId, ThreadSummary};
use atrium_protocol::wire::{
    AgentLaunch, DaemonCommand, ErrorCode, EventId, ExportFormat, ProviderProbe, StoredEvent,
};
use serde_json::{Map, Value, json};

use crate::conn::Conn;
use crate::hub::inbox_value;
use crate::sessions::{Agent, Launch};
use crate::{Failure, Inner, Phase, failure, fake, now_ms, store_failure};

/// A thread's title until its first user message or a rename.
pub(crate) const UNTITLED: &str = "New thread";

/// Titles are cut to this many characters.
const MAX_TITLE_CHARS: usize = 120;

const MAX_SETTING_KEY_BYTES: usize = 128;

/// The setting behind "keep agents running after quitting" (contract §10).
pub const KEEP_RUNNING_SETTING: &str = "keep_agents_running";

/// Notification switches (contract §8). On unless explicitly set to `false`.
pub const NOTIFY_APPROVAL_SETTING: &str = "notify_approval";
pub const NOTIFY_QUESTION_SETTING: &str = "notify_question";
pub const NOTIFY_FAILED_SETTING: &str = "notify_failed";

fn is_notify_setting(key: &str) -> bool {
    matches!(
        key,
        NOTIFY_APPROVAL_SETTING | NOTIFY_QUESTION_SETTING | NOTIFY_FAILED_SETTING
    )
}

/// How long one provider's probe may take.
const PROBE_PATIENCE: Duration = Duration::from_secs(15);

/// Commands that can take long: they run beside the connection's reader
/// instead of in it.
pub(crate) fn is_slow(command: &DaemonCommand) -> bool {
    matches!(
        command,
        DaemonCommand::ExportThread { .. }
            | DaemonCommand::ResumeThread { .. }
            | DaemonCommand::ProbeProviders { .. }
            | DaemonCommand::AddWorkspace { .. }
            | DaemonCommand::UpdateWorkspace { .. }
            | DaemonCommand::AddRoot { .. }
            | DaemonCommand::RemoveRoot { .. }
            | DaemonCommand::RemoveWorkspace { .. }
            | DaemonCommand::GetConfig { .. }
            | DaemonCommand::TrustConfig { .. }
            | DaemonCommand::AcknowledgeBlock { .. }
            | DaemonCommand::RefreshWorktree { .. }
            | DaemonCommand::CreateWorktree { .. }
            | DaemonCommand::RemoveWorktree { .. }
            | DaemonCommand::GetDiff { .. }
            | DaemonCommand::GetFileDiff { .. }
            | DaemonCommand::GetCommitInfo { .. }
            | DaemonCommand::PreparePush { .. }
            | DaemonCommand::PrepareMerge { .. }
            | DaemonCommand::SetWorktreeBase { .. }
            | DaemonCommand::RunChecks { .. }
            | DaemonCommand::ListCheckRuns { .. }
    ) || matches!(command, DaemonCommand::StartThread { location, .. } if !location.is_home())
}

fn value<T: serde::Serialize>(of: &T) -> Result<Value, Failure> {
    serde_json::to_value(of).map_err(|error| failure(ErrorCode::Internal, error.to_string()))
}

pub(crate) fn unknown_thread() -> Failure {
    failure(ErrorCode::UnknownThread, "unknown thread")
}

/// A title from a user message: its first line with text, spaces collapsed,
/// cut to `MAX_TITLE_CHARS`.
fn title_from(text: &str) -> Option<String> {
    let line = text.lines().map(str::trim).find(|line| !line.is_empty())?;
    let words: Vec<&str> = line.split_whitespace().collect();
    Some(words.join(" ").chars().take(MAX_TITLE_CHARS).collect())
}

/// Every ledger refusal is "expired" to the client (contract §5); only a
/// store that can't be reached is something else.
fn ledger_failure(error: LedgerError) -> Failure {
    match error {
        LedgerError::Store => failure(ErrorCode::Internal, "the store is unavailable"),
        other => failure(ErrorCode::Expired, other.to_string()),
    }
}

/// The scope of the rule an approval leaves behind: the one `remember`
/// names, if a thread where `thread` runs is offered it (m2-stage1 §3.4).
fn remembered_scope(remember: RememberScope, thread: &ThreadSummary) -> Result<RuleScope, Failure> {
    match (remember, &thread.location) {
        (RememberScope::Thread, _) => Ok(RuleScope::Thread {
            thread_id: thread.thread_id.clone(),
        }),
        (RememberScope::Global, _) => Ok(RuleScope::Global),
        (RememberScope::Home, Location::Home) => Ok(RuleScope::Home),
        (RememberScope::Workspace, Location::Worktree { workspace_id, .. }) => {
            Ok(RuleScope::Workspace {
                workspace_id: workspace_id.clone(),
            })
        }
        (RememberScope::Home, Location::Worktree { .. }) => Err(failure(
            ErrorCode::Invalid,
            "a workspace thread can't remember for Home",
        )),
        (RememberScope::Workspace, Location::Home) => Err(failure(
            ErrorCode::Invalid,
            "a Home thread has no workspace to remember for",
        )),
    }
}

/// The gate of a probe: nothing runs during one.
struct ProbeGate;

impl ToolGate for ProbeGate {
    fn check<'a>(&'a self, _: &'a ToolCheck) -> BoxFuture<'a, GateDecision> {
        Box::pin(async {
            GateDecision::Deny {
                reason: "probing".into(),
            }
        })
    }

    fn redeem<'a>(
        &'a self,
        _: &'a ApprovalTicket,
        _: &'a ToolCheck,
    ) -> BoxFuture<'a, GateDecision> {
        Box::pin(async {
            GateDecision::Deny {
                reason: "probing".into(),
            }
        })
    }

    fn question_ticket(&self, _: Option<u32>) -> BoxFuture<'_, Option<ApprovalTicket>> {
        Box::pin(async { None })
    }
}

pub(crate) fn permissions(preset: Preset) -> PermissionPolicy {
    match preset {
        Preset::Home => PermissionPolicy::ReadOnly,
        Preset::FullAccess => PermissionPolicy::FullAccess,
        Preset::Careful | Preset::Normal | Preset::Trusted => PermissionPolicy::Ask,
    }
}

impl Inner {
    /// A thread that is listed (exists and isn't archived).
    fn listed(&self, thread: &ThreadId) -> Result<ThreadSummary, Failure> {
        self.hub()
            .thread(thread)
            .cloned()
            .ok_or_else(unknown_thread)
    }

    /// Whether new work can start: not while stopping, not while storage is
    /// full.
    fn can_start_turns(&self) -> Result<(), Failure> {
        if self.phase() != Phase::Running {
            return Err(failure(ErrorCode::Invalid, "the daemon is stopping"));
        }
        if let StorageStatus::ReadOnly { free_bytes } = self.store.storage_status() {
            return Err(failure(
                ErrorCode::StorageReadOnly,
                format!("storage is full ({free_bytes} bytes free)"),
            ));
        }
        Ok(())
    }

    /// The thread's session, if it is the given incarnation's.
    fn session_of(
        &self,
        thread: &ThreadId,
        incarnation: Option<u32>,
    ) -> Result<Arc<crate::sessions::Live>, Failure> {
        self.sessions()
            .get(thread)
            .filter(|live| incarnation.is_none_or(|wanted| live.incarnation() == wanted))
            .cloned()
            .ok_or_else(|| failure(ErrorCode::NotRunning, "the thread has no running session"))
    }
}

/// Whether a command still acts. It is decided once, by whoever comes first:
/// the command right before the one thing that can't be taken back, or its
/// deadline. So `DeadlineExceeded` means that nothing was started, and that
/// nothing starts later.
pub(crate) struct Decision {
    pub(crate) until: std::time::Instant,
    made: Arc<OnceLock<Made>>,
}

enum Made {
    /// The deadline came first.
    Late,
    /// The command acts, and its answer is still to come.
    Acts,
    /// The command goes on by itself, and this is its answer.
    Accepted {
        answer: Value,
        // The first write failed before the answer (Some), or the deadline
        // sent the answer while the write was pending (None).
        failure: OnceLock<Option<Failure>>,
    },
}

impl Decision {
    #[cfg(test)]
    pub(crate) fn new(until: std::time::Instant) -> Self {
        let made = Arc::default();
        Self { until, made }
    }

    /// Ask it after the last wait. After `Ok` the client gets the command's
    /// own answer, even a moment late.
    pub(crate) fn act(&self, inner: &Inner) -> Result<(), Failure> {
        self.make(inner, Made::Acts)
    }

    /// Decide under Edit, immediately before the first durable intent.
    pub(crate) fn accept(&self, inner: &Inner, answer: Value) -> Result<(), Failure> {
        self.make(
            inner,
            Made::Accepted {
                answer,
                failure: OnceLock::new(),
            },
        )
    }

    /// Race a store error against the deadline response. Only a client
    /// already promised a running operation needs a separate outcome.
    pub(crate) fn needs_outcome(&self, error: &Failure) -> bool {
        matches!(self.made.get(), Some(Made::Accepted { failure, .. })
            if failure.get_or_init(|| Some(error.clone())).is_none())
    }

    fn make(&self, inner: &Inner, acts: Made) -> Result<(), Failure> {
        crate::workspaces::available(inner, self.until)?;
        match self.made.get_or_init(|| acts) {
            Made::Late => Err(crate::workspaces::deadline()),
            Made::Acts | Made::Accepted { .. } => Ok(()),
        }
    }
}

/// `workspaces::run_command` for a command that starts something.
pub(crate) async fn run_decided<F>(
    inner: &Arc<Inner>,
    run: impl FnOnce(Arc<Inner>, Decision) -> F + Send + 'static,
) -> Result<Value, Failure>
where
    F: Future<Output = Result<Value, Failure>> + Send + 'static,
{
    let made = Arc::new(OnceLock::new());
    let (done, result) = tokio::sync::oneshot::channel();
    let decision = made.clone();
    let answer = crate::workspaces::run_command(inner, move |inner, until| async move {
        let made = decision;
        let result = run(inner, Decision { until, made }).await;
        let _ = done.send(result.clone());
        result
    })
    .await;
    if !matches!(answer, Err((ErrorCode::DeadlineExceeded, _))) {
        return answer;
    }
    match made.get_or_init(|| Made::Late) {
        Made::Late => answer,
        Made::Acts => result.await.unwrap_or(answer),
        Made::Accepted { answer, failure } => match failure.get_or_init(|| None) {
            Some(error) => Err(error.clone()),
            None => Ok(answer.clone()),
        },
    }
}

pub(crate) async fn run(
    inner: &Arc<Inner>,
    conn: &Arc<Conn>,
    command: DaemonCommand,
) -> Result<Value, Failure> {
    match command {
        DaemonCommand::StartThread {
            agent,
            message,
            location,
        } => {
            if matches!(agent, AgentLaunch::Native { .. }) {
                crate::blocks::can_spawn(inner)?;
            }
            if location.is_home() {
                let start = prepare(inner, agent, true)?;
                start_thread(inner, start, message, Location::Home, None).await
            } else {
                crate::sessions::start_in(inner, agent, message, location).await
            }
        }
        DaemonCommand::ListThreads => value(&list_threads(inner).await?),
        DaemonCommand::ProbeProviders { preset } => {
            crate::blocks::can_spawn(inner)?;
            probe(inner, preset).await
        }
        DaemonCommand::RenameThread { thread_id, title } => {
            inner.listed(&thread_id)?;
            let title = title_from(&title)
                .ok_or_else(|| failure(ErrorCode::Invalid, "the title is empty"))?;
            inner
                .store
                .rename(&thread_id, &title)
                .await
                .map_err(store_failure)?;
            inner.refresh_thread(&thread_id).await;
            Ok(Value::Null)
        }
        DaemonCommand::GetThread { thread_id } => {
            let summary = inner
                .store
                .thread(&thread_id)
                .await
                .map_err(store_failure)?
                .filter(|thread| !crate::sessions::pending_start(thread))
                .ok_or_else(unknown_thread)?;
            value(&summary)
        }
        DaemonCommand::ThreadCommand { thread_id, command } => {
            thread_command(inner, &thread_id, command).await
        }
        DaemonCommand::ResolveApproval {
            thread_id,
            incarnation,
            request_id,
            decision,
            remember,
        } => {
            let remember = match remember {
                None => None,
                Some(scope) => {
                    let thread = inner
                        .store
                        .thread(&thread_id)
                        .await
                        .map_err(store_failure)?
                        .ok_or_else(|| ledger_failure(LedgerError::Unknown))?;
                    Some(remembered_scope(scope, &thread)?)
                }
            };
            let key = RequestKey {
                thread: thread_id.clone(),
                incarnation,
                request_id: request_id.clone(),
            };
            // The ledger first: only what it accepts reaches the session.
            // Both under the session's request lock, so neither happens
            // after an event that ends the request was stored.
            let live = inner.session_of(&thread_id, Some(incarnation));
            let _resolving = match &live {
                Ok(live) => Some(live.requests.lock().await),
                Err(_) => None,
            };
            let rule_id = inner
                .ledger
                .resolve(&key, &decision, remember)
                .await
                .map_err(ledger_failure)?;
            live.as_ref()
                .map_err(Clone::clone)?
                .send(SessionCommand::ResolveApproval {
                    request_id,
                    decision,
                })
                .await?;
            Ok(json!({ "rule_id": rule_id }))
        }
        DaemonCommand::AnswerQuestion {
            thread_id,
            incarnation,
            request_id,
            answers,
        } => {
            let key = RequestKey {
                thread: thread_id.clone(),
                incarnation,
                request_id: request_id.clone(),
            };
            let live = inner.session_of(&thread_id, Some(incarnation));
            let _resolving = match &live {
                Ok(live) => Some(live.requests.lock().await),
                Err(_) => None,
            };
            inner.ledger.answer(&key).await.map_err(ledger_failure)?;
            live.as_ref()
                .map_err(Clone::clone)?
                .send(SessionCommand::AnswerQuestion {
                    request_id,
                    answers,
                })
                .await?;
            Ok(Value::Null)
        }
        DaemonCommand::DeclineQuestion {
            thread_id,
            incarnation,
            request_id,
        } => {
            let key = RequestKey {
                thread: thread_id.clone(),
                incarnation,
                request_id: request_id.clone(),
            };
            let live = inner.session_of(&thread_id, Some(incarnation));
            let _resolving = match &live {
                Ok(live) => Some(live.requests.lock().await),
                Err(_) => None,
            };
            let requests = inner.store.requests();
            match requests.current_incarnation(&thread_id).await {
                Ok(Some(cur)) if incarnation == cur => {}
                Ok(Some(_)) => return Err(ledger_failure(LedgerError::StaleIncarnation)),
                Ok(None) => return Err(ledger_failure(LedgerError::Unknown)),
                Err(_) => return Err(ledger_failure(LedgerError::Store)),
            }
            // Questions have no binding; an approval must not be dismissed through this door.
            if requests
                .binding(&key)
                .await
                .map_err(|_| ledger_failure(LedgerError::Store))?
                .is_some()
            {
                return Err(ledger_failure(LedgerError::Unknown));
            }
            inner.ledger.withdraw(&key).await.map_err(ledger_failure)?;
            live.as_ref()
                .map_err(Clone::clone)?
                .send(SessionCommand::DeclineQuestion { request_id })
                .await?;
            Ok(Value::Null)
        }
        DaemonCommand::ResumeThread { thread_id } => resume_thread(inner, &thread_id).await,
        DaemonCommand::ArchiveThread { thread_id } => archive_thread(inner, &thread_id).await,
        DaemonCommand::MarkRead { thread_id } => {
            inner.listed(&thread_id)?;
            inner
                .store
                .mark_read(&thread_id)
                .await
                .map_err(store_failure)?;
            inner.refresh_thread(&thread_id).await;
            Ok(Value::Null)
        }
        DaemonCommand::SetFocus { thread_id } => {
            inner.hub().set_focus(conn.id, thread_id);
            Ok(Value::Null)
        }
        DaemonCommand::ListInbox => Ok(inbox_value(inner.hub().inbox())),
        DaemonCommand::ListRules => {
            let (_, rules) = inner.store.rules().await.map_err(store_failure)?;
            let listed: Vec<ListedRule> = rules
                .into_iter()
                .map(|rule| {
                    let invalid_reason = atrium_core::policy::validate_rule_matcher(
                        &rule.matcher,
                        rule.decision,
                        rule.path_scope.as_deref(),
                    )
                    .err();
                    ListedRule::from_rule(rule, invalid_reason)
                })
                .collect();
            value(&listed)
        }
        DaemonCommand::CreateRule { rule } => create_rule(inner, rule).await,
        DaemonCommand::DeleteRule { rule_id } => {
            inner
                .store
                .delete_rule(&rule_id)
                .await
                .map_err(store_failure)?;
            Ok(Value::Null)
        }
        DaemonCommand::ExportThread {
            thread_id,
            format,
            path,
        } => export(inner, thread_id, format, path).await,
        DaemonCommand::GetSettings => {
            let settings = inner.store.settings().await.map_err(store_failure)?;
            Ok(Value::Object(settings.into_iter().collect::<Map<_, _>>()))
        }
        DaemonCommand::SetSetting { key, value } => set_setting(inner, key, value).await,
        DaemonCommand::ShutdownDaemon { force } => {
            if !force {
                let turns = inner.running_turns();
                if turns > 0 {
                    return Err(failure(
                        ErrorCode::TurnsRunning,
                        format!("{turns} turns or git operations are running"),
                    ));
                }
            }
            // Accepted. The connection's reader stops the daemon once this
            // answer is queued (`server::handle`).
            Ok(Value::Null)
        }

        // ---- M2 stage 1 (contract m2-stage1.md §3.4): one owner per group.
        command @ (DaemonCommand::AddWorkspace { .. }
        | DaemonCommand::UpdateWorkspace { .. }
        | DaemonCommand::AddRoot { .. }
        | DaemonCommand::RemoveRoot { .. }
        | DaemonCommand::RemoveWorkspace { .. }
        | DaemonCommand::GetConfig { .. }
        | DaemonCommand::TrustConfig { .. }) => crate::workspaces::command(inner, command).await,
        command @ (DaemonCommand::RefreshWorktree { .. }
        | DaemonCommand::CreateWorktree { .. }
        | DaemonCommand::RemoveWorktree { .. }
        | DaemonCommand::SetWorktreeBase { .. }
        | DaemonCommand::GetDiff { .. }
        | DaemonCommand::GetFileDiff { .. }
        | DaemonCommand::GetCommitInfo { .. }) => crate::worktrees::command(inner, command).await,
        command @ (DaemonCommand::Commit { .. }
        | DaemonCommand::PreparePush { .. }
        | DaemonCommand::Push { .. }
        | DaemonCommand::CreatePullRequest { .. }
        | DaemonCommand::PrepareMerge { .. }
        | DaemonCommand::Merge { .. }
        | DaemonCommand::CancelGitOperation { .. }) => {
            crate::git_ops::command(inner, command).await
        }
        command @ (DaemonCommand::RunChecks { .. }
        | DaemonCommand::CancelCheckRun { .. }
        | DaemonCommand::ListCheckRuns { .. }) => crate::checks::command(inner, command).await,
        command @ DaemonCommand::AcknowledgeBlock { .. } => {
            crate::workspaces::command(inner, command).await
        }
        command @ (DaemonCommand::OpenCheckOutput { .. }
        | DaemonCommand::AttachTerminal { .. }
        | DaemonCommand::DetachStream { .. }) => {
            crate::streams::command(inner, conn, command).await
        }
        command @ (DaemonCommand::OpenTerminal { .. }
        | DaemonCommand::ResizeTerminal { .. }
        | DaemonCommand::CloseTerminal { .. }) => crate::terminals::command(inner, command).await,
    }
}

/// What a `StartThread` starts, checked before anything is created.
pub(crate) struct Start {
    agent: Agent,
    provider: Provider,
    model: Option<String>,
    effort: Option<String>,
    preset: Preset,
}

pub(crate) fn prepare(inner: &Inner, agent: AgentLaunch, home: bool) -> Result<Start, Failure> {
    inner.can_start_turns()?;
    let (agent, provider, model, effort, preset) = match agent {
        AgentLaunch::Native {
            preset: Preset::Home,
            ..
        } if !home => {
            // m2-stage1 S1.
            return Err(failure(
                ErrorCode::Invalid,
                "a workspace thread can't use the Home preset",
            ));
        }
        AgentLaunch::Native {
            provider,
            model,
            effort,
            preset,
        } => {
            let adapter = inner.adapters.get(&provider).cloned().ok_or_else(|| {
                failure(
                    ErrorCode::Invalid,
                    format!("no adapter for {provider:?} in this daemon"),
                )
            })?;
            (Agent::Native(adapter), provider, model, effort, preset)
        }
        AgentLaunch::Fake {
            tokens_per_second,
            chunk_chars,
            duration_ms,
            tool_call_every_ms,
            approval_at_ms,
            question_at_ms,
        } => (
            Agent::Fake(fake::Params {
                tokens_per_second,
                chunk_chars,
                duration_ms,
                tool_call_every_ms,
                approval_at_ms,
                question_at_ms,
            }),
            fake::PROVIDER,
            None,
            None,
            if home { Preset::Home } else { Preset::Normal },
        ),
    };
    Ok(Start {
        agent,
        provider,
        model,
        effort,
        preset,
    })
}

pub(crate) async fn start_thread(
    inner: &Arc<Inner>,
    start: Start,
    message: Option<String>,
    location: Location,
    workspace: Option<(Decision, Option<crate::worktrees::Creation>)>,
) -> Result<Value, Failure> {
    let (decision, creation) = workspace.map_or((None, None), |(d, c)| (Some(d), c));
    let Start {
        agent,
        provider,
        model,
        effort,
        preset,
    } = start;
    let message = message.filter(|text| !text.trim().is_empty());
    let home = location == Location::Home;
    let title = message
        .as_deref()
        .and_then(title_from)
        .unwrap_or_else(|| UNTITLED.to_owned());
    let (title, pending_title) = if home {
        (title, None)
    } else {
        // An empty title is impossible through either Start or Rename.
        // It identifies an unpublished start across restarts.
        (String::new(), Some(title))
    };
    let created = inner
        .store
        .create_thread(NewThread {
            provider,
            model: model.clone(),
            effort: effort.clone(),
            preset,
            location: location.clone(),
            title,
        })
        .await
        .map_err(store_failure)?;
    let thread = created.thread_id.clone();
    if home {
        inner.thread_added(created).await;
    }
    let launch = Launch {
        agent,
        provider,
        model,
        effort,
        preset,
        location,
        decision,
        pending_title,
        resume: None,
        message,
    };
    match inner.launch_in(&thread, launch, creation).await {
        Ok(summary) => value(&summary),
        Err(error) => {
            // Nothing ever ran in it: it doesn't stay in the list.
            if home && inner.store.archive(&thread).await.is_ok() {
                inner.thread_removed(&thread).await;
            }
            Err(error)
        }
    }
}

/// A workspace thread is stored before it can start, and isn't there for
/// anybody until it does (`Launch::pending_title`).
pub(crate) async fn list_threads(inner: &Inner) -> Result<Vec<ThreadSummary>, Failure> {
    let mut threads = inner.store.threads().await.map_err(store_failure)?;
    let hub = inner.hub();
    threads.retain(|thread| {
        thread.location == Location::Home
            || (!crate::sessions::pending_start(thread) && hub.thread(&thread.thread_id).is_some())
    });
    Ok(threads)
}

pub(crate) async fn archive_thread(
    inner: &Arc<Inner>,
    thread: &ThreadId,
) -> Result<Value, Failure> {
    inner.listed(thread)?;
    // Its session, if any, ends on its own time; the thread leaves the list
    // now.
    let stopped = inner.session_of(thread, None).ok();
    if let Some(live) = &stopped {
        let _ = inner.store.signal(thread, Signal::Stopped).await;
        live.stop();
    }
    inner.store.archive(thread).await.map_err(store_failure)?;
    inner.thread_removed(thread).await;
    // A resume that took its place meanwhile, before the thread left the
    // list. One that comes later sees that it did (`launch`).
    if let Ok(live) = inner.session_of(thread, None)
        && stopped.is_none_or(|stopped| !Arc::ptr_eq(&stopped, &live))
    {
        live.stop();
    }
    Ok(Value::Null)
}

pub(crate) async fn resume_thread(inner: &Arc<Inner>, thread: &ThreadId) -> Result<Value, Failure> {
    if inner.listed(thread)?.location == Location::Home {
        // The slow-command waiter can be dropped on disconnect. Home
        // already ran to completion in the reader, including its writes.
        let (inner, thread) = (inner.clone(), thread.clone());
        return tokio::spawn(async move { resume(&inner, &thread, None).await })
            .await
            .map_err(crate::workspaces::internal)?;
    }
    // S14: a workspace thread's command answers within its deadline, however
    // long the session before takes to end.
    let thread = thread.clone();
    run_decided(inner, move |inner, decision| async move {
        resume(&inner, &thread, Some(decision)).await
    })
    .await
}

async fn resume(
    inner: &Arc<Inner>,
    thread: &ThreadId,
    decision: Option<Decision>,
) -> Result<Value, Failure> {
    inner.listed(thread)?;
    inner.can_start_turns()?;
    let resume = inner
        .store
        .resume_id(thread)
        .await
        .map_err(store_failure)?
        .ok_or_else(|| failure(ErrorCode::Invalid, "the thread has no session to resume"))?;
    if resume.starts_with(fake::NATIVE_ID_PREFIX) {
        return Err(failure(
            ErrorCode::Invalid,
            "a synthetic thread can't be resumed",
        ));
    }
    let stored = inner
        .store
        .launch(thread)
        .await
        .map_err(store_failure)?
        .ok_or_else(|| {
            failure(
                ErrorCode::UnknownThread,
                format!("unknown thread {thread:?}"),
            )
        })?;
    let adapter = inner
        .adapters
        .get(&stored.provider)
        .cloned()
        .ok_or_else(|| {
            failure(
                ErrorCode::Invalid,
                format!("no adapter for {:?} in this daemon", stored.provider),
            )
        })?;
    // Wait for any already-ending session on this thread to complete its final
    // teardown before checking/closing open items or launching the next one.
    inner.wait_if_ending(thread, decision.as_ref()).await?;
    // The incarnation before is closed first. It is, unless storing its
    // closing events failed when its session ended: that is tried again
    // here, and the thread isn't resumed until it succeeds, or the open
    // items of that incarnation would never be closed. The store says which one
    // it is: a resume that failed may have begun one that the list doesn't
    // show.
    let current = inner
        .store
        .thread(thread)
        .await
        .map_err(store_failure)?
        .ok_or_else(unknown_thread)?
        .incarnation;
    if current > 0 && inner.session_of(thread, None).is_err() {
        inner
            .close_incarnation(
                thread,
                current,
                None,
                Some("closed before a resume".into()),
                None,
            )
            .await
            .map_err(store_failure)?;
    }
    let launch = Launch {
        agent: Agent::Native(adapter),
        provider: stored.provider,
        model: stored.model,
        effort: stored.effort,
        preset: stored.preset,
        location: stored.location,
        decision,
        pending_title: None,
        resume: Some(resume),
        message: None,
    };
    value(&inner.launch(thread, launch).await?)
}

async fn thread_command(
    inner: &Arc<Inner>,
    thread: &ThreadId,
    command: SessionCommand,
) -> Result<Value, Failure> {
    let summary = inner.listed(thread)?;
    match command {
        SessionCommand::SendUserMessage { text } => {
            if text.trim().is_empty() {
                return Err(failure(ErrorCode::Invalid, "the message is empty"));
            }
            inner.can_start_turns()?;
            let live = inner.session_of(thread, None)?;
            let title = (summary.title == UNTITLED)
                .then(|| title_from(&text))
                .flatten();
            live.send(SessionCommand::SendUserMessage { text }).await?;
            if let Some(title) = title
                && inner.store.rename(thread, &title).await.is_ok()
            {
                inner.refresh_thread(thread).await;
            }
        }
        SessionCommand::Interrupt => {
            inner
                .session_of(thread, None)?
                .send(SessionCommand::Interrupt)
                .await?;
        }
        SessionCommand::Shutdown => {
            let live = inner.session_of(thread, None)?;
            // The user asked, so the exit that follows is `Ended`. Mark
            // terminal before publishing `Ended` so an immediate resume waits
            // for teardown instead of racing with it.
            live.mark_terminal();
            if inner.store.signal(thread, Signal::Stopped).await.is_ok() {
                inner.refresh_thread(thread).await;
            }
            live.stop();
        }
        // These have their own commands, so the ledger sees them first.
        SessionCommand::ResolveApproval { .. }
        | SessionCommand::AnswerQuestion { .. }
        | SessionCommand::DeclineQuestion { .. } => {
            return Err(failure(
                ErrorCode::Invalid,
                "use ResolveApproval, AnswerQuestion, or DeclineQuestion",
            ));
        }
    }
    Ok(Value::Null)
}

async fn probe(inner: &Arc<Inner>, preset: Preset) -> Result<Value, Failure> {
    let mut probes = Vec::new();
    for adapter in inner.adapters.values() {
        let config = SessionConfig {
            cwd: inner.home.clone(),
            model: None,
            effort: None,
            permissions: permissions(preset),
            gate: Arc::new(ProbeGate),
            mcp_servers: Vec::new(),
            resume: None,
            env: Vec::new(),
            program: None,
            on_spawn: None,
        };
        let probed = tokio::time::timeout(PROBE_PATIENCE, adapter.probe(&config)).await;
        probes.push(match probed {
            Ok(enforcement) => ProviderProbe {
                provider: adapter.provider(),
                enforcement: Some(enforcement),
                error: None,
            },
            Err(_) => ProviderProbe {
                provider: adapter.provider(),
                enforcement: None,
                error: Some("the probe took too long".into()),
            },
        });
    }
    probes.sort_by_key(|probe| probe.provider as u8);
    value(&probes)
}

async fn create_rule(inner: &Arc<Inner>, draft: RuleDraft) -> Result<Value, Failure> {
    let _edit = if let RuleScope::Workspace { workspace_id } = &draft.scope {
        let until = std::time::Instant::now() + COMMAND_DEADLINE;
        let edit = inner.ws.edit_until(inner, until).await?;
        let workspaces = inner.ws.store.workspaces().await;
        if !workspaces
            .map_err(store_failure)?
            .iter()
            .any(|known| known.workspace_id == *workspace_id)
        {
            return Err(failure(
                ErrorCode::Invalid,
                "the rule's workspace doesn't exist",
            ));
        }
        Some(edit)
    } else {
        None
    };
    if let RuleScope::Thread { thread_id } = &draft.scope
        && thread_id.0.is_empty()
    {
        return Err(failure(
            ErrorCode::Invalid,
            "the rule's thread scope is empty",
        ));
    }
    if let Err(reason) = atrium_core::policy::validate_rule_matcher(
        &draft.matcher,
        draft.decision,
        draft.path_scope.as_deref(),
    ) {
        return Err(failure(ErrorCode::Invalid, reason));
    }
    let now = now_ms();
    let rule = Rule {
        id: RuleId(format!(
            "rule_s{now:x}_{}",
            inner.rule_ids.fetch_add(1, Ordering::Relaxed)
        )),
        scope: draft.scope,
        tool_kind: draft.tool_kind,
        tool_name: draft.tool_name,
        matcher: draft.matcher,
        path_scope: draft.path_scope,
        decision: draft.decision,
        origin: RuleOrigin::Settings,
        created_at_ms: now,
    };
    let rule = inner.store.create_rule(rule).await.map_err(store_failure)?;
    value(&rule)
}

async fn set_setting(inner: &Arc<Inner>, key: String, new: Value) -> Result<Value, Failure> {
    if key.is_empty() || key.len() > MAX_SETTING_KEY_BYTES {
        return Err(failure(ErrorCode::Invalid, "invalid setting key"));
    }
    if key == KEEP_RUNNING_SETTING {
        let Value::Bool(keep) = new else {
            return Err(failure(
                ErrorCode::Invalid,
                format!("{KEEP_RUNNING_SETTING} is true or false"),
            ));
        };
        if inner.options.manage_service {
            // One change at a time, so the setting and the service can't
            // end up saying different things.
            let _changing = inner.service.lock().await;
            // The setting first, then the service, so a store that refuses
            // leaves the service as it was. If the service can't be
            // changed, the setting goes back to what it was.
            let before = inner
                .store
                .settings()
                .await
                .map_err(store_failure)?
                .into_iter()
                .find(|(name, _)| name == KEEP_RUNNING_SETTING)
                .map_or(Value::Bool(false), |(_, value)| value);
            inner
                .store
                .set_setting(&key, Value::Bool(keep))
                .await
                .map_err(store_failure)?;
            // Only Atrium's own service file is written or removed; the
            // change takes effect at the next login.
            let changed = tokio::task::spawn_blocking(move || {
                if keep {
                    lifecycle::install_keep_running(&std::env::current_exe()?)
                } else {
                    lifecycle::remove_keep_running()
                }
            })
            .await
            .unwrap_or_else(|error| Err(io::Error::other(error)));
            if let Err(error) = changed {
                let restored = inner.store.set_setting(&key, before).await;
                return Err(failure(
                    ErrorCode::Internal,
                    match restored {
                        Ok(()) => format!("the login service couldn't be changed: {error}"),
                        Err(store) => format!(
                            "the login service couldn't be changed ({error}), and the setting \
                             couldn't be put back ({store})"
                        ),
                    },
                ));
            }
            return Ok(Value::Null);
        }
    }
    if is_notify_setting(&key) {
        let Value::Bool(enabled) = new else {
            return Err(failure(
                ErrorCode::Invalid,
                format!("{key} is true or false"),
            ));
        };
        inner
            .store
            .set_setting(&key, Value::Bool(enabled))
            .await
            .map_err(store_failure)?;
        inner.hub().set_notify_setting(&key, enabled);
        return Ok(Value::Null);
    }
    inner
        .store
        .set_setting(&key, new)
        .await
        .map_err(store_failure)?;
    Ok(Value::Null)
}

/// Makes the login service say what the stored setting says. At start: a
/// daemon that died between storing the setting and changing the service
/// left them apart.
pub(crate) async fn reconcile_service(inner: &Arc<Inner>) {
    if !inner.options.manage_service {
        return;
    }
    let _changing = inner.service.lock().await;
    let Ok(settings) = inner.store.settings().await else {
        return;
    };
    let Some((_, Value::Bool(keep))) = settings
        .into_iter()
        .find(|(name, _)| name == KEEP_RUNNING_SETTING)
    else {
        // Never set: nothing was ever installed by this setting.
        return;
    };
    let changed = tokio::task::spawn_blocking(move || {
        if keep {
            lifecycle::install_keep_running(&std::env::current_exe()?)
        } else {
            lifecycle::remove_keep_running()
        }
    })
    .await
    .unwrap_or_else(|error| Err(io::Error::other(error)));
    if let Err(error) = changed {
        eprintln!("atriumd: the login service doesn't match its setting: {error}");
    }
}

/// A thread's events from its first one, a page at a time, for the export's
/// synchronous iterator. Runs on a blocking thread.
struct Pages {
    store: Arc<dyn Store>,
    runtime: tokio::runtime::Handle,
    thread: ThreadId,
    cursor: Option<EventId>,
    page: VecDeque<StoredEvent>,
    finished: bool,
    failed: Option<Failure>,
}

impl Iterator for Pages {
    type Item = StoredEvent;

    fn next(&mut self) -> Option<StoredEvent> {
        if self.page.is_empty() && !self.finished {
            let read = self.runtime.block_on(self.store.events_after(
                &self.thread,
                self.cursor,
                REPLAY_PAGE_EVENTS,
            ));
            match read {
                Ok(page) => {
                    self.finished = page.len() < REPLAY_PAGE_EVENTS;
                    self.page = page.into();
                }
                Err(error) => {
                    self.finished = true;
                    self.failed = Some(store_failure(error));
                }
            }
        }
        let event = self.page.pop_front()?;
        self.cursor = Some(event.id);
        Some(event)
    }
}

fn export_error(error: &io::Error) -> Failure {
    let code = match error.kind() {
        io::ErrorKind::AlreadyExists
        | io::ErrorKind::PermissionDenied
        | io::ErrorKind::InvalidInput
        | io::ErrorKind::NotFound
        | io::ErrorKind::NotADirectory => ErrorCode::Invalid,
        _ => ErrorCode::Internal,
    };
    let message = match error.kind() {
        io::ErrorKind::AlreadyExists => "something already exists at the export path".to_owned(),
        io::ErrorKind::PermissionDenied => {
            "the export folder can't be written to, or belongs to another user".to_owned()
        }
        io::ErrorKind::NotFound | io::ErrorKind::NotADirectory => {
            "the export folder doesn't exist".to_owned()
        }
        _ => format!("the export file couldn't be written: {error}"),
    };
    failure(code, message)
}

fn write_export(
    mut pages: Pages,
    format: ExportFormat,
    path: &Path,
    home: &str,
) -> Result<history::ExportReport, Failure> {
    let file = history::create_export_file(path).map_err(|error| export_error(&error))?;
    let redactor = Redactor::new(home, &[]);
    let mut out = io::BufWriter::new(file);
    let written = history::export_thread_report(&mut pages, format, &redactor, &mut out)
        .map_err(|error| match error {
            history::HistoryError::Io(error) => export_error(&error),
            integrity => failure(ErrorCode::Internal, integrity.to_string()),
        })
        .and_then(|report| match pages.failed.take() {
            Some(failed) => Err(failed),
            None => Ok(report),
        })
        .and_then(|report| {
            out.flush()
                .map(|()| report)
                .map_err(|error| export_error(&error))
        });
    if written.is_err() {
        // What was written before the failure is in the file: it goes.
        drop(out);
        let _ = std::fs::remove_file(path);
    }
    written
}

async fn export(
    inner: &Arc<Inner>,
    thread: ThreadId,
    format: ExportFormat,
    path: String,
) -> Result<Value, Failure> {
    let path = PathBuf::from(path);
    if !path.is_absolute() {
        return Err(failure(
            ErrorCode::Invalid,
            "the export path isn't absolute",
        ));
    }
    inner
        .store
        .thread(&thread)
        .await
        .map_err(store_failure)?
        .ok_or_else(unknown_thread)?;
    let pages = Pages {
        store: inner.store.clone(),
        runtime: tokio::runtime::Handle::current(),
        thread,
        cursor: None,
        page: VecDeque::new(),
        finished: false,
        failed: None,
    };
    let home = inner.home.to_string_lossy().into_owned();
    let report = tokio::task::spawn_blocking(move || write_export(pages, format, &path, &home))
        .await
        .map_err(|error| failure(ErrorCode::Internal, error.to_string()))??;
    Ok(json!({ "bytes": report.bytes, "damaged": report.damaged }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use atrium_protocol::thread::ThreadState;
    use atrium_protocol::workspace::{WorkspaceId, WorktreeId};

    /// m2-stage1 §3.4: each kind of thread is offered its own scopes.
    #[test]
    fn a_remembered_scope_fits_where_the_thread_runs() {
        let ws = WorkspaceId("ws_1".into());
        let mut thread = ThreadSummary {
            thread_id: ThreadId("t1".into()),
            title: "t".into(),
            provider: Provider::Claude,
            model: None,
            location: Location::Home,
            state: ThreadState::Idle,
            enforcement: None,
            incarnation: 1,
            native_session_id: None,
            last_event: None,
            unread: false,
            pending_approvals: 0,
            pending_questions: 0,
            attention_since_ms: None,
            attention_detail: None,
            checks_failed: None,
            created_at_ms: 1,
            updated_at_ms: 1,
        };
        let own = RuleScope::Thread {
            thread_id: thread.thread_id.clone(),
        };
        let get = |scope, thread: &ThreadSummary| {
            remembered_scope(scope, thread).map_err(|(code, _)| code)
        };
        assert_eq!(get(RememberScope::Thread, &thread), Ok(own.clone()));
        assert_eq!(get(RememberScope::Global, &thread), Ok(RuleScope::Global));
        assert_eq!(get(RememberScope::Home, &thread), Ok(RuleScope::Home));
        assert_eq!(
            get(RememberScope::Workspace, &thread),
            Err(ErrorCode::Invalid)
        );

        thread.location = Location::Worktree {
            workspace_id: ws.clone(),
            worktree_id: WorktreeId("wt_1".into()),
        };
        assert_eq!(get(RememberScope::Thread, &thread), Ok(own));
        assert_eq!(get(RememberScope::Global, &thread), Ok(RuleScope::Global));
        assert_eq!(get(RememberScope::Home, &thread), Err(ErrorCode::Invalid));
        assert_eq!(
            get(RememberScope::Workspace, &thread),
            Ok(RuleScope::Workspace { workspace_id: ws })
        );
    }

    /// An export that was started is finished before the process ends, though
    /// its connection is gone: dropping the runtime waits for it.
    #[test]
    fn shutdown_drains_export() {
        let temp = tempfile::tempdir_in("/tmp").unwrap();
        let path = temp.path().join("thread.jsonl");
        let shown = path.display().to_string();
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .unwrap();
        let isolated = crate::checks::tests::isolated("commands::tests::shutdown_drains_export");
        if !runtime.block_on(isolated) {
            return;
        }
        let held = runtime.block_on(async move {
            let bench = crate::checks::tests::Bench::new("").await;
            let inner = bench.inner().clone();
            let new = NewThread {
                provider: Provider::Claude,
                model: None,
                effort: None,
                preset: Preset::Home,
                location: Location::Home,
                title: "kept".into(),
            };
            let thread = inner.store.create_thread(new).await.unwrap().thread_id;
            let incarnation = inner.store.begin_incarnation(&thread).await.unwrap();
            let ended = atrium_protocol::agent::AgentEventEnvelope {
                incarnation,
                seq: 0,
                at_ms: 1,
                event: atrium_protocol::agent::AgentEvent::SessionEnded {
                    exit_code: Some(0),
                    reason: Some("the last line".into()),
                },
            };
            let stored = inner.store.append(&thread, incarnation, vec![ended]);
            stored.await.unwrap();
            // The store has read: a runtime that ends starts no other read,
            // and a longer export then takes its file back, as it always did.
            let held = bench.gates.after("events_after");
            let exported =
                tokio::spawn(
                    async move { export(&inner, thread, ExportFormat::Jsonl, shown).await },
                );
            held.reached().await;
            bench.daemon.stop(true);
            // What the end of its connection does to it.
            exported.abort();
            assert!(exported.await.unwrap_err().is_cancelled());
            bench.daemon.stopped().await;
            held
        });
        // As at the end of `main`. If it doesn't wait, it ends before the
        // export may go on.
        let (ended, end) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            drop(runtime);
            ended.send(()).unwrap();
        });
        let early = end.recv_timeout(Duration::from_millis(200));
        drop(held);
        assert!(early.is_err(), "the export was still under way");
        end.recv_timeout(PROBE_PATIENCE).unwrap();
        let written = std::fs::read_to_string(&path).unwrap();
        assert!(written.contains("the last line"), "{written}");
    }

    #[test]
    fn a_title_is_the_first_line_with_text() {
        assert_eq!(
            title_from("  \n\n  fix   the\tbuild \nmore"),
            Some("fix the build".into())
        );
        assert_eq!(title_from(" \n \t"), None);
        let long = "é".repeat(500);
        assert_eq!(
            title_from(&long).map(|title| title.chars().count()),
            Some(MAX_TITLE_CHARS)
        );
    }

    #[test]
    fn ledger_refusals_are_expired() {
        for refusal in [
            LedgerError::Unknown,
            LedgerError::AlreadyResolved,
            LedgerError::Expired,
            LedgerError::StaleIncarnation,
        ] {
            assert_eq!(ledger_failure(refusal).0, ErrorCode::Expired);
        }
        assert_eq!(ledger_failure(LedgerError::Store).0, ErrorCode::Internal);
    }
}
