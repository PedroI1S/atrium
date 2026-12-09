//! The sample thread rules (`rules/orchestrator-thread.rules`) through the
//! real rev 4 gate: what D-224 lets them cover, and what still asks.
//!
//! `dev`'s code has neither D-223 nor D-224. Rule coverage of an Unread
//! (program) part is rev 4 §7's, which D-224 keeps. An uncovered Unread line
//! is checked by its notice: under D-223 a line with the Unread notice asks
//! in every setting, so `Ask` + `Unread` under Normal is the D-223 verdict.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use atrium_agents::claude::tool_check;
use atrium_agents::{GateDecision, ToolGate};
use atrium_protocol::agent::UnreadNotice;
use atrium_protocol::policy::{Preset, Rule};
use m2s1_orchestrator_spike::{MemLedger, gate_with_rules, load_rules};
use serde_json::json;

#[derive(Debug, PartialEq)]
enum V {
    Allow,
    Ask,
    AskUnread,
    AskExhausted,
    Deny,
}

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap()
}

fn home() -> PathBuf {
    PathBuf::from(std::env::var("HOME").expect("HOME"))
}

fn rules() -> Vec<Rule> {
    let f = Path::new(env!("CARGO_MANIFEST_DIR")).join("rules/orchestrator-thread.rules");
    load_rules(&f, &home())
        .unwrap()
        .into_iter()
        .map(|(_, r)| r)
        .collect()
}

async fn verdict(preset: Preset, line: &str, rules: &[Rule]) -> V {
    let ledger = Arc::new(MemLedger::default());
    let gate = gate_with_rules(preset, &root(), &home(), ledger.clone(), rules.to_vec());
    let check = tool_check(Some("t"), "Bash", &json!({ "command": line }), 1);
    match gate.check(&check).await {
        GateDecision::Allow => V::Allow,
        GateDecision::Deny { .. } => V::Deny,
        GateDecision::Ask { ticket } => {
            match ledger.binding(&ticket.request_id).and_then(|b| b.unread) {
                Some(UnreadNotice::Unread) => V::AskUnread,
                Some(UnreadNotice::Exhausted) => V::AskExhausted,
                None => V::Ask,
            }
        }
    }
}

#[tokio::test]
async fn covered_programs_allow() {
    let r = rules();
    for line in [
        "cargo test -p atrium-core",
        "cargo test -p atrium-core --test policy -- --nocapture",
        "cargo check -p atrium-core 2>&1",
        "cargo clippy -p atrium-core --tests > /dev/null 2>&1",
        "cargo build --release",
        "bash scripts/handoff status",
    ] {
        // Without the rules the line is Unread (program): it asks.
        assert_eq!(
            verdict(Preset::Normal, line, &[]).await,
            V::AskUnread,
            "{line} (no rules)"
        );
        for p in [Preset::Normal, Preset::Trusted, Preset::FullAccess] {
            assert_eq!(verdict(p, line, &r).await, V::Allow, "{line} under {p:?}");
        }
    }
}

#[tokio::test]
async fn pipes_chains_and_unsupported_forms_still_ask() {
    let r = rules();
    for line in [
        // pipes
        "cargo test -p atrium-core 2>&1 | tail -n 20",
        "cargo test -p atrium-core | head -50",
        // chains of two covered commands
        "cargo test -p atrium-core; cargo clippy -p atrium-core",
        "cargo test -p atrium-core && cargo check -p atrium-core",
        // assignments (rev 4 §7: a rule covers simple commands only)
        "env CARGO_TARGET_DIR=/tmp/t cargo test -p atrium-core",
        "CARGO_TARGET_DIR=/tmp/t cargo test -p atrium-core",
        // `cargo fmt` is Unread for another reason than its program
        "cargo fmt --all",
        // a program no rule names
        "cargo run -p atrium-daemon",
        // an interpreter flag before the script
        "python3 -I scripts/check_links.py",
    ] {
        // Under D-223 the Unread notice makes it ask in every setting.
        assert_eq!(
            verdict(Preset::Normal, line, &r).await,
            V::AskUnread,
            "{line}"
        );
        assert_eq!(
            verdict(Preset::Trusted, line, &r).await,
            V::AskUnread,
            "{line}"
        );
    }
}

#[tokio::test]
async fn d218_lines_still_ask_with_rules() {
    let r = rules();
    for line in [
        "cd crates && cargo test -p atrium-core",
        "cd spikes/m2s1-orchestrator && cargo build --release",
    ] {
        for p in [Preset::Normal, Preset::Trusted, Preset::FullAccess] {
            let v = verdict(p, line, &r).await;
            assert!(
                matches!(v, V::Ask | V::AskUnread),
                "{line} under {p:?}: {v:?}"
            );
        }
    }
}
