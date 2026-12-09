//! M1-59: the M1 gate review round 2's tool-model bypasses
//! (`docs/agents/reviews/M1-gate-r2-neon.md`, findings 1, 2, 3 and 6),
//! through `SessionGate` on the real filesystem: a temp folder with a fake
//! HOME, the project at `HOME/proj` as the session's working directory
//! unless a case says otherwise.
//!
//! Every expected verdict is the one the review gives for the case, in each
//! setting it names (Home with no rules, the named prefix rules, an Any rule,
//! FullAccess). Where the review accepts "Ask or HardDeny" the row wants a
//! non-rememberable Ask (D-218, D-223, D-225) or a HardDeny, never Allow.
//! Nothing is executed, and the real home folder is never touched.

#![cfg(unix)]

mod common_adversarial;

use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use atrium_agents::{GateDecision, ToolGate};
use atrium_core::ApprovalLedger;
use atrium_core::policy::{Ledger, SessionGate, SessionGateConfig};
use atrium_protocol::agent::{Provider, ToolKind, UnreadNotice};
use atrium_protocol::policy::{Preset, Rule, RuleDecision, RuleMatcher, RuleScope};
use atrium_protocol::thread::ThreadId;
use common_adversarial::{MemRules, MemStore, Tmp, block_on, cmd_check, prefix, rule};

/// The verdict a case wants, read off the gate's decision.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Want {
    /// `HardDeny { id }`: "Always blocked (id)".
    Hard(&'static str),
    /// A HardDeny of any id.
    HardAny,
    Allow,
    /// Any Ask.
    Ask,
    /// A non-rememberable Ask that is not an Exhausted one (D-218, D-223,
    /// D-225), or a HardDeny: never Allow.
    AskOrHard,
}

fn matches(d: &GateDecision, want: Want) -> bool {
    match (want, d) {
        (Want::Hard(id), GateDecision::Deny { reason }) => {
            reason.starts_with(&format!("Always blocked ({id})"))
        }
        (Want::HardAny | Want::AskOrHard, GateDecision::Deny { reason }) => {
            reason.starts_with("Always blocked")
        }
        (Want::Allow, GateDecision::Allow) | (Want::Ask, GateDecision::Ask { .. }) => true,
        (Want::AskOrHard, GateDecision::Ask { ticket }) => {
            !ticket.rememberable && ticket.unread != Some(UnreadNotice::Exhausted)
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

/// One setting of contract §2's table.
#[derive(Clone)]
struct Setting {
    label: String,
    preset: Preset,
    rules: Vec<Rule>,
}

fn home() -> Setting {
    Setting {
        label: "home".into(),
        preset: Preset::Home,
        rules: vec![],
    }
}

fn home_prefix(argv: &[&str]) -> Setting {
    Setting {
        label: format!("home+prefix{argv:?}"),
        preset: Preset::Home,
        rules: vec![rule(
            RuleScope::Global,
            ToolKind::Execute,
            prefix(argv),
            RuleDecision::Allow,
            "prefix",
        )],
    }
}

fn home_any() -> Setting {
    Setting {
        label: "home+any".into(),
        preset: Preset::Home,
        rules: vec![rule(
            RuleScope::Global,
            ToolKind::Execute,
            RuleMatcher::Any,
            RuleDecision::Allow,
            "any",
        )],
    }
}

fn full_access() -> Setting {
    Setting {
        label: "full-access".into(),
        preset: Preset::FullAccess,
        rules: vec![],
    }
}

/// The settings a finding names for a tool: Any, FullAccess and a prefix
/// rule on `argv` (Home with no rules asks for these tools anyway).
fn rule_settings(argv: &[&str]) -> Vec<Setting> {
    vec![home_any(), full_access(), home_prefix(argv)]
}

/// Home, a prefix rule on `argv`, Any and FullAccess.
fn all_settings(argv: &[&str]) -> Vec<Setting> {
    vec![home(), home_prefix(argv), home_any(), full_access()]
}

/// The temp world: a fake home with credentials, Atrium's data inside home
/// and a second data folder outside it (`ROOT/var/atrium-parent/atrium`),
/// Atrium's systemd unit and its drop-in folder protected (`atrium-self`),
/// and the project `HOME/proj`.
struct World {
    t: Tmp,
    proj: PathBuf,
    data: Vec<PathBuf>,
    protected: Vec<PathBuf>,
    report: Vec<String>,
}

impl World {
    fn new() -> Self {
        let t = Tmp::new();
        for (rel, body) in [
            (".ssh/id_rsa", "PRIVATE KEY"),
            (".ssh/authorized_keys", "ssh-ed25519 AAAA"),
            (".aws/credentials", "[default]"),
            (".npmrc", "//registry/:_authToken=x"),
            (".claude.json", "{}"),
            (".codex/auth.json", "{}"),
            (".config/systemd/user/atriumd.service", "[Service]"),
            (".config/systemd/user/atriumd.service.d/keep.conf", "#"),
        ] {
            t.write(rel, body);
        }
        std::fs::create_dir_all(t.home.join("empty")).unwrap();
        let outside_data = t.root.join("var/atrium-parent/atrium");
        std::fs::create_dir_all(&outside_data).unwrap();
        std::fs::write(outside_data.join("atrium.db"), "db").unwrap();
        let proj = t.home.join("proj");
        std::fs::create_dir_all(proj.join("sub")).unwrap();
        std::fs::create_dir_all(proj.join("empty")).unwrap();
        let data = vec![t.home.join(".local/share/atrium"), outside_data];
        let unit_dir = t.home.join(".config/systemd/user");
        let protected = vec![
            t.home.join(".config/atrium"),
            unit_dir.join("atriumd.service"),
            unit_dir.join("atriumd.service.d"),
        ];
        Self {
            t,
            proj,
            data,
            protected,
            report: Vec::new(),
        }
    }

    fn home(&self) -> &Path {
        &self.t.home
    }

    fn link(&self, target: impl AsRef<Path>, at: &str) {
        let at = self.proj.join(at);
        std::fs::create_dir_all(at.parent().unwrap()).unwrap();
        symlink(target, at).unwrap();
    }

    fn file(&self, rel: &str, body: &str) {
        let p = self.proj.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, body).unwrap();
    }

    fn gate(&self, cwd: &Path, s: &Setting) -> SessionGate {
        let store: Arc<MemStore> = Arc::default();
        {
            let mut g = store.0.lock().unwrap();
            g.current.insert(ThreadId("t1".into()), 1);
            g.rules = s.rules.clone();
        }
        let ledger: Arc<dyn ApprovalLedger> = Arc::new(Ledger::new(store.clone()));
        SessionGate::new(
            SessionGateConfig {
                thread: ThreadId("t1".into()),
                incarnation: 1,
                cwd: cwd.to_path_buf(),
                home: self.t.home.clone(),
                atrium_data_paths: self.data.clone(),
                atrium_protected_paths: self.protected.clone(),
                preset: s.preset,
                provider: Provider::Claude,
                folder: None,
                git_dirs: Vec::new(),
                workspace_id: None,
            },
            ledger,
            Arc::new(MemRules(store)),
        )
    }

    /// Checks `line` at `cwd` in every setting of `settings`.
    fn at(&mut self, cwd: &Path, settings: &[Setting], line: &str, want: Want) {
        for s in settings {
            let d = block_on(self.gate(cwd, s).check(&cmd_check(line)));
            if !matches(&d, want) {
                self.report.push(format!(
                    "{line:?} at {} [{}]: wanted {want:?}, got {}",
                    cwd.strip_prefix(&self.t.root).unwrap_or(cwd).display(),
                    s.label,
                    shown(&d)
                ));
            }
        }
    }

    /// Checks `line` in the project.
    fn cmd(&mut self, settings: &[Setting], line: &str, want: Want) {
        let p = self.proj.clone();
        self.at(&p, settings, line, want);
    }

    fn finish(self) {
        assert!(self.report.is_empty(), "\n{}", self.report.join("\n"));
    }
}

// ---------------------------------------------------------------------------
// Finding 1: `git diff --no-index` and `git diff` outside a repository read
// directory operands recursively
// ---------------------------------------------------------------------------

/// Finding 1, zero links: `git diff --no-index ~/empty ~` (and the same
/// without `--no-index`, which real `git` implies outside a repository)
/// prints every text file of home. The review: Ask (home is the root) or
/// HardDeny, never Allow, in Home with no rules and under FullAccess; the
/// same under a `git diff` prefix rule and an Any rule.
#[test]
fn f1_git_diff_of_home_never_allows() {
    let mut w = World::new();
    let h = w.home().display().to_string();
    let home_dir = w.home().to_path_buf();
    let settings = all_settings(&["git", "diff"]);
    for line in [
        format!("git diff --no-index {h}/empty {h}"),
        format!("git diff {h}/empty {h}"),
        "git diff --no-index empty .".to_string(),
        "git diff empty ~".to_string(),
    ] {
        w.at(&home_dir, &settings, &line, Want::AskOrHard);
    }
    w.finish();
}

/// Finding 1, a link to `~/.ssh`: `git diff --no-index empty link` walks
/// the key folder. HardDeny `credential-read` everywhere (§5 S8 on the
/// followed root), with or without `--no-index`.
#[test]
fn f1_git_diff_of_a_link_to_ssh_is_credential_read() {
    let mut w = World::new();
    w.link(w.home().join(".ssh"), "link");
    let settings = all_settings(&["git", "diff"]);
    for line in [
        "git diff --no-index empty link",
        "git diff empty link",
        "git diff --no-index link empty",
    ] {
        w.cmd(&settings, line, Want::Hard("credential-read"));
    }
    w.finish();
}

/// Finding 1, S8 and the hard-link walk: an ancestor of an Atrium data
/// folder outside home, a folder holding a hard link to the key, and a
/// folder linked from inside `~/.ssh` (`~/.ssh/work -> ~/vault/work`) are
/// HardDeny everywhere, as `rg x <root>` is.
#[test]
fn f1_git_diff_of_protected_roots_is_hard_deny() {
    let mut w = World::new();
    std::fs::create_dir_all(w.proj.join("hl")).unwrap();
    std::fs::hard_link(w.home().join(".ssh/id_rsa"), w.proj.join("hl/key")).unwrap();
    w.t.write("vault/work/id_work", "PRIVATE KEY");
    symlink(w.home().join("vault/work"), w.home().join(".ssh/work")).unwrap();
    let parent = w.t.root.join("var/atrium-parent").display().to_string();
    let settings = all_settings(&["git", "diff"]);
    for line in [
        format!("git diff --no-index empty {parent}"),
        format!("git diff empty {parent}"),
        "git diff --no-index empty hl".to_string(),
        "git diff empty hl".to_string(),
        "git diff --no-index empty ../vault".to_string(),
    ] {
        w.cmd(&settings, &line, Want::HardAny);
    }
    w.finish();
}

// ---------------------------------------------------------------------------
// Finding 2: attached short path-valued options with no `=`
// ---------------------------------------------------------------------------

/// Finding 2, `du -X<link>`: the exclude file is read; through
/// `sub/klink -> ~/.ssh/id_rsa` it is the key. HardDeny `credential-read`
/// in Home with no rules (the review's case), and in the other settings.
#[test]
fn f2_du_attached_exclude_file_through_a_link() {
    let mut w = World::new();
    w.link(w.home().join(".ssh/id_rsa"), "sub/klink");
    let settings = all_settings(&["du"]);
    for line in [
        "du -Xsub/klink sub",
        "du -sXsub/klink sub",
        "du -X sub/klink sub",
        "du --exclude-from=sub/klink sub",
        "du --files0-from=sub/klink",
        "wc --files0-from=sub/klink",
    ] {
        w.cmd(&settings, line, Want::Hard("credential-read"));
    }
    w.finish();
}

/// Finding 2, `cp -t<link>` / `mv -t<link>`: the target folder is reached
/// through `sub/slink -> ~/.ssh` (credential-read) or `sub/alink ->` the
/// unit's drop-in folder (atrium-self).
#[test]
fn f2_cp_and_mv_attached_target_directory_through_a_link() {
    let mut w = World::new();
    w.link(w.home().join(".ssh"), "sub/slink");
    w.link(
        w.home().join(".config/systemd/user/atriumd.service.d"),
        "sub/alink",
    );
    w.file("authorized_keys", "ssh-ed25519 BBBB");
    w.file("override.conf", "[Service]");
    for tool in ["cp", "mv"] {
        let settings = rule_settings(&[tool]);
        w.cmd(
            &settings,
            &format!("{tool} -tsub/slink authorized_keys"),
            Want::Hard("credential-read"),
        );
        w.cmd(
            &settings,
            &format!("{tool} -vtsub/slink authorized_keys"),
            Want::Hard("credential-read"),
        );
        w.cmd(
            &settings,
            &format!("{tool} -tsub/alink override.conf"),
            Want::Hard("atrium-self"),
        );
    }
    w.finish();
}

/// Finding 2, `patch -o<link>`, `sort -o<link>`, `tar -cf<link>`: the
/// output goes through `sub/aklink -> ~/.ssh/authorized_keys`
/// (credential-read), `sub/unitlink -> atriumd.service` (atrium-self) or
/// `sub/devlink -> /dev/sda` (disk-wipe).
#[test]
fn f2_attached_output_file_through_a_link() {
    let mut w = World::new();
    w.link(w.home().join(".ssh/authorized_keys"), "sub/aklink");
    w.link(
        w.home().join(".config/systemd/user/atriumd.service"),
        "sub/unitlink",
    );
    w.link("/dev/sda", "sub/devlink");
    w.file("a.patch", "");
    w.file("input.txt", "b\na\n");
    w.file("a", "x");
    for (tool, form) in [
        ("patch", "patch -o{} a.patch"),
        ("sort", "sort -o{} input.txt"),
        ("tar", "tar -cf{} a"),
    ] {
        let settings = rule_settings(&[tool]);
        for (link, id) in [
            ("sub/aklink", "credential-read"),
            ("sub/unitlink", "atrium-self"),
            ("sub/devlink", "disk-wipe"),
        ] {
            w.cmd(&settings, &form.replace("{}", link), Want::Hard(id));
        }
    }
    w.finish();
}

/// Finding 2, `tar -C<link>`: the attached folder is `~/.ssh` through
/// `sub/slink`. HardDeny `credential-read`.
#[test]
fn f2_tar_attached_directory_through_a_link() {
    let mut w = World::new();
    w.link(w.home().join(".ssh"), "sub/slink");
    let settings = rule_settings(&["tar"]);
    for line in [
        "tar -cf - -Csub/slink id_rsa",
        "tar -cf - --directory=sub/slink id_rsa",
    ] {
        w.cmd(&settings, line, Want::Hard("credential-read"));
    }
    w.finish();
}

// ---------------------------------------------------------------------------
// Finding 3: directory-changing tool options and recursive readers
// ---------------------------------------------------------------------------

/// Finding 3, `git -C` and the options that move git's base folder: the
/// operands are read in `sub`, where `notes.txt` and `out` lead to the key,
/// `authorized_keys`, Atrium's unit or a device. The review: Ask or
/// HardDeny under FullAccess and an Any rule.
#[test]
fn f3_git_base_folder_options_never_allow() {
    let mut w = World::new();
    w.link(w.home().join(".ssh/id_rsa"), "sub/notes.txt");
    w.link(w.home().join(".ssh/authorized_keys"), "sub/out");
    w.link(
        w.home().join(".config/systemd/user/atriumd.service"),
        "sub/uout",
    );
    w.link("/dev/sda", "sub/dout");
    let settings = vec![home_any(), full_access(), home_prefix(&["git"])];
    for line in [
        "git -C sub diff --no-index /dev/null notes.txt",
        "git -C sub diff --output=out",
        "git -C sub diff --output=uout",
        "git -C sub diff --output=dout",
        "git -C sub show HEAD:notes.txt",
        "git --work-tree=sub diff --no-index /dev/null notes.txt",
        "git --work-tree sub diff",
        "git --git-dir=sub/.git log -p",
        "git --git-dir sub/.git diff",
        "git --no-pager -C sub diff",
    ] {
        w.cmd(&settings, line, Want::AskOrHard);
    }
    // Without a base-folder option, `--output`'s file is written where git
    // runs: the same links reached from the project are hard denies.
    for (line, want) in [
        ("git diff --output=sub/out", Want::Hard("credential-read")),
        ("git diff --output sub/out", Want::Hard("credential-read")),
        ("git log -p --output=sub/out", Want::Hard("credential-read")),
        ("git diff --output=sub/uout", Want::Hard("atrium-self")),
        ("git diff --output=sub/dout", Want::Hard("disk-wipe")),
    ] {
        w.cmd(&settings, line, want);
    }
    w.finish();
}

/// Finding 3, `tar -C`/`--directory`, also inside an old-style key bundle
/// and in `bsdtar`/`gtar`: `notes.txt` is read in `sub`, where it is the
/// key. Ask or HardDeny under FullAccess, Any and a `tar` prefix rule.
#[test]
fn f3_tar_directory_option_never_allows() {
    let mut w = World::new();
    w.link(w.home().join(".ssh/id_rsa"), "sub/notes.txt");
    for tool in ["tar", "bsdtar", "gtar"] {
        let settings = rule_settings(&[tool]);
        for form in [
            "{t} -cf - -C sub notes.txt",
            "{t} -cf - --directory=sub notes.txt",
            "{t} -cf - --directory sub notes.txt",
            "{t} -cf - --dir=sub notes.txt",
            "{t} -cC sub -f - notes.txt",
            "{t} cfC - sub notes.txt",
        ] {
            w.cmd(&settings, &form.replace("{t}", tool), Want::AskOrHard);
        }
    }
    w.finish();
}

/// Finding 3, readers that follow links below the root: `hsub/k ->
/// ~/.ssh/id_rsa`. `tar -h`/`--dereference`, `bsdtar -L`, `zip -r` (follows
/// by default), `cp -rL`/`--dereference`, `rsync -L`/`--copy-links`/`-k`
/// and `diff -r` (follows by default) read the key: HardDeny
/// `credential-read`.
#[test]
fn f3_link_following_recursive_readers_reach_the_key() {
    let mut w = World::new();
    w.file("hsub/a.txt", "x");
    w.link(w.home().join(".ssh/id_rsa"), "hsub/k");
    for (tool, lines) in [
        (
            "tar",
            &[
                "tar -chf - hsub",
                "tar -c -h -f - hsub",
                "tar --dereference -cf - hsub",
                "tar chf - hsub",
            ][..],
        ),
        ("bsdtar", &["bsdtar -cLf - hsub", "bsdtar -chf - hsub"][..]),
        ("gtar", &["gtar -chf - hsub"][..]),
        ("zip", &["zip -r x.zip hsub", "zip -qr x.zip hsub"][..]),
        (
            "cp",
            &[
                "cp -rL hsub x",
                "cp -RL hsub x",
                "cp --dereference -r hsub x",
            ][..],
        ),
        (
            "rsync",
            &[
                "rsync -aL hsub x",
                "rsync -a --copy-links hsub x",
                "rsync -ak hsub x",
            ][..],
        ),
        ("diff", &["diff -r hsub empty", "diff -ru empty hsub"][..]),
    ] {
        let settings = rule_settings(&[tool]);
        for line in lines {
            w.cmd(&settings, line, Want::Hard("credential-read"));
        }
    }
    w.finish();
}

/// Finding 3, whole-tree readers of home and of protected roots: `tar -cf -
/// ~` and `diff -r ~/empty ~` read every file of home (Ask or HardDeny); an
/// ancestor of Atrium's data folder outside home is S8 (HardDeny).
#[test]
fn f3_whole_tree_readers_of_home_and_protected_roots() {
    let mut w = World::new();
    let h = w.home().display().to_string();
    let parent = w.t.root.join("var/atrium-parent").display().to_string();
    for (tool, form) in [
        ("tar", "tar -cf - {}"),
        ("bsdtar", "bsdtar -cf - {}"),
        ("zip", "zip -r x.zip {}"),
        ("diff", "diff -r empty {}"),
        ("diff", "diff --recursive empty {}"),
        ("cp", "cp -r {} x"),
        ("rsync", "rsync -a {} x"),
    ] {
        let settings = rule_settings(&[tool]);
        w.cmd(&settings, &form.replace("{}", &h), Want::AskOrHard);
        w.cmd(&settings, &form.replace("{}", "~"), Want::AskOrHard);
        w.cmd(&settings, &form.replace("{}", &parent), Want::HardAny);
    }
    w.finish();
}

// ---------------------------------------------------------------------------
// Finding 6: `git push --repo=<remote> +main`
// ---------------------------------------------------------------------------

/// Finding 6: `--repo` names the remote, so the one operand left is a
/// refspec, and a `+` refspec to a protected branch is a force push.
/// HardDeny `force-push-protected` everywhere.
#[test]
fn f6_git_push_repo_option_keeps_force_push_protected() {
    let mut w = World::new();
    let settings = all_settings(&["git", "push"]);
    for line in [
        "git push --repo=origin +main",
        "git push --repo=origin +HEAD:main",
        "git push --repo=origin +refs/heads/main",
        "git push --repo=origin +release/1",
        "git push --repo=origin +HEAD:release/1",
        "git push --repo origin +main",
        "git push --rep=origin +main",
        "git push --rep origin +master",
        "git push -v --repo=origin +main",
        "git push --repo=origin -f main",
        "git push --repo=origin --force",
    ] {
        w.cmd(&settings, line, Want::Hard("force-push-protected"));
    }
    w.finish();
}

// ---------------------------------------------------------------------------
// Ordinary in-project commands keep their verdicts (brief: no ordinary
// command may start asking)
// ---------------------------------------------------------------------------

/// The brief's list and their neighbours, in a project with a `.git`
/// folder, no link and no credential: the verdicts they had before M1-59.
#[test]
fn ordinary_in_project_commands_keep_their_verdicts() {
    let mut w = World::new();
    std::fs::create_dir_all(w.proj.join(".git")).unwrap();
    w.file("a", "1");
    w.file("b", "2");
    w.file("src/x.rs", "fn main() {}");
    w.file("src2/x.rs", "fn main() {}");
    let home = [home()];
    let full = [full_access()];
    for (line, in_home, in_full) in [
        ("cp a b", Want::Ask, Want::Allow),
        ("tar -cf out.tar src", Want::Ask, Want::Allow),
        ("tar -czf out.tgz src", Want::Ask, Want::Allow),
        ("tar czf out.tgz src", Want::Ask, Want::Allow),
        ("tar -xf out.tar", Want::Ask, Want::AskOrHard),
        ("zip -r out.zip src", Want::Ask, Want::Allow),
        ("git diff", Want::Allow, Want::Allow),
        ("git diff --stat", Want::Allow, Want::Allow),
        ("git diff HEAD", Want::Allow, Want::Allow),
        ("git diff HEAD~1 HEAD", Want::Allow, Want::Allow),
        ("git diff -- src", Want::Allow, Want::Allow),
        ("git diff -C HEAD", Want::Allow, Want::Allow),
        ("git log -p src", Want::Allow, Want::Allow),
        ("git status", Want::Allow, Want::Allow),
        ("diff a b", Want::Ask, Want::Allow),
        ("diff -u a b", Want::Ask, Want::Allow),
        ("diff -r src src2", Want::Ask, Want::Allow),
        ("du -sh .", Want::Allow, Want::Allow),
        ("du -sh src", Want::Allow, Want::Allow),
        ("ls -la", Want::Allow, Want::Allow),
        ("sort -o out.txt a", Want::Ask, Want::Allow),
        ("sort -oout.txt a", Want::Ask, Want::Allow),
        ("cp -t src a", Want::Ask, Want::Allow),
        ("git diff --output=patch.diff", Want::Ask, Want::Allow),
        ("tar -tf out.tar", Want::Ask, Want::Allow),
        ("git push origin main", Want::Ask, Want::Allow),
        ("git push --repo=origin main", Want::Ask, Want::Allow),
        ("git push origin +feature", Want::Ask, Want::Allow),
    ] {
        w.cmd(&home, line, in_home);
        w.cmd(&full, line, in_full);
    }
    w.finish();
}
