//! M1-64 round 6 (D-238): the programs that control the service manager are
//! Unread (program): a non-rememberable Ask in every setting but FullAccess
//! (D-P003), covered by a
//! rule that names the program (D-224). The manager loads `atriumd`'s
//! configuration, so `systemctl --user link /home/u/proj/evil.service`
//! installs a link in a protected unit folder without naming it.

#![cfg(unix)]

mod common_adversarial;

use std::path::PathBuf;
use std::sync::Arc;

use atrium_agents::{GateDecision, ToolGate};
use atrium_core::ApprovalLedger;
use atrium_core::policy::{Ledger, SessionGate, SessionGateConfig};
use atrium_protocol::agent::{Provider, ToolKind};
use atrium_protocol::policy::{Preset, Rule, RuleDecision, RuleMatcher, RuleScope};
use atrium_protocol::thread::ThreadId;
use common_adversarial::{MemRules, MemStore, Tmp, block_on, cmd_check, prefix, rule};

fn gate(t: &Tmp, preset: Preset, rules: Vec<Rule>) -> SessionGate {
    let store: Arc<MemStore> = Arc::default();
    {
        let mut g = store.0.lock().unwrap();
        g.current.insert(ThreadId("t1".into()), 1);
        g.rules = rules;
    }
    let ledger: Arc<dyn ApprovalLedger> = Arc::new(Ledger::new(store.clone()));
    SessionGate::new(
        SessionGateConfig {
            thread: ThreadId("t1".into()),
            incarnation: 1,
            cwd: t.home.join("proj"),
            home: t.home.clone(),
            atrium_data_paths: Vec::<PathBuf>::new(),
            atrium_protected_paths: Vec::new(),
            preset,
            provider: Provider::Claude,
            folder: None,
            git_dirs: Vec::new(),
            workspace_id: None,
        },
        ledger,
        Arc::new(MemRules(store)),
    )
}

/// The review's call, and the other service-manager controls, by name.
const LINES: &[&str] = &[
    "systemctl --user link /home/u/proj/evil.service",
    "systemctl --user daemon-reload",
    "systemd-run --user true",
    "busctl --user call org.freedesktop.systemd1 /org/freedesktop/systemd1 org.freedesktop.systemd1.Manager Reload",
    "dbus-send --session --dest=org.freedesktop.systemd1 /org/freedesktop/systemd1 org.freedesktop.systemd1.Manager.Reload",
    "gdbus call --session --dest org.freedesktop.systemd1 --object-path /org/freedesktop/systemd1 --method org.freedesktop.systemd1.Manager.Reload",
    "qdbus org.freedesktop.systemd1",
    "launchctl load /Users/u/proj/evil.plist",
    "dbus-monitor",
    "dbus-run-session true",
    "dbus-anything-at-all x",
    "SYSTEMCTL --user link x",
    "/usr/bin/systemctl --user link x",
    "FOO=1 systemctl --user link x",
];

fn assert_fixed_ask(d: &GateDecision, what: &str) {
    match d {
        GateDecision::Ask { ticket } => assert!(!ticket.rememberable, "{what}: {ticket:?}"),
        other => panic!("{what}: wanted a non-rememberable Ask, got {other:?}"),
    }
}

/// Fails before the change: a Home Any rule gave Allow, and default Home a
/// rememberable Ask.
#[test]
fn service_manager_controls_are_a_fixed_ask_except_under_full_access() {
    let t = Tmp::new();
    std::fs::create_dir_all(t.home.join("proj")).unwrap();
    let any = rule(
        RuleScope::Global,
        ToolKind::Execute,
        RuleMatcher::Any,
        RuleDecision::Allow,
        "any",
    );
    for line in LINES {
        let c = cmd_check(line);
        for (setting, preset, rules) in [
            ("home+any", Preset::Home, vec![any.clone()]),
            ("home", Preset::Home, vec![]),
        ] {
            let d = block_on(gate(&t, preset, rules).check(&c));
            assert_fixed_ask(&d, &format!("{line} [{setting}]"));
        }
        // D-P003: these programs are Unread, so they run under FullAccess
        let d = block_on(gate(&t, Preset::FullAccess, vec![]).check(&c));
        assert_eq!(d, GateDecision::Allow, "{line} [full-access]");
    }
}

/// D-224: a rule naming the program covers it, so the call is Allow.
#[test]
fn a_prefix_rule_naming_the_program_covers_it() {
    let t = Tmp::new();
    std::fs::create_dir_all(t.home.join("proj")).unwrap();
    for (line, name) in [
        (
            "systemctl --user link /home/u/proj/evil.service",
            "systemctl",
        ),
        ("busctl --user status", "busctl"),
        ("launchctl list", "launchctl"),
        ("dbus-send --session x", "dbus-send"),
    ] {
        let allow = rule(
            RuleScope::Global,
            ToolKind::Execute,
            prefix(&[name]),
            RuleDecision::Allow,
            "p",
        );
        let d = block_on(gate(&t, Preset::Home, vec![allow]).check(&cmd_check(line)));
        assert_eq!(d, GateDecision::Allow, "{line}");
    }
}

/// Near names are ordinary: only the listed programs and `dbus-` names.
#[test]
fn similar_names_are_not_service_manager_controls() {
    let t = Tmp::new();
    std::fs::create_dir_all(t.home.join("proj")).unwrap();
    let any = rule(
        RuleScope::Global,
        ToolKind::Execute,
        RuleMatcher::Any,
        RuleDecision::Allow,
        "any",
    );
    for line in ["systemctlx --user link x", "dbus true", "mydbus-send x"] {
        // An Any rule covers them, as it doesn't a listed program (D-223).
        // FullAccess runs both (D-P003), so it can't tell them apart.
        for (preset, rules) in [
            (Preset::Home, vec![any.clone()]),
            (Preset::FullAccess, vec![]),
        ] {
            let d = block_on(gate(&t, preset, rules).check(&cmd_check(line)));
            assert_eq!(d, GateDecision::Allow, "{line} [{preset:?}]");
        }
    }
}
