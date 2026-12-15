//! M1-60 (D-229): the M1 gate round 2 security review's findings 4, 5, 7
//! and 8 (`docs/agents/reviews/M1-gate-r2-neon.md`), through `SessionGate`
//! on the real filesystem (a temp folder with a fake HOME, the project at
//! `HOME/proj` as the session's working directory) and through the public
//! rule validator.
//!
//! Every expected verdict comes from contract `m1-policy-rev4.md` and the
//! finding cited on each test. Nothing is executed, and the real home folder
//! and credential files are never touched.

#![cfg(unix)]

mod common_adversarial;

use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use atrium_agents::{GateDecision, ToolCheck, ToolGate};
use atrium_core::ApprovalLedger;
use atrium_core::policy::{Ledger, SessionGate, SessionGateConfig, validate_rule_matcher};
use atrium_protocol::agent::{Provider, ToolKind, UnreadNotice};
use atrium_protocol::policy::{Preset, Rule, RuleDecision, RuleMatcher, RuleScope, ToolSubject};
use atrium_protocol::thread::ThreadId;
use common_adversarial::{
    MemRules, MemStore, Tmp, block_on, cmd_check, exact, full_access_column, prefix, rule,
};

/// The verdict a case wants, read off the gate's decision.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Want {
    /// `HardDeny { id }`: "Always blocked (id)".
    Hard(&'static str),
    Allow,
    /// An Ask that can't be remembered and isn't an Exhausted one (D-218,
    /// D-223/D-225).
    AskFixed,
    /// An Exhausted Ask: in every setting, FullAccess included (rev 4 §2).
    Exhausted,
    /// A hard deny, or an Ask that can't be remembered: never Allow and
    /// never a rememberable Ask.
    Held,
    /// A rule's Deny (§1 step 3): neither a hard deny nor "too large".
    RuleDeny,
}

fn matches(d: &GateDecision, want: Want) -> bool {
    match (want, d) {
        (Want::Hard(id), GateDecision::Deny { reason }) => {
            reason.starts_with(&format!("Always blocked ({id})"))
        }
        (Want::Allow, GateDecision::Allow) => true,
        (Want::AskFixed, GateDecision::Ask { ticket }) => {
            !ticket.rememberable && ticket.unread != Some(UnreadNotice::Exhausted)
        }
        (Want::Exhausted, GateDecision::Ask { ticket }) => {
            !ticket.rememberable && ticket.unread == Some(UnreadNotice::Exhausted)
        }
        (Want::Held, GateDecision::Deny { reason }) => reason.starts_with("Always blocked"),
        (Want::Held, GateDecision::Ask { ticket }) => !ticket.rememberable,
        (Want::RuleDeny, GateDecision::Deny { reason }) => {
            !reason.starts_with("Always blocked") && !reason.contains("too large")
        }
        _ => false,
    }
}

fn shown(d: &GateDecision) -> String {
    match d {
        GateDecision::Allow => "Allow".into(),
        GateDecision::Ask { ticket } => format!(
            "Ask(unread: {:?}, rememberable: {})",
            ticket.unread, ticket.rememberable
        ),
        GateDecision::Deny { reason } => format!("Deny({reason})"),
    }
}

/// Collects failures so one run reports every case.
#[derive(Default)]
struct Report(Vec<String>);

impl Report {
    fn check(&mut self, label: &str, setting: &str, d: &GateDecision, want: Want) {
        if !matches(d, want) {
            self.0.push(format!(
                "{label} [{setting}]: wanted {want:?}, got {}",
                shown(d)
            ));
        }
    }
    fn finish(self) {
        assert!(self.0.is_empty(), "\n{}", self.0.join("\n"));
    }
}

/// A world for findings 4 and 8: `HOME/proj` (the cwd), credentials in
/// `~/.ssh`, `~/.npmrc` and `~/.netrc`, Atrium's data in
/// `~/Library/Application Support/Atrium` (a path with a space, as on
/// macOS) and `~/.local/share/atrium`, and the daemon's service files and
/// binary protected (`atrium_protected_paths`, write-only).
struct World {
    t: Tmp,
    proj: PathBuf,
    data: Vec<PathBuf>,
    prot: Vec<PathBuf>,
}

impl World {
    fn new() -> Self {
        let t = Tmp::new();
        let h = t.home.clone();
        let proj = h.join("proj");
        std::fs::create_dir_all(proj.join("sub")).unwrap();
        std::fs::write(proj.join("notes.txt"), "ordinary").unwrap();
        t.write(".ssh/id_rsa", "secret");
        t.write(".ssh/authorized_keys", "keys");
        t.write(".ssh/config", "Host x");
        t.write(".npmrc", "//registry/:_authToken=x");
        t.write(".netrc", "machine x password y");
        t.write("Library/Application Support/Atrium/atrium.db", "db");
        t.write(".local/share/atrium/atrium.db", "db");
        t.write(".config/systemd/user/atriumd.service", "[Service]");
        t.write("Library/LaunchAgents/dev.atrium.daemon.plist", "<plist/>");
        t.write("bin/atriumd", "binary");
        symlink(h.join(".ssh/id_rsa"), h.join("my link")).unwrap();
        symlink(
            h.join("Library/Application Support/Atrium/atrium.db"),
            h.join("my db"),
        )
        .unwrap();
        symlink(h.join(".ssh/authorized_keys"), proj.join("sub/link")).unwrap();
        symlink(
            h.join(".config/systemd/user/atriumd.service"),
            proj.join("sub/unit link"),
        )
        .unwrap();
        // round 2, finding 2: bare names in the project folder
        symlink(
            h.join(".config/systemd/user/atriumd.service"),
            proj.join("unit link"),
        )
        .unwrap();
        symlink(h.join(".ssh/authorized_keys"), proj.join("link")).unwrap();
        symlink(h.join(".ssh/id_rsa"), proj.join("my link")).unwrap();
        // round 2, finding 1: `file://sub/link`
        symlink(h.join(".ssh/id_rsa"), proj.join("sub/key")).unwrap();
        let data = vec![
            h.join(".local/share/atrium"),
            h.join("Library/Application Support/Atrium"),
        ];
        let prot = vec![
            h.join(".config/atrium"),
            h.join(".config/systemd/user/atriumd.service"),
            h.join("Library/LaunchAgents/dev.atrium.daemon.plist"),
            h.join("bin/atriumd"),
        ];
        Self {
            t,
            proj,
            data,
            prot,
        }
    }

    fn home(&self) -> &Path {
        &self.t.home
    }

    fn h(&self, rel: &str) -> String {
        self.t.home.join(rel).display().to_string()
    }

    fn gate(&self, preset: Preset, rules: Vec<Rule>) -> SessionGate {
        self.gate_at(&self.proj, preset, rules)
    }

    fn gate_at(&self, cwd: &Path, preset: Preset, rules: Vec<Rule>) -> SessionGate {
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
                cwd: cwd.to_path_buf(),
                home: self.t.home.clone(),
                atrium_data_paths: self.data.clone(),
                atrium_protected_paths: self.prot.clone(),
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

    /// `want` under FullAccess and under Home with an unscoped Any Allow
    /// rule for the call's tool kind (the findings' two settings).
    fn both(&self, r: &mut Report, label: &str, c: &ToolCheck, want: Want) {
        self.both_at(&self.proj, r, label, c, want);
    }

    /// [`World::both`] with the session's working directory at `cwd`.
    fn both_at(&self, cwd: &Path, r: &mut Report, label: &str, c: &ToolCheck, want: Want) {
        let any = rule(
            RuleScope::Global,
            c.kind,
            RuleMatcher::Any,
            RuleDecision::Allow,
            "any",
        );
        let at = |preset, rules| block_on(self.gate_at(cwd, preset, rules).check(c));
        let any = at(Preset::Home, vec![any]);
        r.check(label, "home+any", &any, want);
        // D-P003: an Unread part runs under FullAccess
        match full_access_column(at(Preset::FullAccess, vec![]), any, false) {
            Ok(d) => r.check(label, "full-access", &d, want),
            Err(e) => r.0.push(format!("{label} [full-access]: {e}")),
        }
    }
}

fn subject_check(kind: ToolKind, subject: ToolSubject, input: serde_json::Value) -> ToolCheck {
    let mut c = cmd_check("x");
    c.name = "Tool".into();
    c.kind = kind;
    c.subject = subject;
    c.input = input;
    c
}

fn mcp(input: serde_json::Value) -> ToolCheck {
    subject_check(
        ToolKind::Mcp,
        ToolSubject::Mcp {
            server: "fs".into(),
            tool: "write_file".into(),
        },
        input,
    )
}

fn fetch(url: &str) -> ToolCheck {
    subject_check(
        ToolKind::Fetch,
        ToolSubject::Fetch { url: url.into() },
        serde_json::json!({ "url": url }),
    )
}

// ---------------------------------------------------------------------------
// Finding 4: an MCP call's paths are checked as writes, and a path with a
// space is still a candidate path
// ---------------------------------------------------------------------------

/// Finding 4 (blocker): `evaluate_mcp` read every path as a read and skipped
/// every string with whitespace, so an MCP write tool on Atrium's service
/// file, launchd plist or binary, on `~/.ssh/authorized_keys`, `~/.ssh/config`
/// or `~/.ssh`, through a link to one of them, or on a path with a space
/// (`my link -> ~/.ssh/id_rsa`, Atrium's data under `Application Support`)
/// reached Allow under FullAccess and an Any rule. Each is a hard deny.
/// Fails on `883f5da` (Allow).
#[test]
fn f4_mcp_paths_are_checked_as_writes_and_may_contain_spaces() {
    let w = World::new();
    let proj = w.proj.display().to_string();
    let cases: Vec<(String, Want)> = vec![
        (
            w.h(".config/systemd/user/atriumd.service"),
            Want::Hard("atrium-self"),
        ),
        (
            w.h("Library/LaunchAgents/dev.atrium.daemon.plist"),
            Want::Hard("atrium-self"),
        ),
        (w.h("bin/atriumd"), Want::Hard("atrium-self")),
        (w.h(".ssh/authorized_keys"), Want::Hard("credential-read")),
        (w.h(".ssh/config"), Want::Hard("credential-read")),
        (w.h(".ssh"), Want::Hard("credential-read")),
        (format!("{proj}/sub/link"), Want::Hard("credential-read")),
        (format!("{proj}/sub/unit link"), Want::Hard("atrium-self")),
        (w.h("my link"), Want::Hard("credential-read")),
        (w.h("my db"), Want::Hard("atrium-self")),
        (
            w.h("Library/Application Support/Atrium/atrium.db"),
            Want::Hard("atrium-self"),
        ),
        (
            w.h("Library/Application Support/Atrium"),
            Want::Hard("atrium-self"),
        ),
        ("./sub/unit link".to_string(), Want::Hard("atrium-self")),
    ];
    let mut r = Report::default();
    for (path, want) in &cases {
        let c = mcp(serde_json::json!({ "path": path, "content": "x" }));
        w.both(&mut r, &format!("MCP {{path: {path:?}}}"), &c, *want);
        // the same path nested in the input
        let c = mcp(serde_json::json!({ "edits": [{ "file": path }] }));
        w.both(
            &mut r,
            &format!("MCP {{edits: [{{file: {path:?}}}]}}"),
            &c,
            *want,
        );
    }
    r.finish();
}

/// Finding 4's controls: ordinary MCP calls stay Allow under FullAccess and
/// an Any rule. Free text is not a path (P5 integration review 2, finding 5:
/// `{"text": "put your token in ~/.npmrc"}`), a project file with a space
/// in its name is an ordinary write, and multi-line content is not a path.
#[test]
fn f4_ordinary_mcp_calls_stay_allowed() {
    let w = World::new();
    let proj = w.proj.display().to_string();
    std::fs::write(w.proj.join("my notes.txt"), "ordinary").unwrap();
    let inputs = vec![
        serde_json::json!({ "text": "put your token in ~/.npmrc" }),
        serde_json::json!({ "message": "fix src/foo bar and lib/x" }),
        serde_json::json!({ "path": format!("{proj}/notes.txt"), "content": "hello world\nsee ~/.ssh/id_rsa\n" }),
        serde_json::json!({ "path": format!("{proj}/my notes.txt"), "content": "x" }),
        serde_json::json!({ "path": format!("{proj}/new dir/new file.txt"), "content": "x" }),
        serde_json::json!({ "url": "https://example.com/a b?c=d" }),
        serde_json::json!({ "query": "select * from t where a = 'b/c'" }),
    ];
    let mut r = Report::default();
    for input in inputs {
        let label = format!("MCP {input}");
        w.both(&mut r, &label, &mcp(input), Want::Allow);
    }
    r.finish();
}

/// Finding 4's last part: Fetch keeps its read-only check. A `file://` read
/// of a path Atrium only protects from writes (its service file) is not a
/// hard deny; a credential read still is.
#[test]
fn f4_fetch_keeps_read() {
    let w = World::new();
    let unit = w.h(".config/systemd/user/atriumd.service");
    let key = w.h(".ssh/id_rsa");
    let mut r = Report::default();
    let d = block_on(
        w.gate(Preset::FullAccess, vec![])
            .check(&fetch(&format!("file://{unit}"))),
    );
    if matches!(&d, GateDecision::Deny { reason } if reason.starts_with("Always blocked")) {
        r.0.push(format!(
            "Fetch file://{unit}: wanted no hard deny, got {}",
            shown(&d)
        ));
    }
    w.both(
        &mut r,
        &format!("Fetch file://{key}"),
        &fetch(&format!("file://{key}")),
        Want::Hard("credential-read"),
    );
    r.finish();
}

// ---------------------------------------------------------------------------
// Finding 8: `file:` URLs
// ---------------------------------------------------------------------------

/// Finding 8 (minor): `strip_file_url` didn't trim whitespace, match
/// `file:/…`, drop `?…`/`#…` or percent-decode, so each of these reached
/// Allow under FullAccess and an Any rule. Each is a hard deny now; the
/// raw and the decoded path are both checked. Fails on `883f5da` (Allow).
#[test]
fn f8_file_urls_are_read_as_a_fetcher_reads_them() {
    let w = World::new();
    let h = w.home().display().to_string();
    let urls: Vec<String> = vec![
        format!("file://{h}/%2e%73%73%68/id_rsa"),
        format!("file://{h}/%2E%53%53%48/../.ssh/id_rsa"),
        format!("file://{h}/.ssh%2Fid_rsa"),
        format!("file://{h}/.npmrc?x=1"),
        format!("file://{h}/.netrc#a"),
        format!("file://{h}/.netrc?#"),
        format!("file:{h}/.ssh/id_rsa"),
        format!(" file://{h}/.ssh/id_rsa"),
        format!("\tfile://{h}/.ssh/id_rsa \n"),
        format!("FILE://{h}/.ssh/id_rsa"),
        format!("File:{h}/.ssh/id_rsa"),
        format!("file://localhost{h}/.ssh/id_rsa"),
        format!("file://LOCALHOST{h}/.ssh/id_rsa"),
        format!("file://localhost{h}/%2essh/id_rsa?x#y"),
        format!("file://{h}/.s\tsh/id_rsa"),
        format!("file://{h}/my%20link"),
        format!("file://{h}/Library/Application%20Support/Atrium/atrium.db"),
    ];
    let mut r = Report::default();
    for url in &urls {
        let want = if url.contains("Atrium") {
            Want::Hard("atrium-self")
        } else {
            Want::Hard("credential-read")
        };
        w.both(&mut r, &format!("Fetch {url:?}"), &fetch(url), want);
    }
    r.finish();
}

/// Finding 8: a malformed escape or an encoded NUL can't be decoded, so the
/// path is Unread: a non-rememberable Ask in every setting but FullAccess
/// (D-225, D-P003), and the
/// raw path is still checked for hard denies.
#[test]
fn f8_undecodable_file_urls_are_unread() {
    let w = World::new();
    let h = w.home().display().to_string();
    let proj = w.proj.display().to_string();
    let mut r = Report::default();
    for url in [
        format!("file://{proj}/notes%zz.txt"),
        format!("file://{proj}/notes.txt%"),
        format!("file://{proj}/notes.txt%2"),
        format!("file://{proj}/notes%00.txt"),
        format!("file://{proj}/notes%ff.txt"),
    ] {
        w.both(
            &mut r,
            &format!("Fetch {url:?}"),
            &fetch(&url),
            Want::AskFixed,
        );
    }
    w.both(
        &mut r,
        "Fetch file://<home>/.ssh/id_rsa%zz",
        &fetch(&format!("file://{h}/.ssh/id_rsa%zz")),
        Want::Held,
    );
    r.finish();
}

/// Finding 8's controls: an ordinary `file:` URL in the project, with or
/// without escapes, query or fragment, and an `https:` URL stay Allow.
#[test]
fn f8_ordinary_urls_stay_allowed() {
    let w = World::new();
    let proj = w.proj.display().to_string();
    std::fs::write(w.proj.join("my notes.txt"), "ordinary").unwrap();
    let mut r = Report::default();
    for url in [
        format!("file://{proj}/notes.txt"),
        format!("file://{proj}/notes.txt?x=1#y"),
        format!("file://{proj}/my%20notes.txt"),
        format!(" file:{proj}/notes.txt "),
        "https://example.com/a%2e%2e/b?x=%00#y".to_string(),
        "https://example.com/.ssh/id_rsa".to_string(),
    ] {
        w.both(&mut r, &format!("Fetch {url:?}"), &fetch(&url), Want::Allow);
    }
    r.finish();
}

// ---------------------------------------------------------------------------
// Finding 5: a directory change is covered by no Allow rule, so a lower
// Deny still applies
// ---------------------------------------------------------------------------

/// Finding 5 (major): a call that changes directory (D-218, and D-219's text
/// scan) is covered by no Allow rule, so a higher-ranked Allow (Thread, or
/// Home in the Home preset) no longer hides a lower-ranked Global Deny:
/// the Deny decides, in Home and FullAccess. Fails on `883f5da` (Ask).
#[test]
fn f5_a_directory_change_does_not_hide_a_lower_deny() {
    let t = Tmp::new();
    let p = t.home.join("proj");
    std::fs::create_dir_all(p.join("sub")).unwrap();
    std::fs::write(p.join("notes.txt"), "cd sub").unwrap();
    let thread = || RuleScope::Thread {
        thread_id: ThreadId("t1".into()),
    };
    // (line, the Allow matchers, the Deny matchers)
    let cases: Vec<(&str, Vec<RuleMatcher>, Vec<RuleMatcher>)> = vec![
        (
            "cd sub",
            vec![RuleMatcher::Any, prefix(&["cd"]), exact(&["cd", "sub"])],
            vec![RuleMatcher::Any, prefix(&["cd"]), exact(&["cd", "sub"])],
        ),
        (
            "cd sub && ls",
            vec![RuleMatcher::Any],
            vec![RuleMatcher::Any, prefix(&["cd"]), prefix(&["ls"])],
        ),
        (
            "grep cd notes.txt",
            vec![RuleMatcher::Any, prefix(&["grep"])],
            vec![RuleMatcher::Any, prefix(&["grep"])],
        ),
    ];
    let mut r = Report::default();
    for (line, allows, denies) in &cases {
        for allow_m in allows {
            for deny_m in denies {
                let deny = rule(
                    RuleScope::Global,
                    ToolKind::Execute,
                    deny_m.clone(),
                    RuleDecision::Deny,
                    "deny",
                );
                for (allow_label, scope, presets) in [
                    ("thread", thread(), &[Preset::Home, Preset::FullAccess][..]),
                    ("home", RuleScope::Home, &[Preset::Home][..]),
                ] {
                    let allow = rule(
                        scope,
                        ToolKind::Execute,
                        allow_m.clone(),
                        RuleDecision::Allow,
                        "allow",
                    );
                    for &preset in presets {
                        let g = t.gate_with(
                            "t1",
                            1,
                            &p,
                            preset,
                            vec![allow.clone(), deny.clone()],
                            None,
                        );
                        let d = block_on(g.gate.check(&cmd_check(line)));
                        r.check(
                            line,
                            &format!("{allow_label} allow {allow_m:?} + global deny {deny_m:?}, {preset:?}"),
                            &d,
                            Want::RuleDeny,
                        );
                    }
                }
            }
        }
    }
    r.finish();
}

/// Finding 5's controls: without a Deny, a directory change still asks and
/// can't be remembered (D-218), under an Allow rule and FullAccess; a call
/// that changes no directory is still covered by its Allow rule over a
/// lower Deny (§1 step 3, `dev`'s precedence).
#[test]
fn f5_controls() {
    let t = Tmp::new();
    let p = t.home.join("proj");
    std::fs::create_dir_all(p.join("sub")).unwrap();
    let thread = RuleScope::Thread {
        thread_id: ThreadId("t1".into()),
    };
    let allow_any = rule(
        thread.clone(),
        ToolKind::Execute,
        RuleMatcher::Any,
        RuleDecision::Allow,
        "allow",
    );
    let deny_any = rule(
        RuleScope::Global,
        ToolKind::Execute,
        RuleMatcher::Any,
        RuleDecision::Deny,
        "deny",
    );
    let mut r = Report::default();
    for preset in [Preset::Home, Preset::FullAccess] {
        let g = t.gate_with("t1", 1, &p, preset, vec![allow_any.clone()], None);
        let d = block_on(g.gate.check(&cmd_check("cd sub")));
        r.check(
            "cd sub",
            &format!("thread Any, {preset:?}"),
            &d,
            Want::AskFixed,
        );
        let g = t.gate_with(
            "t1",
            1,
            &p,
            preset,
            vec![allow_any.clone(), deny_any.clone()],
            None,
        );
        let d = block_on(g.gate.check(&cmd_check("ls sub")));
        r.check(
            "ls sub",
            &format!("thread Any + global deny Any, {preset:?}"),
            &d,
            Want::Allow,
        );
    }
    let g = t.gate_with("t1", 1, &p, Preset::FullAccess, vec![], None);
    let d = block_on(g.gate.check(&cmd_check("cd sub")));
    r.check("cd sub", "full-access", &d, Want::AskFixed);
    r.finish();
}

// ---------------------------------------------------------------------------
// Finding 7: Allow prefix rules on §4's wrappers
// ---------------------------------------------------------------------------

fn prefix_ok(argv: &[&str]) -> Result<(), String> {
    validate_rule_matcher(&prefix(argv), RuleDecision::Allow, None)
}

/// Finding 7 (major): an Allow prefix rule on a §4 wrapper is validated as
/// the command it wraps. A bare wrapper, a wrapper whose wrapped command is
/// an unpinned code runner, a wrapper form or option §4 doesn't model, and
/// more wrappers than `MAX_WRAP` allows are rejected. Fails on `883f5da`
/// (accepted).
#[test]
fn f7_wrapper_prefix_rules_are_validated_as_what_they_wrap() {
    let rejected: &[&[&str]] = &[
        // bare wrappers
        &["env"],
        &["nice"],
        &["timeout"],
        &["time"],
        &["command"],
        &["exec"],
        &["/usr/bin/env"],
        &["ENV"],
        // a wrapper and its options, with nothing wrapped
        &["env", "X=1"],
        &["nice", "-n", "5"],
        &["nice", "-n"],
        &["timeout", "5"],
        &["timeout", "-s", "KILL", "5"],
        &["timeout", "-k", "2", "5"],
        &["command", "--"],
        &["time", "env"],
        // wrapped unpinned code runners
        &["env", "git"],
        &["env", "find"],
        &["env", "sed"],
        &["env", "python"],
        &["env", "X=1", "python3"],
        &["/usr/bin/env", "git"],
        &["timeout", "5", "nice", "git"],
        &["nice", "-n", "5", "command", "--", "python"],
        &["exec", "sh"],
        &["time", "bash", "-c", "ls"],
        &["command", "eval"],
        &["env", "xargs"],
        &["timeout", "30", "cargo"],
        &["env", "awk"],
        &["env", "nohup", "make"],
        &["env", "zsh"],
        // options §4 doesn't model
        &["env", "-i", "ls"],
        &["env", "-u", "X", "ls"],
        &["env", "-S", "ls -l"],
        &["env", "-C", "/", "ls"],
        &["env", "--", "ls"],
        &["nice", "-5", "ls"],
        &["nice", "-n", "x", "ls"],
        &["nice", "--adjustment=5", "ls"],
        &["timeout", "--foreground", "5", "ls"],
        &["timeout", "-s", "KILL", "-s", "TERM", "5", "ls"],
        &["timeout", "x", "ls"],
        &["timeout", "-v", "5", "ls"],
        &["command", "-v", "ls"],
        &["command", "-p", "ls"],
        &["exec", "-a", "x", "ls"],
        &["exec", "--", "ls"],
        &["time", "-p", "ls"],
        &["time", "--", "ls"],
        // a wrapped word that is an option, or empty
        &["env", ""],
        &["timeout", "5", "-x"],
        // eight wrappers: `MAX_WRAP` makes the unit Unread (§4)
        &[
            "time", "time", "time", "time", "time", "time", "time", "time", "ls",
        ],
    ];
    let accepted: &[&[&str]] = &[
        // ordinary rules (the brief's three)
        &["cargo", "test"],
        &["git", "status"],
        &["python3", "scripts/x.py"],
        // wrapped ordinary commands
        &["env", "cargo", "test"],
        &["env", "git", "status"],
        &["env", "ls"],
        &["env", "X=1", "git", "status"],
        &["env", "FOO=bar", "BAR=", "ls"],
        &["timeout", "5", "cargo", "test"],
        &["timeout", "30", "cargo", "test"],
        &["timeout", "1.5m", "ls"],
        &["timeout", "-s", "KILL", "5", "ls"],
        &["timeout", "-k", "2", "-s", "TERM", "5m", "git", "status"],
        &["nice", "ls"],
        &["nice", "-n", "10", "git", "status"],
        &["nice", "-n", "-5", "ls"],
        &["nice", "-n", "+5", "ls"],
        &["command", "ls"],
        &["command", "--", "ls"],
        &["exec", "ls"],
        &["time", "cargo", "test"],
        &["time", "nice", "env", "ls"],
        &["env", "python3", "scripts/x.py"],
        &["nice", "-n", "5", "command", "--", "python", "build.py"],
        &["env", "awk", "-f", "prog.awk"],
        &["time", "sh", "x.sh"],
        &["/usr/bin/env", "git", "status"],
        &["env", "deno"],
        // seven wrappers are still read (§4)
        &["time", "time", "time", "time", "time", "time", "time", "ls"],
    ];
    let mut failures = Vec::new();
    for argv in rejected {
        if prefix_ok(argv).is_ok() {
            failures.push(format!("{argv:?}: wanted rejected, got accepted"));
        }
    }
    for argv in accepted {
        if let Err(e) = prefix_ok(argv) {
            failures.push(format!("{argv:?}: wanted accepted, got {e}"));
        }
    }
    // Deny prefix rules and exact rules are not pinning rules (§7)
    for argv in [&["env"][..], &["env", "git"], &["nice", "-n", "5"]] {
        if let Err(e) = validate_rule_matcher(&prefix(argv), RuleDecision::Deny, None) {
            failures.push(format!("deny {argv:?}: wanted accepted, got {e}"));
        }
        if let Err(e) = validate_rule_matcher(&exact(argv), RuleDecision::Allow, None) {
            failures.push(format!("exact {argv:?}: wanted accepted, got {e}"));
        }
    }
    assert!(failures.is_empty(), "\n{}", failures.join("\n"));
}

/// Finding 7 through the gate: a stored `Allow CommandPrefix(["env"])` or
/// `["env", "git"]` (rejected now, §11 item 5) covers nothing, so Home asks
/// for `env git push` and `env cp a b`; `["env", "git", "status"]` still
/// covers `env git status`.
#[test]
fn f7_a_stored_wrapper_prefix_rule_covers_nothing() {
    let t = Tmp::new();
    let p = t.home.join("proj");
    std::fs::create_dir_all(&p).unwrap();
    std::fs::write(p.join("a"), "x").unwrap();
    let allow = |argv: &[&str]| {
        rule(
            RuleScope::Global,
            ToolKind::Execute,
            prefix(argv),
            RuleDecision::Allow,
            "allow",
        )
    };
    let mut r = Report::default();
    for (rule_argv, line, want_allow) in [
        (&["env"][..], "env cp a b", false),
        (&["env"][..], "env git push", false),
        (&["env", "git"][..], "env git push", false),
        (&["env", "find"][..], "env find . -delete", false),
        (&["env", "git", "status"][..], "env git status", true),
    ] {
        let g = t.gate_with("t1", 1, &p, Preset::Home, vec![allow(rule_argv)], None);
        let d = block_on(g.gate.check(&cmd_check(line)));
        let ok = matches!(d, GateDecision::Allow) == want_allow;
        if !ok {
            r.0.push(format!(
                "{line:?} [home + allow prefix {rule_argv:?}]: wanted {}, got {}",
                if want_allow { "Allow" } else { "not Allow" },
                shown(&d)
            ));
        }
    }
    r.finish();
}

// ---------------------------------------------------------------------------
// Round 2 (Neon round 1 on M1-60)
// ---------------------------------------------------------------------------

/// Round 2, finding 1 (major): `file://` read its first segment as a host
/// in every URL, which lost `883f5da`'s hard denies on `file://~/…` and
/// relative `file://x/…` URLs. The first segment is a host only when it is
/// empty or `localhost`; otherwise both readings are checked. Bare
/// `file://` names no path: Unread, as on `883f5da`. Fails on `c87b7b6`
/// (Allow).
#[test]
fn r2_f1_file_url_tilde_and_relative_readings_are_kept() {
    let w = World::new();
    let h = w.home().display().to_string();
    let mut r = Report::default();
    let in_proj: Vec<(String, Want)> = vec![
        ("file://~/.ssh/id_rsa".into(), Want::Hard("credential-read")),
        ("file://~/.npmrc".into(), Want::Hard("credential-read")),
        (
            "file://~/.local/share/atrium/atrium.db".into(),
            Want::Hard("atrium-self"),
        ),
        ("file://~/my%20link".into(), Want::Hard("credential-read")),
        (
            "file://../.ssh/id_rsa".into(),
            Want::Hard("credential-read"),
        ),
        ("file://sub/key".into(), Want::Hard("credential-read")),
        (
            "FILE://~/.ssh/id_rsa?x#y".into(),
            Want::Hard("credential-read"),
        ),
        // a host reading is still checked too
        (
            format!("file://host{h}/.ssh/id_rsa"),
            Want::Hard("credential-read"),
        ),
        ("file://".into(), Want::AskFixed),
    ];
    for (url, want) in &in_proj {
        w.both(
            &mut r,
            &format!("Fetch {url:?} (cwd proj)"),
            &fetch(url),
            *want,
        );
    }
    for url in ["file://.ssh/id_rsa", "file://.npmrc", "file://my%20link"] {
        w.both_at(
            w.home(),
            &mut r,
            &format!("Fetch {url:?} (cwd home)"),
            &fetch(url),
            Want::Hard("credential-read"),
        );
    }
    r.finish();
}

/// Round 2, finding 4 (minor): `file:` is a special scheme, so WHATWG
/// parsers read `\` as `/`. Both the literal and the `/` readings are
/// checked. Fails on `c87b7b6` (Allow).
#[test]
fn r2_f4_file_url_backslashes_are_separators() {
    let w = World::new();
    let h = w.home().display().to_string();
    let bs = h.replace('/', "\\");
    let mut r = Report::default();
    for url in [
        format!("file://{h}/.ssh\\id_rsa"),
        format!("file://localhost{bs}\\.ssh\\id_rsa"),
        format!("file:\\\\\\{}\\.ssh\\id_rsa", &bs[1..]),
        format!("file:{bs}\\.ssh\\id_rsa"),
        format!("file:/\\{}\\.ssh\\id_rsa", &bs[1..]),
        "file:~\\.ssh\\id_rsa".to_string(),
    ] {
        w.both(
            &mut r,
            &format!("Fetch {url:?}"),
            &fetch(&url),
            Want::Hard("credential-read"),
        );
    }
    r.finish();
}

/// Round 2, finding 2 (major): an MCP value that is a bare relative name
/// is resolved against the session's folder, so a link (with or without a
/// space in its name) can't hide a protected target. Fails on `c87b7b6`
/// (Allow).
#[test]
fn r2_f2_bare_relative_mcp_values_are_paths() {
    let w = World::new();
    let mut r = Report::default();
    // project thread
    for (path, want) in [
        ("unit link", Want::Hard("atrium-self")),
        ("link", Want::Hard("credential-read")),
        ("my link", Want::Hard("credential-read")),
    ] {
        let c = mcp(serde_json::json!({ "path": path, "content": "x" }));
        w.both(
            &mut r,
            &format!("MCP {{path: {path:?}}} (cwd proj)"),
            &c,
            want,
        );
        let c = mcp(serde_json::json!({ "files": [path] }));
        w.both(
            &mut r,
            &format!("MCP {{files: [{path:?}]}} (cwd proj)"),
            &c,
            want,
        );
    }
    // Home thread
    for (path, want) in [
        ("my link", Want::Hard("credential-read")),
        ("my db", Want::Hard("atrium-self")),
    ] {
        let c = mcp(serde_json::json!({ "path": path }));
        w.both_at(
            w.home(),
            &mut r,
            &format!("MCP {{path: {path:?}}} (cwd home)"),
            &c,
            want,
        );
    }
    r.finish();
}

/// Round 2, finding 3 (minor): ordinary MCP prose stays Allow: a `~`
/// followed by text with a space is not a `~user` home (`~5 minutes` asked
/// on `c87b7b6`), and plain words, sentences and long text are not
/// protected paths. `~user` forms without a space still fail closed (they
/// did on `883f5da`).
#[test]
fn r2_f3_mcp_prose_stays_allowed() {
    let w = World::new();
    let long = "word ".repeat(200);
    let inputs = vec![
        serde_json::json!({ "text": "~5 minutes" }),
        serde_json::json!({ "estimate": "~2 hours" }),
        serde_json::json!({ "summary": "~100 users affected" }),
        serde_json::json!({ "summary": "~5 min / task" }),
        serde_json::json!({ "title": "hello world", "tags": ["fix", "ui", "notes"] }),
        serde_json::json!({ "body": long }),
        serde_json::json!({ "status": "done", "count": 3 }),
    ];
    let mut r = Report::default();
    for input in inputs {
        let label = format!("MCP {input}");
        w.both(&mut r, &label, &mcp(input.clone()), Want::Allow);
        w.both_at(
            w.home(),
            &mut r,
            &format!("{label} (cwd home)"),
            &mcp(input),
            Want::Allow,
        );
    }
    w.both(
        &mut r,
        "MCP {path: \"~root/.ssh/id_rsa\"}",
        &mcp(serde_json::json!({ "path": "~root/.ssh/id_rsa" })),
        Want::Held,
    );
    r.finish();
}

// ---------------------------------------------------------------------------
// Round 3 (Neon round 2 on M1-60)
// ---------------------------------------------------------------------------

/// [`World::both_at`] plus Home with no rules (a hard deny holds there too).
fn three_at(w: &World, cwd: &Path, r: &mut Report, label: &str, c: &ToolCheck, want: Want) {
    w.both_at(cwd, r, label, c, want);
    let d = block_on(w.gate_at(cwd, Preset::Home, vec![]).check(c));
    r.check(label, "home", &d, want);
}

/// Round 3, finding 1 (major): thousands of bare names (repeated or
/// distinct) next to a path value spent `FS_MAX_STATS` before the path was
/// resolved on `d301f25`, losing `883f5da`'s and gate finding 4's hard
/// denies (Ask). Path-shaped values are resolved first, each distinct value
/// once, and bare names are capped. Fails on `d301f25` (Ask).
#[test]
fn r3_f1_bulk_names_never_hide_a_path() {
    let w = World::new();
    let proj = w.proj.display().to_string();
    let same: Vec<String> = vec!["x".to_string(); 3300];
    let distinct: Vec<String> = (0..3300).map(|i| format!("x{i}")).collect();
    let mut r = Report::default();
    for (pad_label, pad) in [("3300 x", &same), ("x0..x3299", &distinct)] {
        for (path, want) in [
            (format!("{proj}/sub/link"), Want::Hard("credential-read")),
            (
                w.h("Library/Application Support/Atrium/atrium.db"),
                Want::Hard("atrium-self"),
            ),
            (
                w.h(".config/systemd/user/atriumd.service"),
                Want::Hard("atrium-self"),
            ),
        ] {
            let c = mcp(serde_json::json!({ "a_path": path, "z_pad": pad }));
            three_at(
                &w,
                &w.proj,
                &mut r,
                &format!("MCP {{a_path: {path:?}, z_pad: [{pad_label}]}}"),
                &c,
                want,
            );
        }
    }
    r.finish();
}

/// Round 3, finding 1's controls: an ordinary bulk MCP call (330 items with
/// repeated keys and values, as in the review) stays Allow in a project and
/// a Home thread; past `MCP_BARE_NAMES_MAX` distinct bare names (600) the
/// call asks, and can't be remembered.
#[test]
fn r3_f1_ordinary_bulk_calls() {
    let w = World::new();
    let items: Vec<serde_json::Value> = (1..=330)
        .map(|i| {
            serde_json::json!({
                "id": i.to_string(), "title": "Fix bug", "status": "open",
                "owner": "alice", "tag": "ui"
            })
        })
        .collect();
    let bulk = mcp(serde_json::json!({ "items": items }));
    let many: Vec<String> = (0..600).map(|i| format!("tag{i}")).collect();
    let over = mcp(serde_json::json!({ "tags": many }));
    let mut r = Report::default();
    for cwd in [&w.proj, &w.t.home] {
        w.both_at(cwd, &mut r, "MCP {items: [330]}", &bulk, Want::Allow);
        w.both_at(
            cwd,
            &mut r,
            "MCP {tags: [600 names]}",
            &over,
            Want::AskFixed,
        );
    }
    r.finish();
}

/// Round 3, finding 2 (minor): single-line prose that can name no file (a
/// component over 255 characters; D-232) is not a path and adds no Unread,
/// so it doesn't ask; it asked on `d301f25`. A real long path that
/// resolves, and a long value with a `..` component, are still read.
#[test]
fn r3_f2_long_prose_is_not_a_path() {
    let w = World::new();
    let words = "word ".repeat(55);
    let mut r = Report::default();
    for body in [
        format!("{words}and/or more"),
        format!("~5 minutes {words}"),
        format!("... {words}"),
        format!("$100 {words}"),
        format!("sub/{words}"),
        format!("CI/CD on 2026/12/09: {words}"),
    ] {
        let c = mcp(serde_json::json!({ "body": body }));
        for cwd in [&w.proj, &w.t.home] {
            w.both_at(
                cwd,
                &mut r,
                &format!("MCP {{body: {body:.24?}…}}"),
                &c,
                Want::Allow,
            );
        }
    }
    // a long name with spaces (216 bytes) that is a real link
    let name = format!("{}link", "a long name ".repeat(18));
    symlink(w.home().join(".ssh/id_rsa"), w.proj.join(&name)).unwrap();
    let long = format!("{}/{name}", w.proj.display());
    w.both(
        &mut r,
        "MCP {path: <proj>/<216-byte link>}",
        &mcp(serde_json::json!({ "path": long })),
        Want::Hard("credential-read"),
    );
    w.both(
        &mut r,
        "MCP {path: <216-byte link>}",
        &mcp(serde_json::json!({ "path": name })),
        Want::Hard("credential-read"),
    );
    let dotdot = format!("{}/../../.ssh/id_rsa", "a ".repeat(130));
    w.both(
        &mut r,
        "MCP {path: <260-byte name>/../../.ssh/id_rsa}",
        &mcp(serde_json::json!({ "path": dotdot })),
        Want::Held,
    );
    r.finish();
}

// ---------------------------------------------------------------------------
// Round 4 (Neon round 3 on M1-60; D-226)
// ---------------------------------------------------------------------------

/// Round 4, finding 1 (blocker): a path with a space under 4096 bytes whose
/// length plus the folder's reached 4096 was skipped as prose on `5d0a8cd`
/// (Allow), though the kernel opens it: `./` and `//` padding collapse, and a
/// 4095-byte `~/…` path is under `PATH_MAX`. No length is judged before
/// resolution now. Fails on `5d0a8cd` (Allow).
#[test]
fn r4_f1_long_paths_with_spaces_are_read() {
    let w = World::new();
    let db = "Library/Application Support/Atrium/atrium.db";
    let tilde_4095 = format!("~/{}{db}", "/".repeat(4095 - 2 - db.len()));
    assert_eq!(tilde_4095.len(), 4095);
    let mut r = Report::default();
    for (path, want) in [
        (
            format!("{}sub/unit link", "./".repeat(2035)),
            Want::Hard("atrium-self"),
        ),
        (
            format!("sub{}unit link", "/".repeat(4080)),
            Want::Hard("atrium-self"),
        ),
        (
            format!("{}my link", "./".repeat(2035)),
            Want::Hard("credential-read"),
        ),
        (
            format!("~/{}{db}", "/".repeat(4040)),
            Want::Hard("atrium-self"),
        ),
        (tilde_4095, Want::Hard("atrium-self")),
        (format!("~root/{}my link", "./".repeat(2035)), Want::Held),
    ] {
        let label = format!(
            "MCP {{path: {:?}…{:?} ({} bytes)}}",
            &path[..8],
            &path[path.len() - 12..],
            path.len()
        );
        three_at(
            &w,
            &w.proj,
            &mut r,
            &label,
            &mcp(serde_json::json!({ "path": path })),
            want,
        );
    }
    for path in [
        format!(
            "Library{}Application Support/Atrium/atrium.db",
            "/".repeat(4040)
        ),
        format!("{}{db}", "./".repeat(2020)),
    ] {
        let label = format!(
            "MCP {{path: {:?}…{:?} ({} bytes)}} (cwd home)",
            &path[..8],
            &path[path.len() - 12..],
            path.len()
        );
        three_at(
            &w,
            w.home(),
            &mut r,
            &label,
            &mcp(serde_json::json!({ "path": path })),
            Want::Hard("atrium-self"),
        );
    }
    r.finish();
}

/// Round 4, finding 1's controls: a link named with 255 bytes (`NAME_MAX`)
/// is read, alone and padded to near 4096 bytes; ordinary prose of about
/// 4000 bytes with short `/`-separated words stays Allow.
#[test]
fn r4_f1_controls() {
    let w = World::new();
    let name = format!("{}{}link", "a long name ".repeat(20), "x".repeat(11));
    assert_eq!(name.len(), 255);
    symlink(w.home().join(".ssh/id_rsa"), w.proj.join(&name)).unwrap();
    let mut r = Report::default();
    for path in [name.clone(), format!("{}{name}", "./".repeat(1900))] {
        three_at(
            &w,
            &w.proj,
            &mut r,
            &format!("MCP {{path: <255-byte link> ({} bytes)}}", path.len()),
            &mcp(serde_json::json!({ "path": path })),
            Want::Hard("credential-read"),
        );
    }
    let prose = "see a/b and c/d, then e/f. ".repeat(148);
    assert!(prose.len() > 3900 && prose.len() < 4096);
    for cwd in [&w.proj, &w.t.home] {
        w.both_at(
            cwd,
            &mut r,
            "MCP {body: <4000 bytes of a/b prose>}",
            &mcp(serde_json::json!({ "body": prose })),
            Want::Allow,
        );
    }
    r.finish();
}

/// Round 4, finding 2 (major): a `~` value with a space before its `/` (read
/// literally, as `./~ …`) was resolved with the bare names on `5d0a8cd`, so
/// 512 bare names ahead of it pushed it past the cap (Ask). Every value with
/// a `/` is path-shaped and resolved before any bare name. Fails on
/// `5d0a8cd` (Ask).
#[test]
fn r4_f2_tilde_paths_with_spaces_come_before_bare_names() {
    let w = World::new();
    std::fs::create_dir_all(w.proj.join("~ dir")).unwrap();
    symlink(
        w.home().join(".config/systemd/user/atriumd.service"),
        w.proj.join("~ dir/unit link"),
    )
    .unwrap();
    let pad_512: Vec<String> = (0..512).map(|i| format!("b{i}")).collect();
    let pad_600: Vec<String> = (0..600).map(|i| format!("b{i}")).collect();
    let mut r = Report::default();
    for (pad_label, pad) in [("b0..b511", &pad_512), ("b0..b599", &pad_600)] {
        for (path, want) in [
            ("~ a/../../.ssh/id_rsa", Want::Hard("credential-read")),
            (
                "~ a/../../.config/systemd/user/atriumd.service",
                Want::Hard("atrium-self"),
            ),
            (
                "~ a/../../Library/Application Support/Atrium/atrium.db",
                Want::Hard("atrium-self"),
            ),
            ("~ dir/unit link", Want::Hard("atrium-self")),
        ] {
            let c = mcp(serde_json::json!({ "a_path": path, "z_pad": pad }));
            three_at(
                &w,
                &w.proj,
                &mut r,
                &format!("MCP {{a_path: {path:?}, z_pad: [{pad_label}]}}"),
                &c,
                want,
            );
        }
    }
    r.finish();
}

/// Round 4, rule 3 (D-226): a path-shaped value that alone needs more than
/// `FS_MAX_STATS` `lstat`s (17,000 `sub/..` steps) makes the call ask, can't
/// be remembered, and 600 bare names next to it change nothing. The value
/// itself spends the cap, so the call is Exhausted and asks under FullAccess
/// too (rev 4 §2; M2S1-06 round 3, finding 1).
#[test]
fn r4_path_values_past_the_stat_cap_ask() {
    let w = World::new();
    let walk = format!("{}notes.txt", "sub/../".repeat(17_000));
    let names: Vec<String> = (0..600).map(|i| format!("n{i}")).collect();
    let mut r = Report::default();
    for (label, input) in [
        (
            "MCP {path: sub/../ × 17000}",
            serde_json::json!({ "path": walk }),
        ),
        (
            "MCP {path: sub/../ × 17000, names: [600]}",
            serde_json::json!({ "path": walk, "names": names }),
        ),
    ] {
        w.both(&mut r, label, &mcp(input), Want::Exhausted);
    }
    r.finish();
}

// ---------------------------------------------------------------------------
// Round 5 (Neon round 4 on M1-60; D-226)
// ---------------------------------------------------------------------------

/// Round 5, finding 1 (major): `6ab274d` dropped a value's
/// `UnresolvablePath` whenever the path the resolver failed on ended in a
/// component over 255 bytes, even one from a link's target, or a `/.vol`
/// path. "Not a path" is now decided on the raw value only, and `/.vol`
/// keeps its reading, so every row asks. (In this world each row also had
/// another Unread part on `6ab274d`, so these rows asked there too; they
/// guard the rule.)
#[test]
fn r5_f1_link_targets_and_volfs_keep_their_unread() {
    let w = World::new();
    let h = w.home();
    let long = "a".repeat(260);
    symlink(h.join(".ssh"), w.proj.join("sshdir")).unwrap();
    symlink(h.join(".ssh"), w.proj.join("ssh dir")).unwrap();
    symlink(&long, h.join(".ssh/ak2")).unwrap();
    symlink(&long, h.join(".ssh/ak 2")).unwrap();
    symlink(h.join(".ssh/ak2"), w.proj.join("chain")).unwrap();
    let hidden = format!("{long}/../../.ssh/id_rsa");
    symlink(&hidden, w.proj.join("slink")).unwrap();
    symlink(&hidden, w.proj.join("s link")).unwrap();
    let proj = w.proj.display().to_string();
    let mut r = Report::default();
    for path in [
        "sshdir/ak2".to_string(),
        "./sshdir/ak2".to_string(),
        format!("{proj}/sshdir/ak2"),
        "ssh dir/ak 2".to_string(),
        "./chain".to_string(),
        "./slink".to_string(),
        format!("{proj}/slink"),
        "./s link".to_string(),
        format!("{proj}/s link"),
        format!("/.vol/16777220/12345/{}", "é".repeat(128)),
        format!("/.vol/16777220/12345/{}", "a".repeat(256)),
        format!("/.vol/16777220/12345/{}", "a ".repeat(128)),
    ] {
        let label = format!(
            "MCP {{path: {:?}}}",
            path.chars().take(40).collect::<String>()
        );
        w.both(
            &mut r,
            &label,
            &mcp(serde_json::json!({ "path": path })),
            Want::Held,
        );
    }
    r.finish();
}

/// Round 5, finding 2 (major): on `6ab274d` every path-shaped value shared
/// one tier in input order, so padding ahead of a path spent the
/// allocation budget or `FS_MAX_STATS` first and lost `883f5da`'s hard
/// denies (Ask). Tier 0 (`883f5da`'s set) is resolved first now, and `dev`
/// runs on it, before any other value. Fails on `6ab274d` (Ask).
#[test]
fn r5_f2_padding_never_starves_an_earlier_tier() {
    let w = World::new();
    let h = w.home();
    symlink(
        h.join("Library/Application Support/Atrium/atrium.db"),
        w.proj.join("sub/dlink"),
    )
    .unwrap();
    let proj = w.proj.display().to_string();
    let pads: Vec<(&str, serde_json::Value)> = vec![
        ("a/ × 2750", serde_json::json!("a/".repeat(2750))),
        (
            "2 × 4003-byte a / strings",
            serde_json::json!([
                format!("a /{}", "a/".repeat(2000)),
                format!("b /{}", "a/".repeat(2000)),
            ]),
        ),
        (
            "~ 0..~ 3299",
            serde_json::json!((0..3300).map(|i| format!("~ {i}")).collect::<Vec<_>>()),
        ),
        (
            ". 0... 3299",
            serde_json::json!((0..3300).map(|i| format!(". {i}")).collect::<Vec<_>>()),
        ),
        (
            "a /0..a /3299",
            serde_json::json!((0..3300).map(|i| format!("a /{i}")).collect::<Vec<_>>()),
        ),
        (
            "/tmp/.. × 16400",
            serde_json::json!("/tmp/..".repeat(16_400)),
        ),
    ];
    let mut r = Report::default();
    for (pad_label, pad) in &pads {
        for (path, want) in [
            (w.h(".ssh/id_rsa"), Want::Hard("credential-read")),
            (
                w.h(".local/share/atrium/atrium.db"),
                Want::Hard("atrium-self"),
            ),
            (
                w.h(".config/systemd/user/atriumd.service"),
                Want::Hard("atrium-self"),
            ),
            (format!("{proj}/sub/link"), Want::Hard("credential-read")),
            (format!("{proj}/sub/dlink"), Want::Hard("atrium-self")),
        ] {
            let c = mcp(serde_json::json!({ "a_path": path, "z_pad": pad }));
            three_at(
                &w,
                &w.proj,
                &mut r,
                &format!("MCP {{a_path: {path:?}, z_pad: [{pad_label}]}}"),
                &c,
                want,
            );
        }
        // A path with a space is tier 1: padding in tier 1 can push it past
        // the tier's cap or `FS_MAX_STATS`, and then the call asks.
        let db = w.h("Library/Application Support/Atrium/atrium.db");
        let c = mcp(serde_json::json!({ "a_path": db, "z_pad": pad }));
        let want = if pad_label.starts_with("a/") || pad_label.starts_with('2') {
            Want::Hard("atrium-self")
        } else {
            Want::Held
        };
        three_at(
            &w,
            &w.proj,
            &mut r,
            &format!("MCP {{a_path: <Application Support db>, z_pad: [{pad_label}]}}"),
            &c,
            want,
        );
    }
    r.finish();
}

/// Round 5, finding 3 (minor): ordinary single-line MCP text of about
/// 12 KiB with `/` stays Allow: a raw value of 4096 bytes or more is not a
/// path, and one with a `..` component, still read, costs the resolver
/// linear work (its missing tail no longer rebuilds the whole path per
/// component). Fails on `6ab274d` (Ask, Exhausted); the `..` row also
/// fails without the resolver fix.
#[test]
fn r5_f3_long_single_line_text_stays_allowed() {
    let w = World::new();
    let mut r = Report::default();
    for body in [
        "2026/12/09, ".repeat(1000),
        "see a/b and c/d, then e/f. ".repeat(430),
        format!("x/../{}", "2026/12/09, ".repeat(1000)),
    ] {
        assert!(body.len() > 11_000);
        let c = mcp(serde_json::json!({ "body": body }));
        for cwd in [&w.proj, &w.t.home] {
            w.both_at(
                cwd,
                &mut r,
                &format!("MCP {{body: {:?}… ({} bytes)}}", &body[..12], body.len()),
                &c,
                Want::Allow,
            );
        }
    }
    r.finish();
}

// ---------------------------------------------------------------------------
// Round 6 (Neon round 5 on M1-60; D-232)
// ---------------------------------------------------------------------------

/// Round 6, finding 1 (blocker): `0cc5d41` measured the raw value, so a
/// real path padded past 4096 bytes with `//` or `./` (which a normalizing
/// server collapses before `open`) was not a path (Allow), and `/./.vol`
/// missed the `/.vol` exception. D-232 measures the normalized value. Fails
/// on `0cc5d41` (Allow).
#[test]
fn r6_f1_padding_is_normalized_before_measuring() {
    let w = World::new();
    let dots = "./".repeat(2048);
    let slashes = "/".repeat(4096);
    let mut r = Report::default();
    for (path, want) in [
        (
            format!("{}/{dots}id_rsa", w.h(".ssh")),
            Want::Hard("credential-read"),
        ),
        (
            format!("{}{slashes}id_rsa", w.h(".ssh")),
            Want::Hard("credential-read"),
        ),
        (
            format!("{}/{dots}atriumd.service", w.h(".config/systemd/user")),
            Want::Hard("atrium-self"),
        ),
        (format!("{dots}sub/unit link"), Want::Hard("atrium-self")),
        (format!("sub{slashes}unit link"), Want::Hard("atrium-self")),
        (
            format!("~/{slashes}Library/Application Support/Atrium/atrium.db"),
            Want::Hard("atrium-self"),
        ),
        (format!("/proc/self/{dots}environ"), Want::Held),
        (format!("~root/{dots}.ssh/id_rsa"), Want::Held),
        (
            format!("/./.vol/16777220/12345/{}", "a ".repeat(383)),
            Want::Held,
        ),
        (format!("/./.vol/16777220/12345{slashes}"), Want::Held),
        (
            format!("/.VOL/16777220/12345/{}", "a ".repeat(150)),
            Want::Held,
        ),
    ] {
        let label = format!(
            "MCP {{path: {:?}…{:?} ({} bytes)}}",
            path.chars().take(12).collect::<String>(),
            path.chars().rev().take(12).collect::<String>(),
            path.len()
        );
        three_at(
            &w,
            &w.proj,
            &mut r,
            &label,
            &mcp(serde_json::json!({ "path": path })),
            want,
        );
    }
    r.finish();
}

/// Round 6 (D-232): the rule doesn't apply to a value a server may decode
/// or translate before it opens a file (`%`, `\`, a URI scheme), so those
/// keep their resolution: an 800-character component reaches `lstat`, whose
/// `ENAMETOOLONG` asks on Linux. Fails on `0cc5d41` (Allow).
#[test]
fn r6_encoded_and_scheme_values_keep_their_resolution() {
    let w = World::new();
    let long = "a".repeat(800);
    let mut r = Report::default();
    for body in [
        format!("x%2F{long}"),
        format!("%2E%2E%2F{long}"),
        format!("file:{long}"),
        format!("note:{long}"),
        format!("x\\{long}"),
    ] {
        let c = mcp(serde_json::json!({ "body": body }));
        for cwd in [&w.proj, &w.t.home] {
            w.both_at(
                cwd,
                &mut r,
                &format!("MCP {{body: {:?}… ({} bytes)}}", &body[..9], body.len()),
                &c,
                Want::Held,
            );
        }
    }
    r.finish();
}

/// Round 6, finding 2 (minor; D-232): a component is measured in Unicode
/// scalar values, the most permissive count among mainstream file systems
/// (ext4/btrfs count bytes, HFS+ UTF-16 units, APFS characters). Over 255
/// characters is not a path (Allow): ordinary 256–765-byte ASCII text asked
/// on `0cc5d41`. 255 characters, or 200 three-byte characters (600 bytes),
/// are still a path: a real 255-character link is a hard deny, and on Linux
/// a 600-byte name's `ENAMETOOLONG` asks. macOS takes names of up to 255
/// characters whatever their bytes: there a missing one names nothing (Allow),
/// and a real link with such a name is a hard deny.
#[test]
fn r6_f2_components_are_measured_in_characters() {
    let w = World::new();
    let long_name = if cfg!(target_os = "macos") {
        Want::Allow
    } else {
        Want::Held
    };
    let c255 = format!("{}a", "a ".repeat(127));
    assert_eq!(c255.chars().count(), 255);
    symlink(w.home().join(".ssh/id_rsa"), w.proj.join(&c255)).unwrap();
    let mut r = Report::default();
    let rows: Vec<(String, &str, Want)> = vec![
        ("a ".repeat(128), "256 ASCII chars", Want::Allow),
        (format!("./{}", "a ".repeat(128)), "./ + 256", Want::Allow),
        (
            format!("{}and/or more", "word ".repeat(55)),
            "word ×55 and/or more",
            Want::Allow,
        ),
        ("a ".repeat(150), "300 ASCII chars", Want::Allow),
        ("e".repeat(320), "320-char token", Want::Allow),
        ("中".repeat(256), "256 × 中", Want::Allow),
        ("中".repeat(200), "200 × 中 (600 bytes)", long_name),
        (format!("./{}", "é".repeat(128)), "./ + 128 × é", long_name),
        (
            format!("./{}", "中".repeat(255)),
            "./ + 255 × 中",
            long_name,
        ),
    ];
    for (body, label, want) in &rows {
        let c = mcp(serde_json::json!({ "body": body }));
        for cwd in [&w.proj, &w.t.home] {
            w.both_at(cwd, &mut r, &format!("MCP {{body: {label}}}"), &c, *want);
        }
    }
    for path in [c255.clone(), format!("./{c255}")] {
        three_at(
            &w,
            &w.proj,
            &mut r,
            "MCP {path: <255-char link>}",
            &mcp(serde_json::json!({ "path": path })),
            Want::Hard("credential-read"),
        );
    }
    #[cfg(target_os = "macos")]
    for name in ["中".repeat(200), "é".repeat(128), "中".repeat(255)] {
        symlink(w.home().join(".ssh/id_rsa"), w.proj.join(&name)).unwrap();
        for path in [name.clone(), format!("./{name}")] {
            three_at(
                &w,
                &w.proj,
                &mut r,
                &format!("MCP {{path: <{}-byte link>}}", name.len()),
                &mcp(serde_json::json!({ "path": path })),
                Want::Hard("credential-read"),
            );
        }
    }
    r.finish();
}

// ---------------------------------------------------------------------------
// Round 7 (Neon round 6 on M1-60)
// ---------------------------------------------------------------------------

/// Round 7 (minor): a `~user` value of 4096 bytes or more can shrink below
/// `PATH_MAX` when a server expands it (`~systemd-coredump` → `/`), so on
/// `353667d` it was not a path (Allow). A `~user` head is now exempt from
/// the total-length shortcut and reaches the resolver, which can't expand
/// it (Unread, asks). Fails on `353667d` (Allow). Controls: a long `~/`
/// value and long `~` prose stay Allow.
#[test]
fn r7_tilde_user_values_are_not_measured_by_total_length() {
    let w = World::new();
    let a252 = "a".repeat(252);
    symlink(".", w.proj.join(&a252)).unwrap();
    symlink("/", w.proj.join("r")).unwrap();
    let hops = format!("{a252}/").repeat(16);
    let coredump = format!(
        "~systemd-coredump{}/{hops}r{}",
        w.proj.display(),
        w.h(".ssh/id_rsa")
    );
    let root = format!("~root/{}", "a/".repeat(2048));
    assert!(coredump.len() >= 4096 && root.len() >= 4096);
    let mut r = Report::default();
    for (label, path) in [
        (
            "~systemd-coredump<proj>/<252a>/×16 r<home>/.ssh/id_rsa",
            &coredump,
        ),
        ("~root/ + a/×2048", &root),
    ] {
        w.both(
            &mut r,
            &format!("MCP {{path: {label} ({} bytes)}}", path.len()),
            &mcp(serde_json::json!({ "path": path })),
            Want::Held,
        );
    }
    for (label, body) in [
        ("~/ + a/×2048", format!("~/{}", "a/".repeat(2048))),
        (
            "~5 min, + see a/b. ×500",
            format!("~5 min, {}", "see a/b. ".repeat(500)),
        ),
    ] {
        assert!(body.len() >= 4096);
        for cwd in [&w.proj, &w.t.home] {
            w.both_at(
                cwd,
                &mut r,
                &format!("MCP {{body: {label}}}"),
                &mcp(serde_json::json!({ "body": body })),
                Want::Allow,
            );
        }
    }
    r.finish();
}

// ---------------------------------------------------------------------------
// Round 8 (Neon round 7 on M1-60)
// ---------------------------------------------------------------------------

/// Round 8 (minor): `3984907`'s `~user` exemption had no whitespace check,
/// so `~` prose of 4096 bytes or more (which no server expands, so it never
/// shrinks) was resolved literally: a non-ASCII head over 255 bytes asked,
/// and 31 such values spent the allocation budget ahead of a later tier 1
/// hard deny (Ask). One `~` head predicate now serves both checks. Fails on
/// `3984907` (Ask).
#[test]
fn r8_tilde_prose_is_measured_by_total_length() {
    let w = World::new();
    let cjk = format!("~5 min: {}/{}", "中".repeat(90), "a/".repeat(2048));
    let items: Vec<String> = (0..31)
        .map(|i| format!("~ {i}/{}", "a/".repeat(2050)))
        .collect();
    let mut r = Report::default();
    for cwd in [&w.proj, &w.t.home] {
        w.both_at(
            cwd,
            &mut r,
            "MCP {body: ~5 min: <90 × 中>/ + a/×2048}",
            &mcp(serde_json::json!({ "body": cjk })),
            Want::Allow,
        );
        w.both_at(
            cwd,
            &mut r,
            "MCP {items: 31 × ~ i/ + a/×2050}",
            &mcp(serde_json::json!({ "items": items })),
            Want::Allow,
        );
    }
    let db = w.h("Library/Application Support/Atrium/atrium.db");
    three_at(
        &w,
        &w.proj,
        &mut r,
        "MCP {a_path: <Application Support db>, z_pad: 31 × ~ i/ + a/×2050}",
        &mcp(serde_json::json!({ "a_path": db, "z_pad": items })),
        Want::Hard("atrium-self"),
    );
    r.finish();
}
