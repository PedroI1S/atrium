//! Evaluates synthetic tool calls through the real rev 4 `SessionGate` under
//! Normal, Trusted and FullAccess, and prints each verdict.
//!
//! `probe CWD FILE [--rules RULES]`: FILE has one JSON object per line,
//! `{"tool": "Bash", "input": {...}}`. Only for hand-written probes: it
//! prints the inputs it is given. RULES has one thread Allow rule per line,
//! `prefix ARGV...` or `exact ARGV...` (`#` starts a comment).

use std::path::PathBuf;
use std::sync::Arc;

use atrium_agents::claude::tool_check;
use atrium_agents::{GateDecision, ToolGate};
use atrium_protocol::policy::Preset;
use m2s1_orchestrator_spike::{MemLedger, gate_with_rules, rule_from_spec};
use serde_json::Value;

#[tokio::main]
async fn main() {
    let mut args = std::env::args().skip(1);
    let cwd = PathBuf::from(args.next().expect("CWD"));
    let file = PathBuf::from(args.next().expect("FILE"));
    let mut rules = Vec::new();
    if args.next().as_deref() == Some("--rules") {
        let r = std::fs::read_to_string(args.next().expect("--rules FILE")).expect("read RULES");
        for (n, l) in r.lines().enumerate() {
            let l = l.split('#').next().unwrap_or("").trim();
            if !l.is_empty() {
                rules.push(rule_from_spec(n, l).expect("prefix|exact ARGV..."));
            }
        }
    }
    let home = PathBuf::from(std::env::var("HOME").expect("HOME"));
    let text = std::fs::read_to_string(&file).expect("read FILE");
    for line in text.lines().filter(|l| !l.trim().is_empty()) {
        let v: Value = serde_json::from_str(line).expect("json line");
        let tool = v["tool"].as_str().unwrap_or("Bash");
        let check = tool_check(Some("probe"), tool, &v["input"], 1);
        let mut row = Vec::new();
        for preset in [Preset::Normal, Preset::Trusted, Preset::FullAccess] {
            let l = Arc::new(MemLedger::default());
            let g = gate_with_rules(preset, &cwd, &home, l.clone(), rules.clone());
            let d = g.check(&check).await;
            row.push(match d {
                GateDecision::Allow => "Allow".to_owned(),
                GateDecision::Deny { reason } => {
                    format!("Deny({})", reason.chars().take(40).collect::<String>())
                }
                GateDecision::Ask { ticket } => {
                    match l.binding(&ticket.request_id).and_then(|b| b.unread) {
                        Some(u) => format!("Ask({u:?})"),
                        None => "Ask".to_owned(),
                    }
                }
            });
        }
        println!(
            "{:<28} {:<28} {:<28} | {} {}",
            row[0], row[1], row[2], tool, v["input"]
        );
    }
}
