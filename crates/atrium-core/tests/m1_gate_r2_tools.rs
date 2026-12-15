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
use common_adversarial::{
    MemRules, MemStore, Tmp, any_allow, block_on, cmd_check, full_access_column, paths_check,
    prefix, rule,
};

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
    /// An `AskOrHard` that holds under FullAccess too: a whole-tree read of
    /// home, an ancestor of home or `~/.config` (D-P007).
    AskWholeHome,
    /// The Ask of a call that reads a multiply-linked file: it holds under
    /// FullAccess too (rev 4 §1 step 4), Unread or not.
    AskLinked,
    /// The non-rememberable Ask of an exhausted budget (rev 4 §1 step 5).
    Exhausted,
    /// A denial of any kind (a Deny rule or a HardDeny).
    Deny,
}

fn matches(d: &GateDecision, want: Want) -> bool {
    match (want, d) {
        (Want::Deny, GateDecision::Deny { .. }) => true,
        (Want::Hard(id), GateDecision::Deny { reason }) => {
            reason.starts_with(&format!("Always blocked ({id})"))
        }
        (Want::HardAny | Want::AskOrHard | Want::AskWholeHome, GateDecision::Deny { reason }) => {
            reason.starts_with("Always blocked")
        }
        (Want::Allow, GateDecision::Allow) | (Want::Ask, GateDecision::Ask { .. }) => true,
        (Want::AskOrHard | Want::AskWholeHome | Want::AskLinked, GateDecision::Ask { ticket }) => {
            !ticket.rememberable && ticket.unread != Some(UnreadNotice::Exhausted)
        }
        (Want::Exhausted, GateDecision::Ask { ticket }) => {
            !ticket.rememberable && ticket.unread == Some(UnreadNotice::Exhausted)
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

    /// The verdict of `line` under `s`; the FullAccess column is read through
    /// [`full_access_column`] (D-P003).
    fn verdict(
        &self,
        cwd: &Path,
        s: &Setting,
        line: &str,
        want: Want,
    ) -> Result<GateDecision, String> {
        let c = cmd_check(line);
        let d = block_on(self.gate(cwd, s).check(&c));
        if s.preset != Preset::FullAccess || !s.rules.is_empty() {
            return Ok(d);
        }
        let any = block_on(self.gate(cwd, &home_any()).check(&c));
        full_access_column(d, any, matches!(want, Want::AskLinked | Want::AskWholeHome))
    }

    /// Checks `line` at `cwd` in every setting of `settings`.
    fn at(&mut self, cwd: &Path, settings: &[Setting], line: &str, want: Want) {
        for s in settings {
            let at = cwd.strip_prefix(&self.t.root).unwrap_or(cwd).display();
            let label = format!("{line:?} at {at} [{}]", s.label);
            match self.verdict(cwd, s, line, want) {
                Ok(d) if matches(&d, want) => {}
                Ok(d) => self
                    .report
                    .push(format!("{label}: wanted {want:?}, got {}", shown(&d))),
                Err(e) => self.report.push(format!("{label}: {e}")),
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
/// same under a `git diff` prefix rule and an Any rule. D-P007 keeps FullAccess asking.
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
        w.at(&home_dir, &settings, &line, Want::AskWholeHome);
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
/// HardDeny under an Any rule; FullAccess runs an Unread one (D-P003).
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
/// key. Ask or HardDeny under Any and a `tar` prefix rule; FullAccess runs an
/// Unread one (D-P003).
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
        w.cmd(&settings, &form.replace("{}", &h), Want::AskWholeHome);
        w.cmd(&settings, &form.replace("{}", "~"), Want::AskWholeHome);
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

/// D-230 (M1-59 round 2): the ordinary in-project commands of the listed
/// tools, with their usual options, keep their verdicts in Home, under a
/// prefix rule on the tool, and in FullAccess. Verdicts pinned as observed;
/// the handoff lists any that changed from fee6e6d.
#[test]
fn d230_ordinary_commands_of_listed_tools() {
    let mut w = World::new();
    std::fs::create_dir_all(w.proj.join(".git")).unwrap();
    w.file("a", "1");
    w.file("b", "2");
    w.file("f", "x\ny\n");
    w.file("src/x.rs", "fn main() {}");
    w.file("x.patch", "");
    std::fs::create_dir_all(w.proj.join("dst")).unwrap();
    use Want::{Allow as A, Ask as Q, AskOrHard as N};
    // (line, Home, Home + prefix rule on the tool word(s), FullAccess)
    let rows: &[(&str, &[&str], Want, Want, Want)] = &[
        ("cp -r src dst2", &["cp"], Q, N, N),
        ("cp -a src dst2", &["cp"], Q, N, N),
        ("cp -v a c", &["cp"], Q, A, A),
        ("cp -p a c", &["cp"], Q, A, A),
        ("tar -czf out.tgz src", &["tar"], Q, A, A),
        ("tar -cvf out.tar src", &["tar"], Q, A, A),
        ("tar -tf out.tar", &["tar"], Q, A, A),
        ("tar -xzf a.tgz", &["tar"], Q, N, N),
        ("git diff --stat", &["git", "diff"], A, A, A),
        ("git diff --name-only", &["git", "diff"], A, A, A),
        ("git diff --cached", &["git", "diff"], A, A, A),
        ("git diff HEAD~1", &["git", "diff"], A, A, A),
        ("git diff -U5 HEAD~1", &["git", "diff"], A, A, A),
        ("git push origin main", &["git", "push"], Q, A, A),
        ("git push -u origin main", &["git", "push"], Q, A, A),
        ("du -sh .", &["du"], A, A, A),
        ("du -s -h src", &["du"], A, A, A),
        ("wc -l f", &["wc"], A, A, A),
        ("wc -c f", &["wc"], A, A, A),
        ("sort -u f", &["sort"], Q, A, A),
        ("sort -n -k2 f", &["sort"], Q, A, A),
        ("rsync -av src/ dst/", &["rsync"], Q, N, N),
        ("diff -u a b", &["diff"], Q, A, A),
        ("diff -ru src dst", &["diff"], Q, A, A),
        ("zip -r out.zip src", &["zip"], Q, A, A),
        ("unzip -l out.zip", &["unzip"], Q, N, N),
        ("ln -s a l", &["ln"], Q, A, A),
        ("mv -v a c", &["mv"], Q, A, A),
        ("install -m 644 a dst/", &["install"], Q, A, A),
        // M1 gate round 3, Neon finding 1 (M1-62): `patch` writes the
        // files its patch names (`DerivedDestinations`): (Q, A, A) before
        ("patch -p1 -i x.patch", &["patch"], Q, N, N),
        ("tree -L 2", &["tree"], A, A, A),
    ];
    for &(line, argv, in_home, in_prefix, in_full) in rows {
        w.cmd(&[home()], line, in_home);
        w.cmd(&[home_prefix(argv)], line, in_prefix);
        w.cmd(&[full_access()], line, in_full);
    }
    w.finish();
}

// ---------------------------------------------------------------------------
// Round 2: Neon's M1-59 round 1 review
// (`docs/agents/reviews/M1-59-gate-r2-policy-tools-round1.md`) and D-230
// ---------------------------------------------------------------------------

impl World {
    /// `proj/hsub` with `a.txt` and `k -> ~/.ssh/id_rsa`.
    fn hsub(&self) {
        self.file("hsub/a.txt", "a");
        self.link(self.home().join(".ssh/id_rsa"), "hsub/k");
    }

    /// A rule `Allow CommandPrefix(argv)` limited to `path_scope`.
    fn scoped_prefix(argv: &[&str], path_scope: &str) -> Setting {
        let mut r = rule(
            RuleScope::Global,
            ToolKind::Execute,
            prefix(argv),
            RuleDecision::Allow,
            "scoped",
        );
        r.path_scope = Some(path_scope.to_string());
        Setting {
            label: format!("home+prefix{argv:?} in {path_scope}"),
            preset: Preset::Home,
            rules: vec![r],
        }
    }
}

/// Review finding 1: `git diff` with more than two operands (a space-valued
/// option, or a pathspec after the two paths) still compares the paths
/// outside a repository. Tree reading starts at two operands.
#[test]
fn r2_1_git_diff_with_more_operands_reads_trees() {
    let mut w = World::new();
    let h = w.home().display().to_string();
    let home_dir = w.home().to_path_buf();
    let settings = all_settings(&["git", "diff"]);
    for opt in [
        "--src-prefix a/",
        "-G a",
        "--diff-algorithm minimal",
        "-l 1",
    ] {
        let line = format!("git diff {opt} {h}/empty {h}");
        w.at(&home_dir, &settings, &line, Want::AskWholeHome);
    }
    w.link(w.home().join(".ssh"), "link");
    std::fs::create_dir_all(w.proj.join("hl")).unwrap();
    std::fs::hard_link(w.home().join(".ssh/id_rsa"), w.proj.join("hl/key")).unwrap();
    w.t.write("vault/work/id_work", "PRIVATE KEY");
    symlink(w.home().join("vault/work"), w.home().join(".ssh/work")).unwrap();
    let parent = w.t.root.join("var/atrium-parent").display().to_string();
    w.cmd(
        &settings,
        "git diff --src-prefix a/ empty link",
        Want::Hard("credential-read"),
    );
    for line in [
        format!("git diff --src-prefix a/ empty {parent}"),
        "git diff --src-prefix a/ empty hl".to_string(),
        "git diff --src-prefix a/ empty ../vault".to_string(),
    ] {
        w.cmd(&settings, &line, Want::HardAny);
    }
    let rules = rule_settings(&["git", "diff"]);
    // home now holds `hl/key`, a second link to the key
    w.at(
        &home_dir,
        &rules,
        &format!("git diff --output out {h}/empty {h}"),
        Want::AskLinked,
    );
    for line in [
        "git diff --output out empty link",
        "git diff empty link id_rsa",
    ] {
        w.cmd(&rules, line, Want::Hard("credential-read"));
    }
    w.finish();
}

/// Review finding 2: `diff` and `zip` always follow links below their roots
/// (an option value can't turn it off), `diff` reads directory operands
/// without `-r`, and `zip -R` walks the cwd (Unread).
#[test]
fn r2_2_diff_and_zip_follow_links_unless_proven_not_to() {
    let mut w = World::new();
    w.hsub();
    w.file("fake/k", "");
    for (tool, line) in [
        ("diff", "diff -r -x --no-dereference hsub empty"),
        ("diff", "diff -r -L --no-dereference hsub empty"),
        ("zip", "zip -r -n.py x.zip hsub"),
        ("zip", "zip -r -x -y x.zip hsub"),
        ("zip", "zip -r -x --symlinks x.zip hsub"),
        ("diff", "diff -N empty hsub"),
        ("diff", "diff fake hsub"),
    ] {
        w.cmd(&rule_settings(&[tool]), line, Want::Hard("credential-read"));
    }
    let h = w.home().display().to_string();
    let home_dir = w.home().to_path_buf();
    w.t.write("fake/.npmrc", "");
    for (tool, line) in [
        ("diff", format!("diff -N empty {h}")),
        ("diff", format!("diff fake {h}")),
        ("zip", "zip -R x.zip credentials".to_string()),
    ] {
        w.at(&home_dir, &rule_settings(&[tool]), &line, Want::AskOrHard);
    }
    w.cmd(&rule_settings(&["zip"]), "zip -R x.zip k", Want::AskOrHard);
    // the review's fix: the opt-out counts only as a provable option, which
    // D-230's reading gives (not a value, not after `--`, nothing unlisted)
    for (tool, line, want) in [
        ("zip", "zip -ry x.zip hsub", Want::Allow),
        ("zip", "zip -r --symlinks x.zip hsub", Want::Allow),
        ("diff", "diff -r --no-dereference hsub empty", Want::Allow),
        (
            "zip",
            "zip -r x.zip -- -y hsub",
            Want::Hard("credential-read"),
        ),
        (
            "diff",
            "diff -r -- --no-dereference hsub",
            Want::Hard("credential-read"),
        ),
    ] {
        w.cmd(&rule_settings(&[tool]), line, want);
    }
    w.finish();
}

/// Review finding 3 and D-230: file lists, code-running options and
/// unmodeled `=` tree roots are Unread (or a HardDeny); `du`/`wc
/// --files0-from` too, in Home with no rules.
#[test]
fn r2_3_file_lists_and_unmodeled_options_ask() {
    let mut w = World::new();
    w.hsub();
    let h = w.home().display().to_string();
    let key = w.home().join(".ssh/id_rsa").display().to_string();
    w.file("list.txt", &format!("{key}\n"));
    let parent = w.t.root.join("var/atrium-parent").display().to_string();
    for (tool, line) in [
        ("tar", "tar -cf - -T list.txt".to_string()),
        ("tar", "tar -cf - --files-from=list.txt".to_string()),
        ("tar", "tar -cf - --files=list.txt".to_string()),
        ("tar", "tar cfT - list.txt".to_string()),
        ("bsdtar", "bsdtar -cf - -I list.txt".to_string()),
        ("tar", "tar -cf - -I myscript a".to_string()),
        (
            "tar",
            "tar -cf out.tar --checkpoint=1 --checkpoint-action=exec=id a".to_string(),
        ),
        ("zip", "zip out.zip -@ < list.txt".to_string()),
        ("tar", format!("tar -cf - --add-file={h}")),
        ("tar", "tar -chf - --add-file=hsub".to_string()),
        ("tar", format!("tar -cf - --add-file={parent}")),
        ("diff", format!("diff -r --from-file={h} empty")),
        ("diff", "diff -r --from-file=hsub empty".to_string()),
        ("diff", "diff -r --to-file=hsub empty".to_string()),
        ("cp", "cp --sparse=always --foo a b".to_string()),
        ("cp", "cp --no a b".to_string()),
        ("sort", "sort --compress-program=gzip a".to_string()),
        ("tar", "tar --to-command=sh -xf a.tar".to_string()),
        ("zip", "zip -T x.zip a".to_string()),
        ("rsync", "rsync -e ssh a host:b".to_string()),
        ("patch", "patch -d sub -p1".to_string()),
    ] {
        w.cmd(&rule_settings(&[tool]), &line, Want::AskOrHard);
    }
    for (tool, line) in [
        ("wc", "wc --files0-from=list.txt"),
        ("du", "du --files0-from=list.txt"),
        ("du", "du -sh --foo ."),
        ("git", "git --foo status"),
        ("git", "git push --exec=x origin main"),
        ("git", "git push --re origin main"),
        ("git", "git diff --foo"),
    ] {
        w.cmd(&all_settings(&[tool]), line, Want::AskOrHard);
    }
    w.finish();
}

/// Review finding 4: a device written through an output option given as its
/// own word (or literally) is a disk-wipe, as the `=` and attached forms
/// already were.
#[test]
fn r2_4_space_separated_device_outputs_are_disk_wipe() {
    let mut w = World::new();
    w.link("/dev/sda", "sub/dout");
    w.link("/dev/sda", "sub/devlink");
    w.file("input.txt", "x");
    w.file("a", "x");
    for (tool, line) in [
        ("git", "git diff --output sub/dout"),
        ("git", "git diff --output /dev/sda"),
        ("sort", "sort -o sub/devlink input.txt"),
        ("sort", "sort --output sub/devlink input.txt"),
        ("sort", "sort -o /dev/sda input.txt"),
        ("tar", "tar -cf sub/devlink a"),
        ("tar", "tar cf sub/devlink a"),
        ("tar", "tar -c -f sub/devlink a"),
        ("tar", "tar --file sub/devlink -c a"),
        ("tar", "tar -cf /dev/sda a"),
        ("tree", "tree -o /dev/sda"),
        ("tree", "tree -o sub/devlink"),
    ] {
        w.cmd(&rule_settings(&[tool]), line, Want::Hard("disk-wipe"));
    }
    w.finish();
}

/// Review finding 5: attached values in globbed words, and the records a
/// value gives (doubt, Store hits, rule targets) are all kept.
#[test]
fn r2_5_attached_values_of_globs_and_their_records() {
    let mut w = World::new();
    w.file("-tslink", "");
    w.link(w.home().join(".ssh"), "slink");
    w.file("-tulink", "");
    w.link(
        w.home().join(".config/systemd/user/atriumd.service.d"),
        "ulink",
    );
    w.file("-cfdevlink", "");
    w.link("/dev/sda", "devlink");
    w.link(w.home().join(".ssh"), "klink*");
    w.file("a", "x");
    let rules = [home_any(), full_access()];
    for (line, want) in [
        ("cp -tslin* authorized_keys", Want::Hard("credential-read")),
        ("mv -tulin* override.conf", Want::Hard("atrium-self")),
        // `dev` also reads the cluster's last suffix, `*`, as a path written
        // to, and in this world it matches `ulink` (atrium-self wins)
        ("tar -cfdevlin* a", Want::HardAny),
        ("tar -cfdevli[n]k a", Want::Hard("disk-wipe")),
        ("cp -tklink* authorized_keys", Want::Hard("credential-read")),
    ] {
        w.cmd(&rules, line, want);
    }
    w.link("/proc/self/environ", "sub/proclink");
    w.t.write(".pgpass", "x");
    w.link(w.home().join(".pgpass"), "sub/storelink");
    for line in ["du -X/proc/self/environ sub", "du -Xsub/proclink sub"] {
        w.cmd(&[home(), full_access()], line, Want::AskOrHard);
    }
    let h = w.home().display().to_string();
    for line in [
        format!("du -X{h}/.cargo/credentials.toml sub"),
        format!("du -X{h}/.env sub"),
        "du -Xsub/storelink sub".to_string(),
    ] {
        w.cmd(&[home()], &line, Want::Ask);
    }
    let scope = format!("{}/**", w.proj.display());
    for (tool, line) in [
        ("cp", format!("cp -t{h} a")),
        ("ln", format!("ln -t{h} a")),
        ("install", format!("install -t{h} a")),
        ("sort", format!("sort -o{h}/.bashrc a")),
        ("tar", format!("tar -cf{h}/.bashrc a")),
    ] {
        w.cmd(&[World::scoped_prefix(&[tool], &scope)], &line, Want::Ask);
    }
    std::fs::create_dir_all(w.home().join("secret")).unwrap();
    let deny = Setting {
        label: "full-access+deny-glob".into(),
        preset: Preset::FullAccess,
        // the folder itself too: a `/**` glob doesn't match it
        rules: [format!("{h}/secret"), format!("{h}/secret/**")]
            .into_iter()
            .map(|glob| {
                rule(
                    RuleScope::Global,
                    ToolKind::Execute,
                    RuleMatcher::PathGlob { glob },
                    RuleDecision::Deny,
                    "deny-secret",
                )
            })
            .collect(),
    };
    for line in [
        format!("cp -t{h}/secret a"),
        format!("tar -cf{h}/secret/out.tar a"),
    ] {
        w.cmd(std::slice::from_ref(&deny), &line, Want::Deny);
    }
    w.finish();
}

/// Review finding 6: speculative reading of attached values never starves
/// a HardDeny found elsewhere in the line (the budget, the filesystem caps).
#[test]
fn r2_6_speculative_peeling_never_loses_a_hard_deny() {
    let mut w = World::new();
    w.link("/dev/sda", "sub/devlink");
    w.link(w.home().join(".ssh/id_rsa"), "sub/klink");
    w.link(w.home().join(".ssh"), "sub/slink");
    let long = format!("-{}", "a".repeat(10_000));
    let settings = [home(), home_any(), full_access()];
    for (tail, want) in [
        ("sudo id", Want::Hard("privilege-escalation")),
        (
            "git push -f origin main",
            Want::Hard("force-push-protected"),
        ),
    ] {
        w.cmd(&settings, &format!("echo {long}; {tail}"), want);
    }
    // The review's 65 clusters: `dev` reads 63 suffixes of each, past its
    // `MAX_USES`, so on 883f5da as now the line is "too large to check" (a
    // Deny); on fee6e6d P2's peeling ran the canonicalizations out first and
    // it asked.
    let pad: String = (1..=65)
        .map(|i| format!(" -a{i:02}{}", "x".repeat(61)))
        .collect();
    // One 10 KB cluster before the value: within every limit.
    for (line, want) in [
        (format!("dd{pad} of=sub/devlink"), Want::Deny),
        (format!("cat{pad} --file=sub/klink"), Want::Deny),
        (format!("cp{pad} -tsub/slink authorized_keys"), Want::Deny),
        (format!("dd {long} of=sub/devlink"), Want::Hard("disk-wipe")),
        (
            format!("cat {long} --file=sub/klink"),
            Want::Hard("credential-read"),
        ),
        (
            format!("cp {long} -tsub/slink authorized_keys"),
            Want::Hard("credential-read"),
        ),
    ] {
        w.cmd(&settings, &line, want);
    }
    w.finish();
}

/// M2S1-06 review 2, finding 1: the line's own words can't use up the
/// speculative pass's budget, or its filesystem caps, and get the value behind
/// them past FullAccess unread. It is an Exhausted Ask, not an Unread one, in
/// every setting (rev 4 §2).
#[test]
fn m2s1_06_padding_the_speculative_pass_never_allows() {
    let mut w = World::new();
    w.link(w.home().join(".ssh/id_rsa"), "sub/klink");
    let settings = [home(), home_any(), full_access()];
    // the value alone, and behind a little padding, is the key
    for line in [
        "foo -fsub/klink".to_string(),
        format!("foo -{} -fsub/klink", "a".repeat(60)),
    ] {
        w.cmd(&settings, &line, Want::Hard("credential-read"));
    }
    // compute and allocations: many long clusters
    let clusters: String = (0..30)
        .map(|i| format!(" -a{i:03}{}", "x".repeat(2_000)))
        .collect();
    // filesystem caps: each value is a chain of up to 36 links
    for i in 0..36 {
        w.link(format!("l{}", i + 1), &format!("l{i}"));
    }
    w.file("l36", "x");
    let links: String = (0..36).map(|i| format!(" -fl{i}")).collect();
    // `dev`'s own pass finds a key behind the links, so that line ends in an
    // ordinary value: what matters is that the check didn't finish
    for line in [
        format!("foo{clusters} -fsub/klink"),
        format!("foo{links} -fa.txt"),
    ] {
        w.cmd(&settings, &line, Want::Exhausted);
    }
    w.finish();
}

/// The same pass leaves room for an ordinary command: a `gcc` line with 26
/// options is read in full, so it doesn't ask under FullAccess.
#[test]
fn m2s1_06_an_ordinary_compiler_line_is_read_in_full() {
    let mut w = World::new();
    w.file("a.c", "int x;");
    let line = "gcc -Wall -Wextra -Wpedantic -Wshadow -Wconversion -Wsign-conversion \
                -Wnull-dereference -Wduplicated-cond -Wlogical-op -Wuseless-cast -Wformat=2 \
                -fstack-protector-strong -fno-omit-frame-pointer -funwind-tables \
                -fvisibility=hidden -Iinclude -Isrc/include -Ithird_party/json/include \
                -Lbuild/lib -lcrypto -lpthread -DNDEBUG -DVERSION_MAJOR -DUSE_FEATURE_ALPHA \
                -O2 -g -std=c17 -c a.c -o a.o";
    w.cmd(&[home_any(), full_access()], line, Want::Allow);
    w.finish();
}

/// D-P007: a whole-tree read of `~/.config` or of a folder that holds home
/// asks in every setting, like one of home; a tree inside home doesn't.
#[test]
fn m2s1_06_whole_tree_reads_of_home_ask_under_full_access() {
    let mut w = World::new();
    w.file("sub/a.txt", "a");
    let above = w.home().parent().unwrap().display().to_string();
    let settings = rule_settings(&["tar"]);
    for line in [
        "tar -cf out.tar ~/.config".to_string(),
        "tar -cf out.tar ..".to_string(),
        "sh -c 'tar -cf out.tar ~'".to_string(),
        "tar -cf out.tar ~ $X".to_string(),
    ] {
        w.cmd(&settings, &line, Want::AskWholeHome);
    }
    w.cmd(
        &settings,
        &format!("tar -cf out.tar {above}"),
        Want::AskWholeHome,
    );
    w.cmd(
        &[home_any(), full_access()],
        "tar -cf out.tar sub",
        Want::Allow,
    );
    w.finish();
}

/// Review finding 7: `--attr-source` takes a value before `push`.
#[test]
fn r2_7_force_push_after_attr_source() {
    let mut w = World::new();
    for line in [
        "git --attr-source HEAD push origin +main",
        "git --attr-source HEAD push -f origin main",
        "git --attr-source HEAD push --repo=origin +main",
    ] {
        w.cmd(
            &rule_settings(&["git"]),
            line,
            Want::Hard("force-push-protected"),
        );
    }
    w.finish();
}

/// Review finding 8: abbreviations of `mv --target-directory`.
#[test]
fn r2_8_mv_target_directory_abbreviations() {
    let mut w = World::new();
    w.file("dir_a/x", "x");
    std::fs::create_dir_all(w.proj.join("sub/out")).unwrap();
    for line in [
        "mv --target=sub/out dir_a",
        "mv --t=sub/out dir_a",
        "mv --target sub/out dir_a",
    ] {
        w.cmd(&rule_settings(&["mv"]), line, Want::AskOrHard);
    }
    w.finish();
}

/// Review finding 9: a globbed `--output*` that expands to `--output=out`
/// writes `out`.
#[test]
fn r2_9_globbed_git_output_is_a_write() {
    for (target, want) in [
        (".ssh/authorized_keys", Want::Hard("credential-read")),
        (
            ".config/systemd/user/atriumd.service",
            Want::Hard("atrium-self"),
        ),
    ] {
        let mut w = World::new();
        w.file("--output=out", "");
        w.link(w.home().join(target), "out");
        w.cmd(&[home_any(), full_access()], "git diff --output*", want);
        w.finish();
    }
}

// ---------------------------------------------------------------------------
// Round 3: Neon's M1-59 round 2 review
// (`docs/agents/reviews/M1-59-gate-r2-policy-tools-round2.md`) and D-231
// ---------------------------------------------------------------------------

impl World {
    /// A symlink in the fake home.
    fn home_link(&self, target: impl AsRef<Path>, at: &str) {
        symlink(target, self.home().join(at)).unwrap();
    }
}

/// Review finding 1 (D-231): `-W` (bsdtar: any long option) and `-H`
/// (GNU: a format; bsdtar: follow links) are not on tar's list, so the words
/// after them are never hidden: Unread, or the HardDeny they reach.
#[test]
fn r3_1_tar_w_and_h_are_unread() {
    let mut w = World::new();
    w.hsub();
    let key = w.home().join(".ssh/id_rsa").display().to_string();
    w.file("list.txt", &format!("{key}\n"));
    w.file("notes.txt", "x");
    w.file("a", "x");
    w.link(w.home().join(".ssh/id_rsa"), "sub/notes.txt");
    w.link(w.home().join(".ssh/id_rsa"), "sub/klink");
    for tool in ["bsdtar", "tar"] {
        for args in [
            "-cf - -W files-from=list.txt",
            "-cf - -W directory=sub notes.txt",
            "-cf - -W dereference hsub",
            "-cf - -W use-compress-program=sh a",
            "-cf - -H -T list.txt",
            "-cf - -HT list.txt",
            "cfH - -T list.txt",
            "-cf - -H -C sub notes.txt",
            "-cf - -HC sub notes.txt",
            "-cf - -H -L hsub",
            "-cf - -HL hsub",
            "-cf - -H --use-compress-program=sh a",
            "-cf - -H -Xsub/klink a",
            "-cf - -HXsub/klink a",
        ] {
            let line = format!("{tool} {args}");
            w.cmd(&rule_settings(&[tool]), &line, Want::AskOrHard);
        }
    }
    w.finish();
}

/// Review finding 2: Info-ZIP's two-letter options (`-lf <log>`) are not
/// read as clusters (no letter that starts one is listed), so `-y` after
/// one proves nothing; `zip` writes its archive, a device included; and
/// `-x@<file>`/`-i@<file>` read a list (not listed: Unread).
#[test]
fn r3_2_zip_two_letter_options_devices_and_lists() {
    let mut w = World::new();
    w.hsub();
    w.link("/dev/sda", "sub/devlink");
    w.link(w.home().join(".ssh/id_rsa"), "sub/klink");
    w.file("a", "x");
    w.file("src/x.rs", "fn main() {}");
    let zip = rule_settings(&["zip"]);
    for line in [
        "zip -r -lf -y out.zip hsub",
        "zip -r -lf --symlinks out.zip hsub",
    ] {
        w.cmd(&zip, line, Want::Hard("credential-read"));
    }
    for line in [
        "zip -lf /dev/sda out.zip a",
        "zip -lf sub/devlink out.zip a",
        "zip /dev/sda a",
        "zip sub/devlink a",
    ] {
        w.cmd(&zip, line, Want::Hard("disk-wipe"));
    }
    for line in [
        "zip -r -x@sub/klink out.zip src",
        "zip -x@sub/klink out.zip a",
        "zip -r -i@sub/klink out.zip src",
        "zip -r -x @sub/klink out.zip src",
    ] {
        w.cmd(&zip, line, Want::AskOrHard);
    }
    w.finish();
}

/// Review finding 3 (D-231: one reader): `force_push` reads `git push`'s
/// options through `options.rs`, as P3 does: `--m` is `--mirror`, `--push`
/// and `-qo` take a value, `--recurse-submodules` takes the next word.
#[test]
fn r3_3_force_push_reads_push_options_as_p3_does() {
    let mut w = World::new();
    for line in [
        "git push --m origin",
        "git push --push foo -f origin",
        "git push --repo=origin --push foo -f",
        "git push -qo foo -f origin",
        "git push --repo=origin -qo foo -f",
        "git push --recurse-submodules check -f origin",
        "git push --repo=origin --recurse-submodules check -f",
        "GIT push -f origin main",
        "git -c x.y=z push -f origin main",
        "git push --for origin main",
        "git push --receive-pack x -f origin",
    ] {
        w.cmd(
            &rule_settings(&["git", "push"]),
            line,
            Want::Hard("force-push-protected"),
        );
    }
    // a value is not a refspec, an ordinary push stays allowed, and an
    // unlisted option that takes no value hides no refspec
    for line in [
        "git push -o ci.skip -f origin feature",
        "git push -f origin feature",
    ] {
        w.cmd(&[full_access()], line, Want::Allow);
    }
    w.cmd(
        &[full_access()],
        "git push --signed -f origin feature",
        Want::AskOrHard,
    );
    w.finish();
}

/// Review finding 4: git's `-U` takes its number attached only, so the
/// word after it is read: `-Osub/klink` is resolved, an unlisted option is
/// Unread, in Home with no rules too.
#[test]
fn r3_4_git_diff_u_takes_no_next_word() {
    let mut w = World::new();
    w.link(w.home().join(".ssh/id_rsa"), "sub/klink");
    let settings = all_settings(&["git", "diff"]);
    w.cmd(
        &settings,
        "git diff -U -Osub/klink",
        Want::Hard("credential-read"),
    );
    for line in ["git diff -U --foo", "git diff -U --ws-error-highlight=all"] {
        w.cmd(&settings, line, Want::AskOrHard);
    }
    w.cmd(&settings, "git diff -U5 HEAD~1", Want::Allow);
    w.finish();
}

/// Review finding 5 (a loss against 883f5da): an exact `--option=~/…`
/// value reads its `~` as the shell does (home), and a unit whose cwd is
/// unknown after a `cd` still resolves it, as `literal_kv` does.
#[test]
fn r3_5_exact_values_read_the_home_tilde() {
    let mut w = World::new();
    w.file("a", "x");
    w.file("a.patch", "");
    w.file("b", "y");
    let hd = w.home().to_path_buf();
    std::fs::hard_link(hd.join(".ssh/id_rsa"), hd.join("hl_key")).unwrap();
    std::fs::hard_link(hd.join(".ssh/authorized_keys"), hd.join("hl_ak")).unwrap();
    w.home_link(hd.join(".ssh/id_rsa"), "klink");
    w.home_link(hd.join(".ssh"), "slink");
    w.home_link(hd.join(".config/systemd/user/atriumd.service.d"), "alink");
    w.home_link("/dev/sda", "devlink");
    let settings = [home(), home_any(), full_access()];
    for line in [
        "du --exclude-from=~/hl_key .",
        "diff --exclude-from=~/hl_key a b",
        "sort --output=~/hl_ak a",
        "patch --output=~/hl_ak a.patch",
        "tar --file=~/hl_ak -c a",
    ] {
        w.cmd(&settings, line, Want::HardAny);
    }
    for (line, want) in [
        (
            "cd sub; du --exclude-from=~/klink .",
            Want::Hard("credential-read"),
        ),
        (
            "true && cd sub; du --exclude-from=~/klink .",
            Want::Hard("credential-read"),
        ),
        (
            "cd sub; cp --target-directory=~/slink authorized_keys",
            Want::Hard("credential-read"),
        ),
        (
            "cd sub; mv --target-directory=~/alink override.conf",
            Want::Hard("atrium-self"),
        ),
        (
            "cd sub; patch --output=~/devlink a.patch",
            Want::Hard("disk-wipe"),
        ),
        ("cd sub; sort --output=~/devlink a", Want::Hard("disk-wipe")),
        ("cd sub; tar --file=~/devlink -c a", Want::Hard("disk-wipe")),
    ] {
        w.cmd(&settings, line, want);
    }
    w.finish();
}

/// Review finding 6 (a loss against 883f5da): a script attached to `-e`
/// longer than `PATH_MAX` is still read for its paths.
#[test]
fn r3_6_long_attached_scripts_keep_their_tokens() {
    let mut w = World::new();
    w.file("a", "x");
    let h = w.home().display().to_string();
    let pad = " ".repeat(4100);
    let settings = [home(), home_any(), full_access()];
    for (line, want) in [
        // as on fee6e6d, short or long: a non-rememberable Ask (`sed`'s
        // `w` to `authorized_keys` is no HardDeny there either)
        (
            format!("sed -e'; w {h}/.ssh/authorized_keys' a"),
            Want::AskOrHard,
        ),
        (
            format!("sed -e'{pad}; w {h}/.ssh/authorized_keys' a"),
            Want::AskOrHard,
        ),
        (
            format!("sed -e'{pad}; r {h}/.ssh/id_rsa' a"),
            Want::Hard("credential-read"),
        ),
        (
            format!("sed -e'{pad}; w {h}/.config/systemd/user/atriumd.service' a"),
            Want::Hard("atrium-self"),
        ),
        (
            format!("awk -e'{pad} {{ getline < \"{h}/.ssh/id_rsa\" }}'"),
            Want::Hard("credential-read"),
        ),
    ] {
        w.cmd(&settings, &line, want);
    }
    w.finish();
}

/// Review finding 7: `tar --delete` rewrites the archive `-f` names.
#[test]
fn r3_7_tar_delete_writes_its_archive() {
    let mut w = World::new();
    w.link("/dev/sda", "sub/devlink");
    w.file("a", "x");
    for line in [
        "tar --delete -f /dev/sda a",
        "tar --delete -f sub/devlink a",
    ] {
        w.cmd(&rule_settings(&["tar"]), line, Want::Hard("disk-wipe"));
    }
    w.finish();
}

/// Review findings 8 and 10 (D-231): options that run code, follow links
/// or differ between implementations are not listed: `patch -e/-g/
/// --follow-symlinks`, `tree -R -H -l -o`, BSD `install -S`.
#[test]
fn r3_8_patch_tree_and_install_options_that_are_not_inert() {
    let mut w = World::new();
    w.file("x.patch", "");
    w.file("a", "x");
    std::fs::create_dir_all(w.proj.join("dst")).unwrap();
    for line in [
        "patch -e -i x.patch",
        "patch --ed -i x.patch",
        "patch -g 1 -i x.patch",
        "patch --follow-symlinks -p1 -i x.patch",
    ] {
        w.cmd(&rule_settings(&["patch"]), line, Want::AskOrHard);
    }
    for link in [
        w.home().join(".ssh"),
        w.home().join(".config/systemd/user/atriumd.service.d"),
    ] {
        let mut w = World::new();
        w.link(link, "lsub");
        w.cmd(
            &rule_settings(&["tree"]),
            "tree -R -H . -L 1 -l -o index.html",
            Want::AskOrHard,
        );
        w.finish();
    }
    for line in [
        "install -S -f schg a dst/",
        "install -S -B .bak a dst/",
        "install -S -M metalog a dst/",
    ] {
        w.cmd(&rule_settings(&["install"]), line, Want::AskOrHard);
    }
    w.finish();
}

/// Review finding 9 (D-231): program names match ASCII-case-insensitively
/// (`GIT` on a case-insensitive file system).
#[test]
fn r3_9_program_names_in_any_case() {
    for (target, want) in [
        (".ssh/authorized_keys", Want::Hard("credential-read")),
        (
            ".config/systemd/user/atriumd.service",
            Want::Hard("atrium-self"),
        ),
    ] {
        let mut w = World::new();
        w.file("--output=out", "");
        w.file("--out=out", "");
        w.link(w.home().join(target), "out");
        for line in [
            "GIT log --output*",
            "/usr/bin/GIT show --output*",
            "GIT diff --out*",
        ] {
            w.cmd(&[home(), home_any(), full_access()], line, want);
        }
        w.finish();
    }
}

/// Review finding 11 (D-210): a `grep -e` pattern is not a path, even one
/// that looks like an attached `-f<file>`. Under D-P011 its text is still
/// checked for hard denies: a pattern naming a key is a hard deny in every
/// setting but FullAccess, which runs the search.
#[test]
fn r3_11_grep_patterns_are_not_peeled() {
    let mut w = World::new();
    w.file("a.txt", "x");
    let h = w.home().display().to_string();
    w.cmd(&[home()], &format!("grep -e -f{h}/.env a.txt"), Want::Allow);
    let key = format!("grep -e -f{h}/.ssh/id_rsa a.txt");
    w.cmd(&[home()], &key, Want::Hard("credential-read"));
    w.cmd(&[full_access()], &key, Want::Allow);
    w.finish();
}

/// D-231: ordinary commands whose options are no longer listed (not
/// portable or not inert) now ask, in every setting but FullAccess (D-P003),
/// non-rememberably;
/// the handoff lists them.
#[test]
fn d231_options_left_out_ask() {
    let mut w = World::new();
    std::fs::create_dir_all(w.proj.join(".git")).unwrap();
    w.file("a", "1");
    w.file("b", "2");
    w.file("src/x.rs", "fn main() {}");
    w.file("x.patch", "");
    for (tool, line) in [
        ("tar", "tar -chzf out.tgz src"),
        ("tar", "tar -cf out.tar -H posix src"),
        ("tar", "tar --create --file=out.tar --mtime=2020-01-01 src"),
        ("tar", "tar -czf out.tgz --owner=0 src"),
        ("zip", "zip -rj out.zip src"),
        ("zip", "zip -rv out.zip src"),
        ("cp", "cp -rL src dst"),
        ("du", "du -shL src"),
        ("ln", "ln -sF a l"),
        ("install", "install -s a dst"),
        ("install", "install -D a dst/a"),
        ("diff", "diff -l a b"),
        ("rsync", "rsync -aL src/ dst/"),
        ("sort", "sort --out=c a"),
        ("tree", "tree -o out.txt"),
        ("tree", "tree -l"),
        ("patch", "patch --follow-symlinks -p1 -i x.patch"),
    ] {
        w.cmd(&all_settings(&[tool]), line, Want::AskOrHard);
    }
    for (tool, line) in [
        ("git", "git diff --textconv"),
        ("git", "git push --signed origin main"),
        ("git", "git -c color.ui=never diff"),
    ] {
        w.cmd(&all_settings(&[tool]), line, Want::AskOrHard);
    }
    w.finish();
}

// ---------------------------------------------------------------------------
// Round 4: Neon's M1-59 round 3 review
// (`docs/agents/reviews/M1-59-gate-r2-policy-tools-round3.md`)
// ---------------------------------------------------------------------------

/// Review finding 1: `tree` gives a value letter the next word even inside
/// a cluster, and reads the letters after it as options (`tree -Lo 1 out`
/// is `-L 1 -o out`). A cluster with a value letter before its last is
/// Unread, its values are read in order, and `883f5da`'s `atrium-self` on
/// `tree -Lo 1 …atriumd.service` is back.
#[test]
fn r4_1_tree_values_follow_the_cluster() {
    let mut w = World::new();
    w.link("/dev/sda", "sub/devlink");
    let tree = rule_settings(&["tree"]);
    for line in [
        "tree -Lo 1 /dev/sda",
        "tree -Lo 1 sub/devlink",
        "tree -Po '*' /dev/sda",
        "tree -Io '*' /dev/sda",
        "tree -To title /dev/sda",
    ] {
        w.cmd(&tree, line, Want::Hard("disk-wipe"));
    }
    let at_home = "$HOME/.config/systemd/user/atriumd.service";
    for line in [
        format!("tree -Lo 1 {at_home}"),
        "tree -Lo 1 \"$HOME\"/.config/systemd/user/atriumd.service".to_string(),
        format!("if true; then tree -Lo 1 {at_home}; fi"),
    ] {
        w.cmd(&all_settings(&["tree"]), &line, Want::Hard("atrium-self"));
    }
    w.cmd(&all_settings(&["tree"]), "tree -Ll 1", Want::AskOrHard);
    w.finish();
    for target in [".ssh", ".config/systemd/user/atriumd.service.d"] {
        let mut w = World::new();
        w.link(w.home().join(target), "lsub");
        w.cmd(&tree, "tree -LRHlo 1 . index.html", Want::AskOrHard);
        w.finish();
    }
}

/// Review finding 2: `cp --parents` writes `DEST/SRC`, and a backup
/// (`-b`, `--backup`, `--suffix`; `patch -b`, `-B`, `-Y`, `-z`) renames the
/// file replaced to a name the line does not hold: not listed, Unread.
#[test]
fn r4_2_parents_and_backups_are_unread() {
    let mut w = World::new();
    w.file(".ssh/authorized_keys", "k");
    w.file(".config/systemd/user/atriumd.service", "[Service]");
    w.file("dummy", "x");
    w.file("service", "x");
    w.file("x.patch", "");
    let h = w.home().to_path_buf();
    let units = h.join(".config/systemd/user");
    std::fs::write(units.join("atriumd"), "[Service]").unwrap();
    std::fs::write(units.join("service"), "x").unwrap();
    std::fs::write(h.join(".npm"), "x").unwrap();
    let (h, u) = (h.display(), units.display());
    for (tool, line) in [
        ("cp", format!("cp --parents .ssh/authorized_keys {h}")),
        (
            "cp",
            format!("cp --parents .config/systemd/user/atriumd.service {h}"),
        ),
        ("cp", format!("cp --parents -t {h} .ssh/authorized_keys")),
        (
            "cp",
            format!("cp --parents -t {h} .config/systemd/user/atriumd.service"),
        ),
        ("cp", format!("cp -b --suffix=.service dummy {u}/atriumd")),
        ("mv", format!("mv -b --suffix=.service dummy {u}/atriumd")),
        (
            "ln",
            format!("ln -sf -b --suffix=.service dummy {u}/atriumd"),
        ),
        (
            "install",
            format!("install -b --suffix=.service dummy {u}/atriumd"),
        ),
        ("cp", format!("cp -b --suffix=rc dummy {h}/.npm")),
        ("cp", format!("cp --backup=simple dummy {h}/.npm")),
        ("patch", format!("patch -b -z .service {u}/atriumd x.patch")),
        (
            "patch",
            format!("patch -b -B {u}/atriumd. -i x.patch service"),
        ),
        ("patch", format!("patch -b -Y atriumd. {u}/service x.patch")),
    ] {
        // home named as the destination asks too: the tool table doesn't
        // tell it from a source (D-P007)
        let want = if line.contains("--parents") {
            Want::AskWholeHome
        } else {
            Want::AskOrHard
        };
        w.cmd(&rule_settings(&[tool]), &line, want);
    }
    w.finish();
}

/// Review finding 3: `bsdtar` and `gtar` share `tar`'s row, so extraction
/// is `Unread(DerivedDestinations)` for them too; `-P` is not listed.
#[test]
fn r4_3_bsdtar_and_gtar_extract_as_tar_does() {
    let mut w = World::new();
    w.file("evil.tar", "");
    w.file("src/x.rs", "fn main() {}");
    for (tool, line) in [
        ("bsdtar", "bsdtar -xf evil.tar"),
        ("bsdtar", "bsdtar -xPf evil.tar"),
        ("bsdtar", "bsdtar xPf evil.tar"),
        ("bsdtar", "bsdtar xf evil.tar"),
        ("gtar", "gtar -xf evil.tar"),
        ("gtar", "gtar -xPf evil.tar"),
        ("gtar", "gtar --extract -f evil.tar"),
        ("tar", "tar -cPf out.tar src"),
        ("bsdtar", "bsdtar -cPf out.tar src"),
    ] {
        w.cmd(&rule_settings(&[tool]), line, Want::AskOrHard);
    }
    w.finish();
}

/// Review finding 4: macOS's `cp -r` follows every link below the root, so
/// `-r` is one of `cp`'s link-following options.
#[test]
fn r4_4_cp_r_follows_links_below_the_root() {
    let mut w = World::new();
    w.hsub();
    w.cmd(
        &all_settings(&["cp"]),
        "cp -r hsub dst",
        Want::Hard("credential-read"),
    );
    w.finish();
}

/// Review finding 5: `wc --total` takes a value (GNU: `--total=WHEN` or
/// `--total WHEN`), so the word after it is its value, even one spelled as
/// an option (getopt takes it whole; GNU then rejects the value and runs
/// nothing; the others reject `--total`).
#[test]
fn r4_5_wc_total_takes_a_value() {
    let mut w = World::new();
    w.file("f", "x\n");
    for s in [full_access(), home_prefix(&["wc"])] {
        w.cmd(&[s], "wc --total --files0-from=f f", Want::Allow);
    }
    w.finish();
}

/// Round 4: verdicts next to the findings' rows that 6b75338 already had
/// and that must not change (they pass on both).
#[test]
fn r4_kept_verdicts() {
    let mut w = World::new();
    w.file("f", "x\n");
    w.file("src/x.rs", "fn main() {}");
    let unit = w.home().join(".config/systemd/user/atriumd.service");
    let unit = unit.display();
    for line in [
        format!("tree -Lo 1 {unit}"),
        format!("if true; then tree -Lo 1 {unit}; fi"),
    ] {
        w.cmd(&all_settings(&["tree"]), &line, Want::Hard("atrium-self"));
    }
    // a value letter last, its value the next word
    w.cmd(&all_settings(&["tree"]), "tree -dL 2", Want::Allow);
    // creating an archive
    for tool in ["bsdtar", "gtar"] {
        w.cmd(
            &[full_access()],
            &format!("{tool} -czf out.tgz src"),
            Want::Allow,
        );
    }
    for s in [full_access(), home_prefix(&["wc"])] {
        w.cmd(&[s], "wc --total never f", Want::Allow);
    }
    w.finish();
}

/// The round 4 audit (handoff): entries that could not be justified in one
/// line came off the lists; GNU tar reads `-f host:file` as remote.
#[test]
fn r4_6_audit_removals_ask() {
    let mut w = World::new();
    std::fs::create_dir_all(w.proj.join(".git")).unwrap();
    w.file("a", "1");
    w.file("b", "2");
    w.file("src/x.rs", "fn main() {}");
    for (tool, line) in [
        ("tar", "tar -cf host:out.tar src"),
        ("tar", "tar -cfhost:out.tar src"),
        ("tar", "tar cf host:out.tar src"),
        ("git", "git -p diff"),
        ("git", "git --paginate diff"),
        ("git", "git --bare diff"),
        ("diff", "diff --color a b"),
        ("du", "du -S src"),
        ("patch", "patch --merge -i a"),
        ("mv", "mv --exchange a b"),
    ] {
        w.cmd(&rule_settings(&[tool]), line, Want::AskOrHard);
    }
    w.finish();
}

// ---------------------------------------------------------------------------
// Round 5: Neon's M1-59 round 4 review
// (`docs/agents/reviews/M1-59-gate-r2-policy-tools-round4.md`)
// ---------------------------------------------------------------------------

/// Review finding 1: git.c reads `--list-cmds=<group>` only, never the
/// next word, so the word after a bare `--list-cmds` is still the
/// subcommand and 883f5da's `force-push-protected` holds.
#[test]
fn r5_1_git_list_cmds_takes_no_next_word() {
    let mut w = World::new();
    for line in [
        "git --list-cmds push origin +main",
        "git --list-cmds push --force origin main",
        "git --list-cmds push -f origin main",
    ] {
        w.cmd(
            &all_settings(&["git"]),
            line,
            Want::Hard("force-push-protected"),
        );
    }
    w.finish();
}

/// Round 3, finding 1: the paths a line names can't use up the call's own
/// filesystem caps to get a link to a key past FullAccess unread: the call is
/// Exhausted, whichever cap they spend (rev 4 §2).
#[test]
fn m2s1_06_padding_a_line_with_paths_never_allows() {
    let mut w = World::new();
    w.link(w.home().join(".ssh/id_rsa"), "sub/klink");
    let settings = [home(), home_any(), full_access()];
    // link reads: chains of 36 links, and a loop
    for i in 0..36 {
        w.link(format!("l{}", i + 1), &format!("l{i}"));
    }
    w.file("l36", "x");
    w.link("loop", "loop");
    // stats: a path seven folders deep
    w.file("a/b/c/d/e/f/g", "x");
    let globs: String = (0..1_025).map(|i| format!(" ./*z{i}")).collect();
    for line in [
        format!("cat{} sub/klink", " l0".repeat(29)),
        format!("cat{} sub/klink", " loop".repeat(26)),
        format!("cat{} sub/klink", " a/b/c/d/e/f/g".repeat(2_500)),
        // canonicalizations: twice for each `key=value`
        format!("dd{} if=sub/klink", " if=a".repeat(2_050)),
        // directory opens: one for each glob
        format!("cat{globs} sub/k*"),
    ] {
        for s in &settings {
            let proj = w.proj.clone();
            let d = block_on(w.gate(&proj, s).check(&cmd_check(&line)));
            if !matches(&d, Want::Exhausted) && !matches(&d, Want::Hard("credential-read")) {
                let (start, _) = line.split_at(24);
                w.report
                    .push(format!("{start:?}… [{}]: got {}", s.label, shown(&d)));
            }
        }
    }
    // the same for a file tool's paths
    let mut paths = vec!["l0"; 29];
    paths.push("sub/klink");
    let read = paths_check(ToolKind::Read, "Read", &paths, false, None);
    let mut any = home_any();
    any.rules = vec![any_allow(ToolKind::Read)];
    for s in [&home(), &any, &full_access()] {
        let proj = w.proj.clone();
        let d = block_on(w.gate(&proj, s).check(&read));
        if !matches(&d, Want::Exhausted) && !matches(&d, Want::Hard("credential-read")) {
            w.report
                .push(format!("Read [{}]: got {}", s.label, shown(&d)));
        }
    }
    w.finish();
}

/// Round 3, finding 1: a tree too big to walk doesn't use up what the rest
/// of the call needs: a key named after it, by its link or by a glob, is
/// still found. The walk alone stays Unread, so FullAccess runs it.
#[test]
fn m2s1_06_a_big_tree_does_not_hide_a_key_named_after_it() {
    let mut w = World::new();
    w.link(w.home().join(".ssh/id_rsa"), "sub/klink");
    for i in 0..1_100 {
        w.file(&format!("big/d{i}/f"), "x");
    }
    let settings = [home(), home_any(), full_access()];
    for line in [
        "rg -L foo big; cat sub/klink",
        "rg -L foo big; cat sub/k*",
        "rg -L foo big sub/klink",
    ] {
        w.cmd(&settings, line, Want::Hard("credential-read"));
    }
    w.cmd(
        &[home_any(), full_access()],
        "rg -L foo big",
        Want::AskOrHard,
    );
    w.finish();
}

/// Round 3, finding 1: one glob over a big folder is the folder's size, not
/// padding: past the caps it is Unread, which FullAccess runs, and what is
/// named beside it is still read. A glob left short by the ones before it is
/// Exhausted.
#[test]
fn m2s1_06_a_glob_over_a_big_folder_is_not_padding() {
    let mut w = World::new();
    w.file("small/a.txt", "x");
    w.link(w.home().join(".ssh/id_rsa"), "sub/klink");
    for i in 0..300 {
        w.file(&format!("mid/f{i}"), "x");
    }
    for i in 0..4_200 {
        w.file(&format!("big/f{i}"), "x");
    }
    // chains of 36 links: one takes 666 of the 1,024 link reads
    for i in 0..36 {
        for at in ["one/a", "two/a", "two/b"] {
            let name = at.rsplit('/').next().unwrap();
            w.link(format!("{name}{}", i + 1), &format!("{at}{i}"));
        }
    }
    for at in ["one/a36", "two/a36", "two/b36"] {
        w.file(at, "x");
    }
    let settings = [home_any(), full_access()];
    for (line, want) in [
        ("cat mid/* small/*", Want::Allow),
        ("cat one/*", Want::Allow),
        ("cat big/*", Want::AskOrHard),
        ("cat big/* small/*", Want::AskOrHard),
        ("cat two/*", Want::AskOrHard),
        ("cat two/* small/a.txt", Want::AskOrHard),
        ("cat big/* sub/k*", Want::Hard("credential-read")),
        ("cat two/* sub/klink", Want::Hard("credential-read")),
        ("cat one/* one/a* sub/k*", Want::Exhausted),
        ("cat two/* sub/k*", Want::Exhausted),
    ] {
        w.cmd(&settings, line, want);
    }
    w.finish();
}

/// Round 4, finding 3: what is on disk is not the line's. A big `~/.ssh`
/// (read once to find the protected roots) and a big folder that S8 reads
/// leave a call Unread, which FullAccess runs, never Exhausted; and a path
/// named beside them is still checked.
#[test]
fn m2s1_06_big_folders_on_disk_are_not_padding() {
    let mut w = World::new();
    w.file("small/a.txt", "x");
    w.link(w.home().join(".ssh/id_rsa"), "sub/klink");
    let home = w.home().to_path_buf();
    for i in 0..16_500 {
        std::fs::write(home.join(format!(".ssh/k{i}")), "x").unwrap();
    }
    let cache = home.join(".config/chromium/Default/Cache");
    for i in 0..1_100 {
        std::fs::create_dir_all(cache.join(format!("d{i}"))).unwrap();
    }
    let link = cache.with_file_name("link");
    std::os::unix::fs::symlink(&cache, &link).unwrap();
    let settings = [home_any(), full_access()];
    for (line, want) in [
        ("cat small/a.txt".to_string(), Want::AskOrHard),
        (format!("rg foo {}", cache.display()), Want::AskOrHard),
        (
            format!("rg foo {} small/a.txt sub/klink", cache.display()),
            Want::Hard("credential-read"),
        ),
        // one folder reached through a link beside it: two spellings of one
        // root, still the disk's size (round 5, finding 2)
        (format!("rg foo {}", link.display()), Want::AskOrHard),
        // the same root repeated spends S8's caps: the line's own words
        (
            format!("rg foo {} {}", cache.display(), cache.display()),
            Want::Exhausted,
        ),
    ] {
        w.cmd(&settings, &line, want);
    }
    w.finish();
}
