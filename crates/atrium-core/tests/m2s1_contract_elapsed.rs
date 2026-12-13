//! Contract §3.4 `agent.rs` (CR-27): both exports keep a reasoning block's
//! time, for streamed text and for a block with no text.

use atrium_core::history::{Redactor, export_thread_report};
use atrium_protocol::agent::{AgentEvent, AgentEventEnvelope, MessageBody, MessageKind};
use atrium_protocol::thread::ThreadId;
use atrium_protocol::wire::{EventId, ExportFormat, StoredEvent};
use sha2::{Digest, Sha256};

fn completed(id: &str, body: MessageBody, elapsed_ms: Option<u64>) -> AgentEvent {
    AgentEvent::MessageCompleted {
        message_id: id.into(),
        kind: MessageKind::Reasoning,
        body,
        elapsed_ms,
    }
}

fn inline(text: &str) -> MessageBody {
    MessageBody::Inline { text: text.into() }
}

fn export(events: Vec<AgentEvent>, format: ExportFormat) -> String {
    let mut stored = events
        .into_iter()
        .zip(1u64..)
        .map(|(event, seq)| StoredEvent {
            id: EventId(seq),
            thread_id: ThreadId("th".into()),
            envelope: AgentEventEnvelope {
                incarnation: 1,
                seq,
                at_ms: 1_700_000_000_000 + seq,
                event,
            },
        });
    let mut out = Vec::new();
    let redactor = Redactor::new("/home/test", &[]);
    let report = export_thread_report(&mut stored, format, &redactor, &mut out).expect("export");
    assert_eq!(report.damaged, 0);
    String::from_utf8(out).expect("utf8")
}

/// Streamed text with a time, then a block with only a time.
fn events() -> Vec<AgentEvent> {
    let text = "weighing it up";
    let streamed = MessageBody::Streamed {
        chars: text.chars().count() as u64,
        deltas: 1,
        sha256: Sha256::digest(text.as_bytes())
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect(),
    };
    vec![
        AgentEvent::MessageDelta {
            message_id: "r1".into(),
            kind: MessageKind::Reasoning,
            text: text.into(),
        },
        completed("r1", streamed, Some(4_250)),
        completed("r2", inline(""), Some(900)),
    ]
}

#[test]
fn jsonl_export_keeps_the_time_of_reasoning() {
    let exported: Vec<AgentEvent> = export(events(), ExportFormat::Jsonl)
        .lines()
        .map(|l| serde_json::from_str::<StoredEvent>(l).expect("a stored event"))
        .map(|e| e.envelope.event)
        .collect();
    assert_eq!(
        exported,
        [
            completed("r1", inline("weighing it up"), Some(4_250)),
            completed("r2", inline(""), Some(900)),
        ]
    );
}

#[test]
fn markdown_export_writes_the_time_of_reasoning() {
    let md = export(events(), ExportFormat::Markdown);
    assert!(
        md.contains("### Reasoning (4.2 s)\n\nweighing it up\n\n### Reasoning (0.9 s)\n\n"),
        "{md}"
    );
}

#[test]
fn markdown_export_without_a_time_is_unchanged() {
    let md = export(
        vec![
            completed("r1", inline("hm"), None),
            completed("r2", inline(""), None),
        ],
        ExportFormat::Markdown,
    );
    assert_eq!(md.matches("### Reasoning").count(), 1, "{md}");
    assert!(md.contains("### Reasoning\n\nhm\n\n"), "{md}");
}
