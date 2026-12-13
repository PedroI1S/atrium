//! The synthetic agent behind `AgentLaunch::Fake`: a session with no
//! provider process, for transport, rendering and performance tests.
//!
//! It runs one turn when it starts and one for each `SendUserMessage`
//! after. A turn streams an assistant message of `chunk_chars`-character
//! deltas at `tokens_per_second` (1 token ≈ 4 characters) for `duration_ms`,
//! with a tool call every `tool_call_every_ms` (0: none). `Interrupt` ends
//! the turn early, `Shutdown` the session; both close what is open, in the
//! contract's order.

use std::collections::VecDeque;
use std::sync::Arc;
use std::time::Duration;

use atrium_agents::{
    ApprovalTicket, COMMAND_BUFFER, EVENT_BUFFER, GateDecision, MAX_QUEUED_MESSAGES, Session,
    ToolCheck, ToolGate,
};
use atrium_protocol::agent::{
    AgentEvent, AgentEventEnvelope, ApprovalDecision, MessageBody, MessageKind, Provider, Question,
    QuestionOption, RequestOutcome, SessionCommand, ToolKind, ToolStatus, TurnOutcome, Usage,
};
use atrium_protocol::limits::MAX_INLINE_MESSAGE_BYTES;
use atrium_protocol::policy::{EnforcementDescriptor, ToolSubject};
use serde_json::json;
use sha2::{Digest, Sha256};
use tokio::sync::mpsc;
use tokio::time::Instant;

use crate::now_ms;

/// Native session ids of synthetic sessions start with this; they can't be
/// resumed. It is also how the export (`atrium_core::history`'s
/// `SYNTHETIC_NATIVE_ID_PREFIX`) and the app (`ThreadCard.tsx`) tell a
/// synthetic thread from one of its listed provider: keep the three equal.
pub(crate) const NATIVE_ID_PREFIX: &str = "atrium-fake:";

/// The provider a synthetic thread is listed under (a thread needs one, and
/// `Provider` is wire). Exports and the app name the agent "Synthetic agent
/// (test)" from [`NATIVE_ID_PREFIX`] instead (gate review O2.3).
pub(crate) const PROVIDER: Provider = Provider::Claude;

#[derive(Debug, Clone, Copy)]
pub(crate) struct Params {
    pub(crate) tokens_per_second: u32,
    pub(crate) chunk_chars: u32,
    pub(crate) duration_ms: u64,
    pub(crate) tool_call_every_ms: u64,
    pub(crate) approval_at_ms: Option<u64>,
    pub(crate) question_at_ms: Option<u64>,
}

/// Nothing is intercepted because nothing runs: reported as it is, Partial.
fn descriptor() -> EnforcementDescriptor {
    EnforcementDescriptor::evaluate(PROVIDER, None, false, Vec::new(), Vec::new(), Vec::new())
}

pub(crate) fn start(params: Params, message: Option<String>, gate: Arc<dyn ToolGate>) -> Session {
    let (events, receiver) = mpsc::channel(EVENT_BUFFER);
    let (commands, inbox) = mpsc::channel(COMMAND_BUFFER);
    let agent = Agent {
        params,
        gate,
        events,
        commands: inbox,
        seq: 0,
        queue: VecDeque::from([message.unwrap_or_else(|| "Synthetic turn".into())]),
        interrupted: false,
        stopping: false,
        rejected: 0,
    };
    tokio::spawn(agent.run());
    Session {
        descriptor: descriptor(),
        process: None,
        events: receiver,
        commands,
    }
}

/// The receiver is gone: nobody is left to tell.
struct Gone;

struct Agent {
    params: Params,
    gate: Arc<dyn ToolGate>,
    events: mpsc::Sender<AgentEventEnvelope>,
    commands: mpsc::Receiver<SessionCommand>,
    seq: u64,
    /// User messages waiting for their turn.
    queue: VecDeque<String>,
    interrupted: bool,
    stopping: bool,
    /// User messages that found the queue full and are yet to be reported.
    rejected: u32,
}

fn hex(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        out.push(char::from(DIGITS[usize::from(byte >> 4)]));
        out.push(char::from(DIGITS[usize::from(byte & 0xf)]));
    }
    out
}

/// The text cut to at most `max` bytes, on a character boundary.
fn cut(text: &str, max: usize) -> &str {
    let mut end = text.len().min(max);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}

impl Agent {
    fn on_command(&mut self, command: Option<SessionCommand>) {
        match command {
            Some(SessionCommand::SendUserMessage { text }) => {
                if self.queue.len() < MAX_QUEUED_MESSAGES {
                    self.queue.push_back(text);
                } else {
                    // Said in the events, since the command was taken.
                    self.rejected += 1;
                }
            }
            Some(SessionCommand::Interrupt) => self.interrupted = true,
            // Both halves of the session were dropped, or it was told to end.
            Some(SessionCommand::Shutdown) | None => self.stopping = true,
            // It asks for nothing, so there is nothing to resolve or answer.
            Some(
                SessionCommand::ResolveApproval { .. }
                | SessionCommand::AnswerQuestion { .. }
                | SessionCommand::DeclineQuestion { .. },
            ) => {}
        }
    }

    /// Sends one event. A full event channel never stops commands from
    /// being taken: an interrupt or a shutdown gets through while this waits.
    async fn emit(&mut self, event: AgentEvent) -> Result<(), Gone> {
        let envelope = AgentEventEnvelope {
            incarnation: 0,
            seq: self.seq,
            at_ms: now_ms(),
            event,
        };
        self.seq += 1;
        loop {
            let command = tokio::select! {
                permit = self.events.reserve() => {
                    permit.map_err(|_| Gone)?.send(envelope);
                    return Ok(());
                }
                command = self.commands.recv(), if !self.stopping => command,
            };
            self.on_command(command);
        }
    }

    /// Reports the user messages that were not queued (`atrium-agents`:
    /// more than `MAX_QUEUED_MESSAGES` are rejected with a non-fatal
    /// error).
    async fn report_rejected(&mut self) -> Result<(), Gone> {
        while self.rejected > 0 {
            self.rejected -= 1;
            self.emit(AgentEvent::Error {
                message: "too many messages are waiting; this one was not queued".into(),
                fatal: false,
                details: Vec::new(),
            })
            .await?;
        }
        Ok(())
    }

    async fn run(mut self) {
        let _ = self.session().await;
    }

    async fn session(&mut self) -> Result<(), Gone> {
        self.emit(AgentEvent::SessionStarted {
            provider: PROVIDER,
            native_session_id: format!("{NATIVE_ID_PREFIX}{:x}", now_ms()),
            model: None,
            tools: vec!["Bash".into()],
            enforcement: descriptor(),
        })
        .await?;
        let mut turn = 0;
        while !self.stopping {
            match self.queue.pop_front() {
                Some(text) => {
                    turn += 1;
                    self.turn(turn, &text).await?;
                }
                None => {
                    let command = self.commands.recv().await;
                    self.on_command(command);
                }
            }
            self.report_rejected().await?;
        }
        self.emit(AgentEvent::SessionEnded {
            exit_code: Some(0),
            reason: None,
        })
        .await
    }

    /// The turn's user message, whole: inline when it is short, otherwise
    /// as deltas of at most `MAX_INLINE_MESSAGE_BYTES` and a completion
    /// that describes them (contract §6.1).
    async fn user_message(&mut self, turn: u32, text: &str) -> Result<(), Gone> {
        let message_id = format!("u{turn}");
        if text.len() <= MAX_INLINE_MESSAGE_BYTES {
            return self
                .emit(AgentEvent::MessageCompleted {
                    message_id,
                    kind: MessageKind::User,
                    body: MessageBody::Inline {
                        text: text.to_owned(),
                    },
                    elapsed_ms: None,
                })
                .await;
        }
        let (mut rest, mut deltas) = (text, 0);
        while !rest.is_empty() {
            let part = cut(rest, MAX_INLINE_MESSAGE_BYTES);
            rest = &rest[part.len()..];
            deltas += 1;
            self.emit(AgentEvent::MessageDelta {
                message_id: message_id.clone(),
                kind: MessageKind::User,
                text: part.to_owned(),
            })
            .await?;
        }
        self.emit(AgentEvent::MessageCompleted {
            message_id,
            kind: MessageKind::User,
            body: MessageBody::Streamed {
                chars: text.chars().count() as u64,
                deltas,
                sha256: hex(&Sha256::digest(text.as_bytes())),
            },
            elapsed_ms: None,
        })
        .await
    }

    async fn turn(&mut self, turn: u32, text: &str) -> Result<(), Gone> {
        self.interrupted = false;
        self.emit(AgentEvent::TurnStarted { turn }).await?;
        self.user_message(turn, text).await?;

        let Params {
            tokens_per_second,
            chunk_chars,
            duration_ms,
            tool_call_every_ms,
            approval_at_ms,
            question_at_ms,
        } = self.params;
        let chunk: String = "synthetic tokens "
            .chars()
            .cycle()
            .take(chunk_chars.clamp(1, 64 * 1024) as usize)
            .collect();
        let chunk_len = chunk.len() as u64;
        let message_id = format!("a{turn}");
        let (mut hash, mut chars, mut deltas, mut tools) = (Sha256::new(), 0u64, 0u64, 0u64);
        let started = Instant::now();
        let mut paused = Duration::ZERO;
        let mut approval_done = approval_at_ms.is_none();
        let mut question_done = question_at_ms.is_none();
        let mut tick = tokio::time::interval(Duration::from_millis(5));
        loop {
            let elapsed =
                ((started.elapsed().saturating_sub(paused)).as_millis() as u64).min(duration_ms);
            let due = elapsed.saturating_mul(u64::from(tokens_per_second) * 4) / 1000;
            while chars + chunk_len <= due && !self.interrupted && !self.stopping {
                self.emit(AgentEvent::MessageDelta {
                    message_id: message_id.clone(),
                    kind: MessageKind::Assistant,
                    text: chunk.clone(),
                })
                .await?;
                hash.update(chunk.as_bytes());
                chars += chunk_len;
                deltas += 1;
            }
            while tool_call_every_ms > 0
                && (tools + 1) * tool_call_every_ms <= elapsed
                && !self.interrupted
                && !self.stopping
            {
                tools += 1;
                let call_id = format!("c{turn}-{tools}");
                self.emit(AgentEvent::ToolCallStarted {
                    call_id: call_id.clone(),
                    name: "Bash".into(),
                    kind: ToolKind::Execute,
                    title: Some("echo synthetic".into()),
                    input: json!({ "command": "echo synthetic" }),
                })
                .await?;
                self.emit(AgentEvent::ToolCallFinished {
                    call_id,
                    status: ToolStatus::Succeeded,
                    output: Some("synthetic\n".into()),
                    error: None,
                    truncated_bytes: 0,
                })
                .await?;
            }
            if !approval_done
                && !self.interrupted
                && !self.stopping
                && approval_at_ms.is_some_and(|at| elapsed >= at)
            {
                approval_done = true;
                tools += 1;
                let wait_started = Instant::now();
                self.run_approval(turn, tools).await?;
                paused += wait_started.elapsed();
                continue;
            }
            if !question_done
                && !self.interrupted
                && !self.stopping
                && question_at_ms.is_some_and(|at| elapsed >= at)
            {
                question_done = true;
                let wait_started = Instant::now();
                self.run_question(turn).await?;
                paused += wait_started.elapsed();
                continue;
            }
            if elapsed >= duration_ms || self.interrupted || self.stopping {
                break;
            }
            tokio::select! {
                _ = tick.tick() => {}
                command = self.commands.recv() => self.on_command(command),
            }
            self.report_rejected().await?;
        }
        if deltas > 0 {
            self.emit(AgentEvent::MessageCompleted {
                message_id,
                kind: MessageKind::Assistant,
                body: MessageBody::Streamed {
                    chars,
                    deltas,
                    sha256: hex(&hash.finalize()),
                },
                elapsed_ms: None,
            })
            .await?;
        }
        let outcome = if self.interrupted || self.stopping {
            TurnOutcome::Interrupted
        } else {
            TurnOutcome::Completed
        };
        self.emit(AgentEvent::TurnCompleted {
            turn,
            outcome,
            usage: Some(Usage {
                output_tokens: Some(chars / 4),
                ..Usage::default()
            }),
        })
        .await
    }

    async fn run_approval(&mut self, turn: u32, tool_index: u64) -> Result<(), Gone> {
        let call_id = format!("c{turn}-{tool_index}");
        let command = "echo synthetic";
        let input = json!({ "command": command });
        let check = ToolCheck {
            call_id: Some(call_id.clone()),
            name: "Bash".into(),
            kind: ToolKind::Execute,
            title: Some(command.into()),
            input: input.clone(),
            subject: ToolSubject::Command {
                line: command.into(),
                cwd: None,
            },
            turn,
        };
        match self.gate.check(&check).await {
            GateDecision::Allow => {
                self.emit(AgentEvent::ToolCallStarted {
                    call_id: call_id.clone(),
                    name: check.name,
                    kind: check.kind,
                    title: check.title,
                    input,
                })
                .await?;
                self.emit(AgentEvent::ToolCallFinished {
                    call_id,
                    status: ToolStatus::Succeeded,
                    output: Some("synthetic\n".into()),
                    error: None,
                    truncated_bytes: 0,
                })
                .await
            }
            GateDecision::Deny { reason } => {
                self.emit(AgentEvent::ToolCallStarted {
                    call_id: call_id.clone(),
                    name: check.name,
                    kind: check.kind,
                    title: check.title,
                    input,
                })
                .await?;
                self.emit(AgentEvent::ToolCallFinished {
                    call_id,
                    status: ToolStatus::Denied,
                    output: None,
                    error: Some(reason),
                    truncated_bytes: 0,
                })
                .await
            }
            GateDecision::Ask { ticket } => {
                self.emit(AgentEvent::ToolCallStarted {
                    call_id: call_id.clone(),
                    name: check.name.clone(),
                    kind: check.kind,
                    title: check.title.clone(),
                    input: input.clone(),
                })
                .await?;
                self.emit(AgentEvent::ApprovalRequested {
                    request_id: ticket.request_id.clone(),
                    call_id: Some(call_id.clone()),
                    name: check.name.clone(),
                    kind: check.kind,
                    title: check.title.clone(),
                    input,
                    reason: Some("synthetic approval".into()),
                    rememberable: ticket.rememberable,
                    unread: ticket.unread,
                })
                .await?;
                self.resolve_approval(call_id, ticket, &check).await
            }
        }
    }

    async fn resolve_approval(
        &mut self,
        call_id: String,
        ticket: ApprovalTicket,
        check: &ToolCheck,
    ) -> Result<(), Gone> {
        let decision = loop {
            match self.commands.recv().await {
                Some(SessionCommand::ResolveApproval {
                    request_id,
                    decision,
                }) if request_id == ticket.request_id => break Some(decision),
                other => {
                    self.on_command(other);
                    self.report_rejected().await?;
                    if self.interrupted || self.stopping {
                        break None;
                    }
                }
            }
        };
        match decision {
            None => {
                self.emit(AgentEvent::RequestResolved {
                    request_id: ticket.request_id,
                    outcome: RequestOutcome::Cancelled,
                })
                .await?;
                self.emit(AgentEvent::ToolCallFinished {
                    call_id,
                    status: ToolStatus::Cancelled,
                    output: None,
                    error: None,
                    truncated_bytes: 0,
                })
                .await
            }
            Some(ApprovalDecision::Allow) => {
                self.emit(AgentEvent::RequestResolved {
                    request_id: ticket.request_id.clone(),
                    outcome: RequestOutcome::Approved,
                })
                .await?;
                let finished = match self.gate.redeem(&ticket, check).await {
                    GateDecision::Allow => AgentEvent::ToolCallFinished {
                        call_id,
                        status: ToolStatus::Succeeded,
                        output: Some("synthetic\n".into()),
                        error: None,
                        truncated_bytes: 0,
                    },
                    GateDecision::Deny { reason } => AgentEvent::ToolCallFinished {
                        call_id,
                        status: ToolStatus::Denied,
                        output: None,
                        error: Some(reason),
                        truncated_bytes: 0,
                    },
                    GateDecision::Ask { .. } => AgentEvent::ToolCallFinished {
                        call_id,
                        status: ToolStatus::Denied,
                        output: None,
                        error: Some("approval could not be redeemed".into()),
                        truncated_bytes: 0,
                    },
                };
                self.emit(finished).await
            }
            Some(ApprovalDecision::Deny { message }) => {
                self.emit(AgentEvent::RequestResolved {
                    request_id: ticket.request_id,
                    outcome: RequestOutcome::Denied,
                })
                .await?;
                self.emit(AgentEvent::ToolCallFinished {
                    call_id,
                    status: ToolStatus::Denied,
                    output: None,
                    error: message.or_else(|| Some("Denied.".into())),
                    truncated_bytes: 0,
                })
                .await
            }
        }
    }

    async fn run_question(&mut self, turn: u32) -> Result<(), Gone> {
        let Some(ticket) = self.gate.question_ticket(Some(turn)).await else {
            // Same as ToolGate::question_ticket and the native Claude adapter:
            // emit no AgentEvent when no ticket is issued, and log via
            // atriumd's stderr convention since there is no provider to deny.
            eprintln!(
                "atriumd: fake agent turn {turn}: gate returned no question ticket; question skipped"
            );
            return Ok(());
        };
        self.emit(AgentEvent::QuestionAsked {
            request_id: ticket.request_id.clone(),
            questions: vec![Question {
                id: "q1".into(),
                prompt: "Which synthetic path should I take?".into(),
                options: vec![
                    QuestionOption {
                        id: "fast".into(),
                        label: "Continue".into(),
                        description: Some("Keep running the synthetic turn".into()),
                    },
                    QuestionOption {
                        id: "careful".into(),
                        label: "Double-check".into(),
                        description: Some("Proceed with extra care".into()),
                    },
                ],
                multi_select: false,
                allow_text: true,
            }],
        })
        .await?;
        let outcome = loop {
            match self.commands.recv().await {
                Some(SessionCommand::AnswerQuestion { request_id, .. })
                    if request_id == ticket.request_id =>
                {
                    break RequestOutcome::Answered;
                }
                Some(SessionCommand::DeclineQuestion { request_id })
                    if request_id == ticket.request_id =>
                {
                    break RequestOutcome::Cancelled;
                }
                other => {
                    self.on_command(other);
                    self.report_rejected().await?;
                    if self.interrupted || self.stopping {
                        break RequestOutcome::Cancelled;
                    }
                }
            }
        };
        self.emit(AgentEvent::RequestResolved {
            request_id: ticket.request_id,
            outcome,
        })
        .await
    }
}
