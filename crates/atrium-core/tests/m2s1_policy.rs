//! M2 stage 1, S1 [D-013] (contract `docs/contracts/m2-stage1.md` §4) and
//! §3.4's workspace rules, through the gate on real folders. rev 4's and
//! D-218's suites stay as they are, but for the FullAccess rows D-P003 moves.

mod common_adversarial;

use std::os::unix::fs::symlink;
use std::path::PathBuf;
use std::sync::Arc;

use atrium_agents::{GateDecision, ToolCheck, ToolGate};
use atrium_core::ApprovalLedger;
use atrium_core::policy::{Ledger, SessionGate, SessionGateConfig};
use atrium_protocol::agent::{ApprovalDecision, Provider, ToolKind, UnreadNotice};
use atrium_protocol::policy::{Preset, Rule, RuleDecision, RuleMatcher, RuleScope, ToolSubject};
use atrium_protocol::thread::ThreadId;
use atrium_protocol::workspace::WorkspaceId;
use common_adversarial::{
    MemRules, MemStore, Tmp, any_allow, block_on, cmd_check, exact, key, paths_check, prefix, rule,
};

/// The presets a workspace thread can have, in the order of S1's columns.
const PRESETS: [Preset; 4] = [
    Preset::Careful,
    Preset::Normal,
    Preset::Trusted,
    Preset::FullAccess,
];

/// A verdict in one word: `Allow`, `Ask`, `Unread` (an Ask with the Unread
/// notice, never remembered), `Exhausted`, `Deny` or `Hard`.
fn word(d: &GateDecision) -> &'static str {
    match d {
        GateDecision::Allow => "Allow",
        GateDecision::Ask { ticket } => match (ticket.unread, ticket.rememberable) {
            (None, _) => "Ask",
            (Some(UnreadNotice::Unread), false) => "Unread",
            (Some(UnreadNotice::Exhausted), false) => "Exhausted",
            (Some(_), true) => panic!("an unread call offered to be remembered"),
        },
        GateDecision::Deny { reason } if reason.starts_with("Always blocked") => "Hard",
        GateDecision::Deny { .. } => "Deny",
    }
}

/// S1's rows, over [`PRESETS`].
const READS: [&str; 4] = ["Allow"; 4];
const CONTAINED: [&str; 4] = ["Ask", "Allow", "Allow", "Allow"];
const OTHER: [&str; 4] = ["Ask", "Ask", "Allow", "Allow"];
const STORE: [&str; 4] = ["Ask", "Ask", "Ask", "Allow"];
const UNREAD: [&str; 4] = ["Unread", "Unread", "Unread", "Allow"];
const HARD: [&str; 4] = ["Hard"; 4];

/// A thread's place: its folder, its git folders and its workspace.
#[derive(Clone)]
struct Place {
    folder: Option<PathBuf>,
    git_dirs: Vec<PathBuf>,
    workspace: Option<WorkspaceId>,
    cwd: PathBuf,
}

/// `~/code/app` (a main worktree) with a linked worktree outside home, at
/// `ROOT/wt/app`, whose git folder is inside the main one's.
struct World {
    t: Tmp,
    app: PathBuf,
    wt: PathBuf,
}

impl World {
    fn new() -> Self {
        let t = Tmp::new();
        for rel in [
            ".ssh/id_rsa",
            ".zsh_history",
            "other/b.rs",
            "code/app/src/a.rs",
            "code/app/src/b.rs",
            "code/app/sub/.git/HEAD",
            "code/app/.git/config",
            "code/app/.git/worktrees/app/HEAD",
            "code/app/meta/store/config",
            "code/app2/a.rs",
        ] {
            t.write(rel, "text");
        }
        let app = t.home.join("code/app");
        let wt = t.root.join("wt/app");
        std::fs::create_dir_all(wt.join("src")).unwrap();
        std::fs::write(wt.join("src/a.rs"), "text").unwrap();
        std::fs::write(wt.join(".git"), "gitdir: elsewhere").unwrap();
        // out of the folder, and into it
        symlink(t.home.join("other"), app.join("out")).unwrap();
        symlink(app.join("src"), t.home.join("other/in")).unwrap();
        symlink(app.join(".git"), app.join("gitlink")).unwrap();
        Self { t, app, wt }
    }

    fn main(&self) -> Place {
        Place {
            folder: Some(self.app.clone()),
            git_dirs: vec![self.app.join(".git")],
            workspace: Some(WorkspaceId("ws-1".into())),
            cwd: self.app.clone(),
        }
    }

    fn linked(&self) -> Place {
        Place {
            folder: Some(self.wt.clone()),
            git_dirs: vec![self.app.join(".git/worktrees/app"), self.app.join(".git")],
            workspace: Some(WorkspaceId("ws-1".into())),
            cwd: self.wt.clone(),
        }
    }

    fn home_thread(&self) -> Place {
        Place {
            folder: None,
            git_dirs: Vec::new(),
            workspace: None,
            cwd: self.app.clone(),
        }
    }

    fn gate(
        &self,
        thread: &str,
        place: &Place,
        preset: Preset,
        store: &Arc<MemStore>,
    ) -> (SessionGate, Arc<dyn ApprovalLedger>) {
        store.set_current(&ThreadId(thread.into()), 1);
        let ledger: Arc<dyn ApprovalLedger> = Arc::new(Ledger::new(store.clone()));
        let gate = SessionGate::new(
            SessionGateConfig {
                thread: ThreadId(thread.into()),
                incarnation: 1,
                cwd: place.cwd.clone(),
                home: self.t.home.clone(),
                atrium_data_paths: vec![self.t.home.join(".local/share/atrium")],
                atrium_protected_paths: vec![self.t.home.join(".config/atrium")],
                preset,
                provider: Provider::Claude,
                folder: place.folder.clone(),
                git_dirs: place.git_dirs.clone(),
                workspace_id: place.workspace.clone(),
            },
            ledger.clone(),
            Arc::new(MemRules(store.clone())),
        );
        (gate, ledger)
    }

    fn check(&self, place: &Place, preset: Preset, rules: &[Rule], c: &ToolCheck) -> GateDecision {
        let store: Arc<MemStore> = Arc::default();
        store.0.lock().unwrap().rules = rules.to_vec();
        block_on(self.gate("t1", place, preset, &store).0.check(c))
    }

    fn words(&self, place: &Place, rules: &[Rule], c: &ToolCheck) -> [&'static str; 4] {
        PRESETS.map(|preset| word(&self.check(place, preset, rules, c)))
    }
}

/// One path of a file tool's call, absolute, `~/…`, or relative to the cwd.
fn file(kind: ToolKind, paths: &[&str]) -> ToolCheck {
    paths_check(kind, "File", paths, false, None)
}

fn search(root: &str) -> ToolCheck {
    paths_check(ToolKind::Search, "Grep", &[root], true, None)
}

fn subject(kind: ToolKind, subject: ToolSubject) -> ToolCheck {
    let mut c = cmd_check("x");
    c.name = "Tool".into();
    c.kind = kind;
    c.subject = subject;
    c.input = serde_json::json!({});
    c
}

/// Collects failures, so one run reports every row.
#[derive(Default)]
struct Report(Vec<String>);

impl Report {
    fn eq<T: PartialEq + std::fmt::Debug>(&mut self, label: &str, got: T, want: T) {
        if got != want {
            self.0
                .push(format!("{label}: wanted {want:?}, got {got:?}"));
        }
    }
    fn finish(self) {
        assert!(self.0.is_empty(), "\n{}", self.0.join("\n"));
    }
}

/// S1: every row x preset x {contained, outside, symlinked out, move across, `.git`, nested `.git`}, with and without a covering rule.
#[test]
fn s1_table_rows_by_preset_and_path_kind() {
    use ToolKind::{Delete, Edit, Move, Read};
    let w = World::new();
    let p = |rel: &str| w.app.join(rel).display().to_string();
    let wt = |rel: &str| w.wt.join(rel).display().to_string();
    let root = w.t.root.display().to_string();
    let home = w.t.home.display().to_string();

    let main = vec![
        // reads and searches, wherever they are
        (file(Read, &["src/a.rs"]), READS),
        (file(Read, &["~/other/b.rs"]), READS),
        (file(Read, &["out/b.rs"]), READS),
        (file(Read, &[".git/config"]), READS),
        (search(&p("")), READS),
        (search("src"), READS),
        (search(&wt("")), READS),
        // a recursive search of home isn't one; it also finds a store here
        (search("~"), STORE),
        (search(&home), STORE),
        (search(&root), STORE),
        // contained writes
        (file(Edit, &["src/a.rs"]), CONTAINED),
        (file(Edit, &[&p("new/deep/x.rs")]), CONTAINED),
        (file(Edit, &["src/a.rs", "src/b.rs"]), CONTAINED),
        (file(Edit, &["../app/src/a.rs"]), CONTAINED),
        (file(Delete, &["src/a.rs"]), CONTAINED),
        (file(Delete, &["src/"]), CONTAINED),
        (file(Move, &["src/a.rs", "src/c.rs"]), CONTAINED),
        // through a link outside: both the file and its entry are inside
        (file(Edit, &["~/other/in/a.rs"]), CONTAINED),
        // a name that only looks like git's
        (file(Edit, &[".gitignore"]), CONTAINED),
        (file(Edit, &["src/.github/x.yml"]), CONTAINED),
        // outside, the folder next door with the same beginning included
        (file(Edit, &["~/other/b.rs"]), OTHER),
        (file(Edit, &["../app2/a.rs"]), OTHER),
        (file(Edit, &["src/a.rs", "~/other/b.rs"]), OTHER),
        (file(Delete, &["~/other/b.rs"]), OTHER),
        // symlinked out
        (file(Edit, &["out/b.rs"]), OTHER),
        (file(Edit, &["out/new.rs"]), OTHER),
        (file(Delete, &["out"]), OTHER),
        (file(Move, &["out", "src/out"]), OTHER),
        // the link itself is outside, though it points inside
        (file(Delete, &["~/other/in"]), OTHER),
        (file(Move, &["~/other/in", "src/in"]), OTHER),
        // a move across, in both directions, and one that names one path
        (file(Move, &["src/a.rs", "~/other/a.rs"]), OTHER),
        (file(Move, &["~/other/b.rs", "src/b2.rs"]), OTHER),
        (file(Move, &["src/a.rs"]), OTHER),
        // the folder itself
        (file(Delete, &[&p("")]), OTHER),
        (file(Move, &[&p(""), &p("src/app")]), OTHER),
        // git metadata: the folder's, a nested one, through a link, and by
        // another spelling of the name
        (file(Edit, &[".git/config"]), OTHER),
        (file(Edit, &[".git/hooks/pre-commit"]), OTHER),
        (file(Delete, &[".git"]), OTHER),
        (file(Move, &[".git/config", "src/config"]), OTHER),
        (file(Edit, &["sub/.git/HEAD"]), OTHER),
        (file(Edit, &["src/new/.git/config"]), OTHER),
        (file(Edit, &["gitlink/config"]), OTHER),
        (file(Edit, &["src/.GIT/config"]), OTHER),
        // commands: Home's read-only list, and any other
        (cmd_check("ls src"), READS),
        (cmd_check("cat src/a.rs"), READS),
        (cmd_check("rg x"), READS),
        (cmd_check("grep -r x src"), READS),
        (cmd_check("grep -r x ~"), STORE),
        (cmd_check("mkdir src/new"), OTHER),
        (cmd_check("rm src/a.rs"), OTHER),
        // the other tools
        (
            subject(
                ToolKind::Fetch,
                ToolSubject::Fetch {
                    url: "https://example.com/".into(),
                },
            ),
            OTHER,
        ),
        (
            subject(
                ToolKind::Mcp,
                ToolSubject::Mcp {
                    server: "s".into(),
                    tool: "t".into(),
                },
            ),
            OTHER,
        ),
        // store hits, Unread parts and hard denies
        (file(Read, &["~/.zsh_history"]), STORE),
        (cmd_check("cat ~/.zsh_history"), STORE),
        (cmd_check("cat $FILE"), UNREAD),
        (cmd_check("python3 x.py"), UNREAD),
        (file(Read, &["~/.ssh/id_rsa"]), HARD),
        (file(Edit, &["~/.config/atrium/settings.json"]), HARD),
        (cmd_check("rm -rf ~"), HARD),
    ];
    // a linked worktree outside home: its main checkout and its git folder
    // are outside it
    let linked = vec![
        (file(Read, &[&p("src/a.rs")]), READS),
        (search("."), READS),
        (cmd_check("rg x"), READS),
        (file(Edit, &["src/a.rs"]), CONTAINED),
        (file(Edit, &[&wt("src/new.rs")]), CONTAINED),
        (file(Edit, &[&p("src/a.rs")]), OTHER),
        (file(Move, &["src/a.rs", &p("src/c.rs")]), OTHER),
        (file(Edit, &[".git"]), OTHER),
        (file(Edit, &[&p(".git/worktrees/app/HEAD")]), OTHER),
    ];

    let mut r = Report::default();
    for (name, place, rows) in [("main", w.main(), main), ("linked", w.linked(), linked)] {
        for (c, want) in rows {
            let label = format!("{name} {:?} {:?}", c.kind, c.subject);
            r.eq(&label, w.words(&place, &[], &c), want);
            // A covering rule: it allows Clear and Store parts in every
            // preset, no Unread one, and never a hard deny.
            let ruled = match want {
                HARD => HARD,
                UNREAD => UNREAD,
                _ => READS,
            };
            let any = [any_allow(c.kind)];
            r.eq(&format!("{label} + rule"), w.words(&place, &any, &c), ruled);
        }
    }

    // The same where no store exists yet: a root that could hold one is a
    // Store hit all the same, one that holds Atrium's data is a hard deny,
    // and one that could hold another credential is any other Clear part.
    let bare = World::new();
    std::fs::remove_file(bare.t.home.join(".zsh_history")).unwrap();
    std::fs::create_dir_all(bare.t.home.join(".config/other")).unwrap();
    let above = bare.t.root.display().to_string();
    for (c, want) in [
        (search("~"), STORE),
        (search(&above), STORE),
        (search("~/.config"), STORE),
        (search("~/.cargo"), STORE),
        (cmd_check("grep -r x ~"), STORE),
        (search("~/.local"), HARD),
        (search("~/.codex"), OTHER),
        (search("~/.config/other"), READS),
        (search("~/code"), READS),
    ] {
        let label = format!("no store {:?}", c.subject);
        r.eq(&label, bare.words(&bare.main(), &[], &c), want);
    }

    // a git folder that isn't named `.git`: it, what is in it, and a folder
    // that holds it
    let mut odd = w.main();
    odd.git_dirs = vec![w.app.join("meta/store")];
    for (c, want) in [
        (file(Edit, &["meta/store/config"]), OTHER),
        (file(Delete, &["meta/store"]), OTHER),
        (file(Delete, &["meta"]), OTHER),
        (file(Move, &["meta", "meta2"]), OTHER),
        (file(Edit, &["meta/notes.md"]), CONTAINED),
    ] {
        let label = format!("odd git folder {:?} {:?}", c.kind, c.subject);
        r.eq(&label, w.words(&odd, &[], &c), want);
    }

    // a folder the daemon refuses as a root contains nothing
    for folder in [
        w.t.home.clone(),
        w.t.root.clone(),
        PathBuf::from("code/app"),
    ] {
        let mut bad = w.main();
        bad.folder = Some(folder.clone());
        let c = file(Edit, &["src/a.rs"]);
        r.eq(&format!("folder {folder:?}"), w.words(&bad, &[], &c), OTHER);
    }

    // a thread with no folder keeps rev 4's presets
    let c = file(Edit, &["src/a.rs"]);
    r.eq(
        "no folder",
        w.words(&w.home_thread(), &[], &c),
        ["Ask", "Ask", "Ask", "Allow"],
    );
    r.finish();
}

/// S1: Store hit, Unread (program) and unscoped Any rules authorize as rev 4 §1 step 6 says.
#[test]
fn s1_covering_rules_keep_rev4_authority() {
    let w = World::new();
    let place = w.main();
    let allow = |kind, matcher| rule(RuleScope::Global, kind, matcher, RuleDecision::Allow, "a");
    let exec = |argv: &[&str]| allow(ToolKind::Execute, prefix(argv));
    let history = w.t.home.join(".zsh_history").display().to_string();
    let mut r = Report::default();
    for (label, c, rules, want) in [
        (
            "a rule that names the store's file",
            file(ToolKind::Read, &["~/.zsh_history"]),
            vec![allow(
                ToolKind::Read,
                RuleMatcher::PathGlob { glob: history },
            )],
            READS,
        ),
        (
            "a prefix rule on the command that reads a store",
            cmd_check("cat ~/.zsh_history"),
            vec![exec(&["cat"])],
            READS,
        ),
        (
            "a rule on another tool",
            cmd_check("cat ~/.zsh_history"),
            vec![exec(&["head"])],
            STORE,
        ),
        (
            "a rule that names the Unread program (D-224)",
            cmd_check("python3 x.py"),
            vec![allow(ToolKind::Execute, exact(&["python3", "x.py"]))],
            READS,
        ),
        (
            "Any names no program (D-223)",
            cmd_check("python3 x.py"),
            vec![any_allow(ToolKind::Execute)],
            UNREAD,
        ),
        (
            "a rule covers no other Unread part",
            cmd_check("cat $FILE"),
            vec![exec(&["cat"])],
            UNREAD,
        ),
        (
            "every unit needs its own authority",
            cmd_check("cat ~/.zsh_history && rm src/a.rs"),
            vec![exec(&["cat"])],
            OTHER,
        ),
    ] {
        r.eq(label, w.words(&place, &rules, &c), want);
    }
    // a Deny rule wins in every preset
    for c in [
        file(ToolKind::Edit, &["src/a.rs"]),
        file(ToolKind::Read, &["src/a.rs"]),
        cmd_check("cat $FILE"),
    ] {
        let mut deny = any_allow(c.kind);
        deny.decision = RuleDecision::Deny;
        let label = format!("Deny {:?}", c.subject);
        r.eq(&label, w.words(&place, &[deny], &c), ["Deny"; 4]);
    }
    r.finish();
}

/// S1: D-218/D-219: any directory change is at least Ask and not rememberable.
#[test]
fn s1_directory_change_floor_holds() {
    let w = World::new();
    let place = w.main();
    let mut r = Report::default();
    let prefixes = ["cd", "ls", "env", "sh", "cat"].map(|word| {
        rule(
            RuleScope::Global,
            ToolKind::Execute,
            prefix(&[word]),
            RuleDecision::Allow,
            &format!("p-{word}"),
        )
    });
    let rules: [(&str, Vec<Rule>); 3] = [
        ("no rule", vec![]),
        ("Any", vec![any_allow(ToolKind::Execute)]),
        ("prefixes", prefixes.to_vec()),
    ];
    for line in [
        "cd src",
        "cd src && ls",
        "(cd src; ls)",
        "pushd src",
        "env -C src ls",
        "sh -c 'cd src && ls'",
        "cd src && cat $FILE",
        "eval \"$(printf 'c%s src' d)\"",
    ] {
        for (name, rules) in &rules {
            for preset in PRESETS {
                let d = w.check(&place, preset, rules, &cmd_check(line));
                let fixed = matches!(&d, GateDecision::Ask { ticket }
                    if !ticket.rememberable && ticket.unread != Some(UnreadNotice::Exhausted));
                if !fixed {
                    r.0.push(format!("{line:?} [{name}, {preset:?}]: got {d:?}"));
                }
            }
        }
    }
    r.finish();
}

/// §3.4: thread, then workspace or Home, then global (needs the `RuleScope::Workspace` change request).
#[test]
fn s1_workspace_rule_scope_precedence() {
    use RuleDecision::{Allow, Deny};
    let w = World::new();
    let place = w.main();
    let thread = || RuleScope::Thread {
        thread_id: ThreadId("t1".into()),
    };
    let workspace = |id: &str| RuleScope::Workspace {
        workspace_id: WorkspaceId(id.into()),
    };
    let on_rm =
        |scope, decision, id: &str| rule(scope, ToolKind::Execute, prefix(&["rm"]), decision, id);
    let mine = |decision| on_rm(workspace("ws-1"), decision, "mine");
    let theirs = |decision| on_rm(workspace("ws-2"), decision, "theirs");
    let home_rule = |decision| on_rm(RuleScope::Home, decision, "home");
    let global = |decision| on_rm(RuleScope::Global, decision, "global");
    let own = |decision| on_rm(thread(), decision, "thread");
    let c = cmd_check("rm src/a.rs");
    let denied = ["Deny"; 4];
    let mut r = Report::default();
    for (label, rules, want) in [
        ("its workspace's Allow", vec![mine(Allow)], READS),
        ("its workspace's Deny", vec![mine(Deny)], denied),
        ("another workspace's Allow", vec![theirs(Allow)], OTHER),
        ("another workspace's Deny", vec![theirs(Deny)], OTHER),
        ("a Home Allow", vec![home_rule(Allow)], OTHER),
        ("a Home Deny", vec![home_rule(Deny)], OTHER),
        (
            "workspace Allow over global Deny",
            vec![global(Deny), mine(Allow)],
            READS,
        ),
        (
            "workspace Deny over global Allow",
            vec![global(Allow), mine(Deny)],
            denied,
        ),
        (
            "thread Allow over workspace Deny",
            vec![mine(Deny), own(Allow)],
            READS,
        ),
        (
            "thread Deny over workspace Allow",
            vec![mine(Allow), own(Deny)],
            denied,
        ),
        (
            "Deny over Allow in one workspace",
            vec![mine(Allow), on_rm(workspace("ws-1"), Deny, "mine2")],
            denied,
        ),
    ] {
        r.eq(label, w.words(&place, &rules, &c), want);
    }

    // A Home thread: a workspace's rule never matches it, a Home one does.
    let home = w.home_thread();
    for (label, rules, want) in [
        ("Home, workspace Allow", [mine(Allow)], "Ask"),
        ("Home, workspace Deny", [mine(Deny)], "Ask"),
        ("Home, Home Allow", [home_rule(Allow)], "Allow"),
    ] {
        r.eq(label, word(&w.check(&home, Preset::Home, &rules, &c)), want);
    }
    // A workspace thread that was given Home by mistake gets no Home rule.
    let d = w.check(&place, Preset::Home, &[home_rule(Allow)], &c);
    r.eq("a workspace thread under Home", word(&d), "Ask");

    // Remembered for the workspace: it holds in its other threads, and
    // nowhere else.
    let store: Arc<MemStore> = Arc::default();
    let (gate, ledger) = w.gate("t1", &place, Preset::Normal, &store);
    let GateDecision::Ask { ticket } = block_on(gate.check(&c)) else {
        panic!("the first call asks");
    };
    let id = block_on(ledger.resolve(
        &key("t1", 1, &ticket),
        &ApprovalDecision::Allow,
        Some(workspace("ws-1")),
    ))
    .expect("approves");
    assert!(id.is_some(), "a rule was made");
    assert_eq!(store.0.lock().unwrap().rules[0].scope, workspace("ws-1"));
    let mut elsewhere = place.clone();
    elsewhere.workspace = Some(WorkspaceId("ws-2".into()));
    for (label, thread, place, want) in [
        ("another thread of the workspace", "t2", &place, "Allow"),
        ("another workspace", "t4", &elsewhere, "Ask"),
    ] {
        let (gate, _ledger) = w.gate(thread, place, Preset::Normal, &store);
        r.eq(label, word(&block_on(gate.check(&c))), want);
    }
    r.finish();
}
