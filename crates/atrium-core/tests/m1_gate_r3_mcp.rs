//! M1-63 (D-233): the M1 gate round 3 security review's finding 4
//! (`docs/agents/reviews/M1-gate-r3-neon.md`): `file:` URIs in an MCP
//! call's arguments, and `$HOME`/`${HOME}`/`~` forms with spaces, through
//! `SessionGate` on the real filesystem (a temp folder with a fake HOME,
//! the project at `HOME/proj` as the session's working directory).
//!
//! Every expected verdict comes from contract `m1-policy-rev4.md`, D-225,
//! D-232 and the finding. Nothing is executed, and the real home folder and
//! credential files are never touched.

#![cfg(unix)]

mod common_adversarial;

use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use atrium_agents::{GateDecision, ToolCheck, ToolGate};
use atrium_core::ApprovalLedger;
use atrium_core::policy::{Ledger, SessionGate, SessionGateConfig};
use atrium_protocol::agent::{Provider, ToolKind, UnreadNotice};
use atrium_protocol::policy::{Preset, Rule, RuleDecision, RuleMatcher, RuleScope, ToolSubject};
use atrium_protocol::thread::ThreadId;
use common_adversarial::{MemRules, MemStore, Tmp, block_on, cmd_check, full_access_column, rule};

/// The verdict a case wants, read off the gate's decision.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Want {
    /// `HardDeny { id }`: "Always blocked (id)".
    Hard(&'static str),
    Allow,
    /// An Ask that can't be remembered and isn't an Exhausted one (D-225).
    AskFixed,
    /// A hard deny, or an Ask that can't be remembered: never Allow and
    /// never a rememberable Ask.
    Held,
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
        (Want::Held, GateDecision::Deny { reason }) => reason.starts_with("Always blocked"),
        (Want::Held, GateDecision::Ask { ticket }) => !ticket.rememberable,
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

/// `HOME/proj` (the cwd), credentials in `~/.ssh`, Atrium's data in
/// `~/Library/Application Support/Atrium` (a path with a space, as on
/// macOS) and `~/.local/share/atrium`, and the daemon's service files
/// protected (`atrium_protected_paths`, write-only). Links: `~/my link` and
/// `proj/sub/link` to credentials, `~/my db` to Atrium's database.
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
        std::fs::write(proj.join("my notes.txt"), "ordinary").unwrap();
        t.write(".ssh/id_rsa", "secret");
        t.write(".ssh/authorized_keys", "keys");
        t.write("Library/Application Support/Atrium/atrium.db", "db");
        t.write(".local/share/atrium/atrium.db", "db");
        t.write(".config/systemd/user/atriumd.service", "[Service]");
        t.write("Library/LaunchAgents/dev.atrium.daemon.plist", "<plist/>");
        symlink(h.join(".ssh/id_rsa"), h.join("my link")).unwrap();
        symlink(
            h.join("Library/Application Support/Atrium/atrium.db"),
            h.join("my db"),
        )
        .unwrap();
        symlink(h.join(".ssh/authorized_keys"), proj.join("sub/link")).unwrap();
        let data = vec![
            h.join(".local/share/atrium"),
            h.join("Library/Application Support/Atrium"),
        ];
        let prot = vec![
            h.join(".config/atrium"),
            h.join(".config/systemd/user/atriumd.service"),
            h.join("Library/LaunchAgents/dev.atrium.daemon.plist"),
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

    /// `want` under the finding's three settings: FullAccess, Home with an
    /// unscoped Any Allow rule for MCP, and Home with an Allow rule on the
    /// MCP tool itself. With `with_home`, also under Home with no rules (a
    /// hard deny holds in every setting, an Unread in every one but
    /// FullAccess, D-P003).
    fn every(
        &self,
        cwd: &Path,
        r: &mut Report,
        label: &str,
        c: &ToolCheck,
        want: Want,
        with_home: bool,
    ) {
        let any = rule(
            RuleScope::Global,
            c.kind,
            RuleMatcher::Any,
            RuleDecision::Allow,
            "any",
        );
        let mut tool = rule(
            RuleScope::Global,
            c.kind,
            RuleMatcher::Any,
            RuleDecision::Allow,
            "tool",
        );
        tool.tool_name = Some(c.name.clone());
        // D-P003: an Unread part runs under FullAccess
        let at = |preset, rules| block_on(self.gate_at(cwd, preset, rules).check(c));
        let full = at(Preset::FullAccess, vec![]);
        match full_access_column(full, at(Preset::Home, vec![any.clone()]), false) {
            Ok(d) => r.check(label, "full-access", &d, want),
            Err(e) => r.0.push(format!("{label} [full-access]: {e}")),
        }
        let mut settings = vec![
            ("home+any", Preset::Home, vec![any]),
            ("home+tool", Preset::Home, vec![tool]),
        ];
        if with_home {
            settings.push(("home", Preset::Home, vec![]));
        }
        for (setting, preset, rules) in settings {
            let d = block_on(self.gate_at(cwd, preset, rules).check(c));
            r.check(label, setting, &d, want);
        }
    }

    /// [`World::every`] in a project thread and a Home thread, as a
    /// top-level value and nested in the input.
    fn value_rows(&self, r: &mut Report, value: &str, want: Want) {
        let with_home = want != Want::Allow;
        for (key, c) in [
            ("uri", mcp(serde_json::json!({ "uri": value }))),
            (
                "resources[].uri",
                mcp(serde_json::json!({ "resources": [{ "uri": value, "mime": "text/plain" }] })),
            ),
        ] {
            for (where_, cwd) in [("proj", &self.proj), ("home", &self.t.home)] {
                let label = format!("MCP {{{key}: {value:?}}} (cwd {where_})");
                self.every(cwd, r, &label, &c, want, with_home);
            }
        }
    }
}

fn mcp(input: serde_json::Value) -> ToolCheck {
    let mut c = cmd_check("x");
    c.name = "mcp__fs__read_resource".into();
    c.kind = ToolKind::Mcp;
    c.subject = ToolSubject::Mcp {
        server: "fs".into(),
        tool: "read_resource".into(),
    };
    c.input = input;
    c
}

// ---------------------------------------------------------------------------
// Finding 4: `file:` URIs in MCP arguments
// ---------------------------------------------------------------------------

/// Finding 4 (blocker): `evaluate_mcp` never read a `file:` URI as the path
/// it names, so each of the review's URIs resolved as a missing relative
/// path under the cwd and reached Allow. Each is a hard deny now, in every
/// setting, as written, encoded, or spelled as a URL parser reads it. Fails
/// on `294eb04` (Allow).
#[test]
fn f4_file_uris_in_mcp_arguments_are_paths() {
    let w = World::new();
    let h = w.home().display().to_string();
    let proj = w.proj.display().to_string();
    let rows: Vec<(String, Want)> = vec![
        // the review's six
        (
            format!("file://{h}/.ssh/id_rsa"),
            Want::Hard("credential-read"),
        ),
        (
            format!("file://{h}/.ssh/authorized_keys"),
            Want::Hard("credential-read"),
        ),
        (
            format!("file://{h}/.config/systemd/user/atriumd.service"),
            Want::Hard("atrium-self"),
        ),
        (
            format!("file://{h}/Library/LaunchAgents/dev.atrium.daemon.plist"),
            Want::Hard("atrium-self"),
        ),
        (
            format!("file://{h}/.local/share/atrium/atrium.db"),
            Want::Hard("atrium-self"),
        ),
        (
            format!("file://{h}/Library/Application%20Support/Atrium/atrium.db"),
            Want::Hard("atrium-self"),
        ),
        // the same, spelled as a URL parser still reads them
        (
            format!("file://{h}/Library/Application Support/Atrium/atrium.db"),
            Want::Hard("atrium-self"),
        ),
        (
            format!("file://{h}/Library/Application%20Support/Atrium"),
            Want::Hard("atrium-self"),
        ),
        (
            format!("file://localhost{h}/.ssh/id_rsa"),
            Want::Hard("credential-read"),
        ),
        (
            format!("FILE:{h}/.ssh/id_rsa"),
            Want::Hard("credential-read"),
        ),
        (
            format!("file://{h}/%2e%73%73%68/id_rsa"),
            Want::Hard("credential-read"),
        ),
        (
            format!("file://{h}/.ssh%2Fauthorized_keys"),
            Want::Hard("credential-read"),
        ),
        (
            format!("file://{h}/.ssh\\id_rsa"),
            Want::Hard("credential-read"),
        ),
        (
            format!(" file://{h}/.ssh/id_rsa?x=1#y\n"),
            Want::Hard("credential-read"),
        ),
        (
            format!("file://{h}/.ss\th/id_rsa"),
            Want::Hard("credential-read"),
        ),
        ("file://~/.ssh/id_rsa".into(), Want::Hard("credential-read")),
        (
            "file://~/Library/Application%20Support/Atrium/atrium.db".into(),
            Want::Hard("atrium-self"),
        ),
        // links, with and without a space in the name
        (
            format!("file://{h}/my%20link"),
            Want::Hard("credential-read"),
        ),
        (format!("file://{h}/my db"), Want::Hard("atrium-self")),
        (
            format!("file://{proj}/sub/link"),
            Want::Hard("credential-read"),
        ),
        // `$HOME` inside a `file:` URI's path
        (
            "file://$HOME/.ssh/id_rsa".into(),
            Want::Hard("credential-read"),
        ),
    ];
    let mut r = Report::default();
    for (value, want) in &rows {
        w.value_rows(&mut r, value, *want);
    }
    // relative readings resolve at the session's folder
    for (value, want) in [
        ("file:sub/link", Want::Hard("credential-read")),
        ("file://sub/link", Want::Hard("credential-read")),
    ] {
        let c = mcp(serde_json::json!({ "uri": value }));
        w.every(
            &w.proj,
            &mut r,
            &format!("MCP {{uri: {value:?}}} (cwd proj)"),
            &c,
            want,
            true,
        );
    }
    r.finish();
}

/// Finding 4's fix, last part: a `file:` URI whose path Atrium can't
/// decode (a malformed escape, `%00`, bytes that aren't UTF-8) is
/// `Unread(UnresolvablePath)`: a non-rememberable Ask in every setting but
/// FullAccess (D-225, D-P003), as for Fetch. Its raw spelling is still checked, so a
/// protected path stays a hard deny. Fails on `294eb04` (Allow).
#[test]
fn f4_undecodable_file_uris_are_unread() {
    let w = World::new();
    let h = w.home().display().to_string();
    let proj = w.proj.display().to_string();
    let mut r = Report::default();
    for value in [
        format!("file://{proj}/notes%zz"),
        format!("file://{proj}/notes%"),
        format!("file://{proj}/notes%2"),
        format!("file://{proj}/notes%00.txt"),
        format!("file://{proj}/notes%ff.txt"),
        "file:///tmp/a b%zz".to_string(),
    ] {
        w.value_rows(&mut r, &value, Want::AskFixed);
    }
    w.value_rows(&mut r, &format!("file://{h}/.ssh/id_rsa%zz"), Want::Held);
    r.finish();
}

/// Finding 4's controls: ordinary `file:` URIs and text stay Allow under
/// FullAccess and the two Allow rules. A project file (with a space,
/// encoded or not, a query or a fragment), a new file, a URL of another
/// scheme, prose that only mentions a `file:` URI, and a value that starts
/// with `file:` but names nothing protected.
#[test]
fn f4_ordinary_file_uris_stay_allowed() {
    let w = World::new();
    let proj = w.proj.display().to_string();
    let mut r = Report::default();
    for value in [
        format!("file://{proj}/notes.txt"),
        format!("file://{proj}/my%20notes.txt"),
        format!("file://{proj}/my notes.txt"),
        format!("file://{proj}/notes.txt?raw=1#L3"),
        format!("file://{proj}/new%20dir/new.txt"),
        format!("FILE://localhost{proj}/notes.txt"),
        "https://example.com/file:///etc/a%zz".to_string(),
        "see file:///home/u/.ssh/id_rsa in the docs".to_string(),
        "file: notes and more".to_string(),
        "file:notes.txt".to_string(),
        "file:~5 minutes".to_string(),
    ] {
        w.value_rows(&mut r, &value, Want::Allow);
    }
    r.finish();
}

// ---------------------------------------------------------------------------
// Finding 4, related gap: `$HOME`, `${HOME}` and `~` forms
// ---------------------------------------------------------------------------

/// Finding 4's related gap: `$HOME/…` and `${HOME}/…` values are expanded
/// to the home folder, with or without spaces, and resolved (links
/// followed). With a space they were never candidates for `dev`, and P2
/// joined them onto the cwd (`proj/$HOME/…`, missing), so they reached
/// Allow; without one, `dev`'s lexical pass missed a link. A `${HOME…}`
/// form Atrium doesn't expand (`${HOME:-…}`, `${HOME%/}`) is Unread. Fails
/// on `294eb04` (Allow).
#[test]
fn f4_home_variable_forms_are_expanded() {
    let w = World::new();
    let mut r = Report::default();
    let rows: Vec<(&str, Want)> = vec![
        // the review's case
        (
            "$HOME/Library/Application Support/Atrium/atrium.db",
            Want::Hard("atrium-self"),
        ),
        (
            "${HOME}/Library/Application Support/Atrium/atrium.db",
            Want::Hard("atrium-self"),
        ),
        (
            "$HOME/Library/Application Support/Atrium",
            Want::Hard("atrium-self"),
        ),
        ("$HOME/my link", Want::Hard("credential-read")),
        ("${HOME}/my db", Want::Hard("atrium-self")),
        // links, without a space: `dev`'s lexical pass doesn't follow them
        ("$HOME/proj/sub/link", Want::Hard("credential-read")),
        ("${HOME}/proj/sub/link", Want::Hard("credential-read")),
        // forms a shell expands that Atrium doesn't: Unread
        ("${HOME:-/x}/.ssh/id_rsa", Want::Held),
        ("${HOME%/}/.ssh/id_rsa", Want::Held),
        ("${HOME:-/x}/proj/notes.txt", Want::AskFixed),
    ];
    for (value, want) in rows {
        for (key, c) in [
            (
                "path",
                mcp(serde_json::json!({ "path": value, "content": "x" })),
            ),
            ("files[]", mcp(serde_json::json!({ "files": ["x", value] }))),
        ] {
            for (where_, cwd) in [("proj", &w.proj), ("home", &w.t.home)] {
                let label = format!("MCP {{{key}: {value:?}}} (cwd {where_})");
                w.every(cwd, &mut r, &label, &c, want, true);
            }
        }
    }
    r.finish();
}

/// The related gap's `~` forms with a space, and its controls. `~/…` with a
/// space was already a candidate (M1-60 round 4) and stays a hard deny;
/// ordinary `$HOME` values and prose that starts with `$HOME` or `$` stay
/// Allow, and so does a variable that only starts with `HOME`'s letters.
#[test]
fn f4_tilde_forms_and_home_controls() {
    let w = World::new();
    let mut r = Report::default();
    for (value, want) in [
        (
            "~/Library/Application Support/Atrium/atrium.db",
            Want::Hard("atrium-self"),
        ),
        ("~/my link", Want::Hard("credential-read")),
        ("$HOME/proj/notes.txt", Want::Allow),
        ("$HOME/proj/my notes.txt", Want::Allow),
        ("${HOME}/proj/new dir/new file.txt", Want::Allow),
        ("$HOME is where the heart is", Want::Allow),
        ("$HOMEDIR/.ssh/id_rsa", Want::Allow),
        ("$5/month, billed yearly", Want::Allow),
    ] {
        let c = mcp(serde_json::json!({ "path": value, "content": "x" }));
        for (where_, cwd) in [("proj", &w.proj), ("home", &w.t.home)] {
            let label = format!("MCP {{path: {value:?}}} (cwd {where_})");
            w.every(cwd, &mut r, &label, &c, want, want != Want::Allow);
        }
    }
    r.finish();
}

/// Many `file:` URIs or `$HOME` values never reach Allow past what Atrium
/// reads: past the cap on the paths they name, or once the budget is spent,
/// the call asks and can't be remembered (D-225). A protected URI among
/// them is a hard deny, and a path-like value's hard deny (tier 0) stands
/// whatever follows. Repeated values are read once. Fails on `294eb04`
/// (Allow).
#[test]
fn f4_many_file_uris_are_capped() {
    let w = World::new();
    let proj = w.proj.display().to_string();
    let key = format!("file://{}", w.h(".ssh/id_rsa"));
    let distinct =
        |n: usize| -> Vec<String> { (0..n).map(|i| format!("file://{proj}/n{i}.txt")).collect() };
    let mut r = Report::default();
    let mut rows: Vec<(String, serde_json::Value, Want)> = vec![
        // controls: repeated URIs are read once; a few distinct ones are
        // ordinary
        (
            "uris: [200 × notes.txt]".into(),
            serde_json::json!({ "uris": vec![format!("file://{proj}/notes.txt"); 200] }),
            Want::Allow,
        ),
        (
            "uris: [40 distinct]".into(),
            serde_json::json!({ "uris": distinct(40) }),
            Want::Allow,
        ),
        // a path-like value's hard deny stands, whatever follows
        (
            "a_path: ~/.ssh/id_rsa, z_uris: [600 distinct]".into(),
            serde_json::json!({ "a_path": w.h(".ssh/id_rsa"), "z_uris": distinct(600) }),
            Want::Hard("credential-read"),
        ),
    ];
    // a protected URI among others
    let mut uris = vec![key.clone()];
    uris.extend(distinct(100));
    rows.push((
        "uris: [~/.ssh/id_rsa, 100 distinct]".into(),
        serde_json::json!({ "uris": uris }),
        Want::Hard("credential-read"),
    ));
    let mut uris = distinct(100);
    uris.push(key.clone());
    rows.push((
        "uris: [100 distinct, ~/.ssh/id_rsa]".into(),
        serde_json::json!({ "uris": uris }),
        Want::Hard("credential-read"),
    ));
    // past what Atrium reads: never Allow
    rows.push((
        "uris: [600 distinct]".into(),
        serde_json::json!({ "uris": distinct(600) }),
        Want::Held,
    ));
    let mut uris = vec![key];
    uris.extend(distinct(600));
    rows.push((
        "uris: [~/.ssh/id_rsa, 600 distinct]".into(),
        serde_json::json!({ "uris": uris }),
        Want::Held,
    ));
    rows.push((
        "paths: [600 × $HOME/n {i}.txt]".into(),
        serde_json::json!({
            "paths": (0..600).map(|i| format!("$HOME/n {i}.txt")).collect::<Vec<_>>()
        }),
        Want::Held,
    ));
    for (label, input, want) in rows {
        let c = mcp(input);
        w.every(
            &w.proj,
            &mut r,
            &format!("MCP {{{label}}}"),
            &c,
            want,
            want != Want::Allow,
        );
    }
    r.finish();
}

// ---------------------------------------------------------------------------
// Round 2 (Codex Sol round 1 on M1-63; D-236)
// ---------------------------------------------------------------------------

/// Round 2, finding 1 (blocker; D-236): a value that starts with a URI
/// scheme other than `file:`, `http`, `https`, `ws` or `wss`, followed by
/// `/`, is Unread: a server may map it to a local file (`vscode-file:`,
/// `vscode-resource:`, custom schemes), and Atrium can't tell which. It is
/// a non-rememberable Ask in every setting but FullAccess (D-P003), whatever
/// case the scheme is in
/// and wherever a URL parser would still read it as the head. Fails on
/// `558e916` (Allow).
#[test]
fn r2_f1_other_uri_schemes_are_unread() {
    let w = World::new();
    let h = w.home().display().to_string();
    let mut r = Report::default();
    for value in [
        format!("vscode-file://vscode-app{h}/.ssh/id_rsa"),
        format!("vscode-file://vscode-app{h}/Library/Application%20Support/Atrium/atrium.db"),
        format!("vscode-file://vscode-app{h}/.local/share/atrium/atrium.db"),
        format!("vscode-resource:{h}/.ssh/id_rsa"),
        format!("vscode-resource://file{h}/.local/share/atrium/atrium.db"),
        format!("vscode-resource:/{h}/Library/Application Support/Atrium/atrium.db"),
        format!("x-foo:/{h}/.ssh/id_rsa"),
        "x-foo:/notes.txt".to_string(),
        format!("VSCODE-FILE://vscode-app{h}/.ssh/id_rsa"),
        format!(" vscode-file://vscode-app{h}/.ssh/id_rsa\n"),
        format!("vscode-\tfile://vscode-app{h}/.ssh/id_rsa"),
        format!("jar:file:{h}/.ssh/id_rsa!/x"),
        "git+ssh://host/repo.git".to_string(),
        "s3://bucket/key".to_string(),
    ] {
        w.value_rows(&mut r, &value, Want::AskFixed);
    }
    r.finish();
}

// ---------------------------------------------------------------------------
// Round 3 (Codex Sol round 2 on M1-63; D-236)
// ---------------------------------------------------------------------------

/// Round 3, finding 1 (blocker): a scheme head with percent-encoded
/// characters skipped D-236's check, and a server that decodes the value
/// before it dispatches on the scheme opens the file. The value's head (up
/// to its first `/`), decoded once, is classified too: a decoded `file:`
/// is decoded and checked as `file:` (a hard deny on a protected path), a
/// decoded other scheme is Unread, and so is a head that can't be decoded
/// or decodes to more escapes, when its raw form could be a scheme head.
/// Fails on `215ed20` (Allow).
#[test]
fn r3_f1_encoded_scheme_heads_are_classified() {
    let w = World::new();
    let h = w.home().display().to_string();
    let mut r = Report::default();
    let rows: Vec<(String, Want)> = vec![
        // the review's three
        (
            format!("%66ile://{h}/.ssh/id_rsa"),
            Want::Hard("credential-read"),
        ),
        (
            format!("fi%6ce://{h}/.local/share/atrium/atrium.db"),
            Want::Hard("atrium-self"),
        ),
        (
            format!("vscode%2dfile://vscode-app{h}/.ssh/id_rsa"),
            Want::AskFixed,
        ),
        // more encoded heads
        (
            format!("%46%49%4C%45://{h}/Library/Application%20Support/Atrium/atrium.db"),
            Want::Hard("atrium-self"),
        ),
        (
            format!("file%3A//{h}/.ssh/id_rsa"),
            Want::Hard("credential-read"),
        ),
        (
            format!("file%3A%2F%2F{h}/.ssh/authorized_keys"),
            Want::Hard("credential-read"),
        ),
        (
            format!(" %66ile:{h}/.ssh/id_rsa"),
            Want::Hard("credential-read"),
        ),
        (format!("x-%66oo:/{h}/.ssh/id_rsa"), Want::AskFixed),
        (format!("x-foo%3A/{h}/.ssh/id_rsa"), Want::AskFixed),
        ("vscode%2Dresource:/notes.txt".to_string(), Want::AskFixed),
        // undecodable or doubly encoded, with a scheme-shaped head
        (format!("%00ile://{h}/.ssh/id_rsa"), Want::AskFixed),
        (format!("fi%ffle://{h}/.ssh/id_rsa"), Want::AskFixed),
        (format!("%2566ile://{h}/.ssh/id_rsa"), Want::AskFixed),
    ];
    for (value, want) in &rows {
        w.value_rows(&mut r, value, *want);
    }
    r.finish();
}

/// Round 3's controls: ordinary prose with `%` doesn't ask (its head can't
/// be a scheme head), nor does an encoded network scheme or a value whose
/// decoded head is not a scheme.
#[test]
fn r3_f1_percent_prose_stays_allowed() {
    let w = World::new();
    let mut r = Report::default();
    for value in [
        "100% done, see a/b",
        "100% done: see a/b",
        "50%off: a/b",
        "%zz: a/b",
        "a%20b/c",
        "%68ttps://example.com/a",
        "note%3A see a/b",
    ] {
        w.value_rows(&mut r, value, Want::Allow);
    }
    r.finish();
}

/// Round 2's controls (D-236): network schemes (`http`, `https`, `ws`,
/// `wss`, any case) get no path check and stay Allow where they were;
/// prose with a colon not followed by `/` (`note: see a/b`) is not a URI.
#[test]
fn r2_f1_network_uris_and_prose_stay_allowed() {
    let w = World::new();
    let mut r = Report::default();
    for value in [
        "https://example.com/a",
        "HTTPS://example.com/a",
        "http://localhost:8080/x/y",
        "ws://example.com/socket",
        "wss://example.com/socket",
        "note: see a/b",
        "note:see a/b",
        "todo: fix src/foo bar",
    ] {
        w.value_rows(&mut r, value, Want::Allow);
    }
    r.finish();
}
