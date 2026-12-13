//! Contract §3.4 `agent.rs` (CR-27): the JSONL export keeps a reasoning
//! block's time, for streamed text and for a block with no text.

use atrium_core::history::{Redactor, export_thread_report};
use atrium_protocol::agent::{AgentEvent, AgentEventEnvelope, MessageBody, MessageKind};
use atrium_protocol::thread::ThreadId;
use atrium_protocol::wire::{EventId, ExportFormat, StoredEvent};
use sha2::{Digest, Sha256};

#[test]
fn jsonl_export_keeps_the_time_of_reasoning() {
    let text = "weighing it up";
    let completed = |id: &str, body: MessageBody, elapsed_ms: u64| AgentEvent::MessageCompleted {
        message_id: id.into(),
        kind: MessageKind::Reasoning,
        body,
        elapsed_ms: Some(elapsed_ms),
    };
    let streamed = MessageBody::Streamed {
        chars: text.chars().count() as u64,
        deltas: 1,
        sha256: Sha256::digest(text.as_bytes())
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect(),
    };
    let empty = MessageBody::Inline {
        text: String::new(),
    };
    let events = [
        AgentEvent::MessageDelta {
            message_id: "r1".into(),
            kind: MessageKind::Reasoning,
            text: text.into(),
        },
        completed("r1", streamed, 4_200),
        completed("r2", empty.clone(), 900),
    ];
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
    let report = export_thread_report(
        &mut stored,
        ExportFormat::Jsonl,
        &Redactor::new("/home/test", &[]),
        &mut out,
    )
    .expect("jsonl export");
    assert_eq!(report.damaged, 0);

    let exported: Vec<AgentEvent> = String::from_utf8(out)
        .expect("utf8")
        .lines()
        .map(|l| serde_json::from_str::<StoredEvent>(l).expect("a stored event"))
        .map(|e| e.envelope.event)
        .collect();
    assert_eq!(
        exported,
        [
            completed("r1", MessageBody::Inline { text: text.into() }, 4_200),
            completed("r2", empty, 900),
        ]
    );
}
