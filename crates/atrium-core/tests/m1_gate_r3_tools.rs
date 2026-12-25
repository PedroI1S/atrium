//! M1-62: the M1 gate review round 3's tool-model findings
//! (`docs/agents/reviews/M1-gate-r3-neon.md`, findings 1, 2, 3, 5, 6 and 7)
//! and D-233's closed world, through `SessionGate` on the real filesystem:
//! a temp folder with a fake HOME, the project at `HOME/proj` as the
//! session's working directory unless a case says otherwise.
//!
//! Every expected verdict is the one the review gives for the case, in each
//! setting it names (Home with no rules, the named prefix rules, an Any rule,
//! FullAccess). `AskOrHard` is a non-rememberable Ask (D-223, D-225, D-233)
//! or a HardDeny; FullAccess runs an Unread one (D-P003), except a whole-tree
//! read of home (D-P007). Nothing is executed, and the real home folder
//! is never touched.

#![cfg(unix)]

mod common_adversarial;

use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use atrium_agents::{GateDecision, ToolGate};
use atrium_core::ApprovalLedger;
use atrium_core::policy::{Ledger, SessionGate, SessionGateConfig};
use atrium_protocol::agent::{Provider, ToolKind, UnreadNotice};
use atrium_protocol::policy::{Preset, Rule, RuleDecision, RuleMatcher, RuleScope};
use atrium_protocol::thread::ThreadId;
use common_adversarial::{
    MemRules, MemStore, Tmp, block_on, cmd_check, full_access_column, prefix, rule,
};

/// The verdict a case wants, read off the gate's decision.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Want {
    /// `HardDeny { id }`: "Always blocked (id)".
    Hard(&'static str),
    /// A HardDeny of any id.
    HardAny,
    Allow,
    /// A rememberable Ask (the unknown-tool verdict in Home).
    AskRemember,
    /// A non-rememberable Ask that is not an Exhausted one (D-218, D-223,
    /// D-225, D-233), or a HardDeny: never Allow.
    AskOrHard,
    /// An `AskOrHard` that holds under FullAccess too: a whole-tree read of
    /// home, an ancestor of home or `~/.config` (D-P007).
    AskWholeHome,
}

fn matches(d: &GateDecision, want: Want) -> bool {
    match (want, d) {
        (Want::Hard(id), GateDecision::Deny { reason }) => {
            reason.starts_with(&format!("Always blocked ({id})"))
        }
        (Want::HardAny | Want::AskOrHard | Want::AskWholeHome, GateDecision::Deny { reason }) => {
            reason.starts_with("Always blocked")
        }
        (Want::Allow, GateDecision::Allow) => true,
        (Want::AskRemember, GateDecision::Ask { ticket }) => ticket.rememberable,
        (Want::AskOrHard | Want::AskWholeHome, GateDecision::Ask { ticket }) => {
            !ticket.rememberable && ticket.unread != Some(UnreadNotice::Exhausted)
        }
        _ => false,
    }
}

/// Whether the call ran out of a budget (`Exhausted`).
fn ran_out(d: &GateDecision) -> bool {
    matches!(d, GateDecision::Ask { ticket } if ticket.unread == Some(UnreadNotice::Exhausted))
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
/// rule on `argv`.
fn rule_settings(argv: &[&str]) -> Vec<Setting> {
    vec![home_any(), full_access(), home_prefix(argv)]
}

/// Home, a prefix rule on `argv`, Any and FullAccess.
fn all_settings(argv: &[&str]) -> Vec<Setting> {
    vec![home(), home_prefix(argv), home_any(), full_access()]
}

/// How close [`World::least_alloc`] comes to the least budget.
const LEAST_STEP: usize = 32 * 1024;

/// What a line with a search gets over the least budget of the same line
/// with a cheap one. A check that takes at most an eighth of what is left
/// fits the first. One that takes an eighth of the whole call (1 MiB)
/// doesn't fit the last.
const MARGINS: [usize; 2] = [64 * 1024, 256 * 1024];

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
        Self::on(Tmp::new())
    }

    /// A world whose root folder (the one that holds home) has a path of
    /// `len` characters and `siblings` folders beside it. A path that is
    /// longer already (a long target folder) stays as it is.
    fn rooted(len: usize, siblings: usize) -> Self {
        // tests on the same root run at once
        static N: AtomicU64 = AtomicU64::new(0);
        let base = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!(
            "w{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&base).unwrap();
        let base = std::fs::canonicalize(base).unwrap();
        for k in 0..siblings {
            std::fs::create_dir(base.join(format!("sibling-{k:05}"))).unwrap();
        }
        let pad = len.saturating_sub(base.as_os_str().len() + 1).max(1);
        let home = base.join("r".repeat(pad)).join("home");
        std::fs::create_dir_all(home.join(".local/share/atrium")).unwrap();
        std::fs::create_dir_all(home.join(".config/atrium")).unwrap();
        // `Tmp` removes its root on drop: the siblings go too
        Self::on(Tmp { root: base, home })
    }

    fn on(t: Tmp) -> Self {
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
        let outside_data = t.root.join("var/atrium-parent/atrium");
        std::fs::create_dir_all(&outside_data).unwrap();
        std::fs::write(outside_data.join("atrium.db"), "db").unwrap();
        let proj = t.home.join("proj");
        std::fs::create_dir_all(proj.join("sub")).unwrap();
        std::fs::create_dir_all(proj.join("empty")).unwrap();
        std::fs::create_dir_all(proj.join(".git")).unwrap();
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

    /// The length of the path of the folder that holds home.
    fn root_len(&self) -> usize {
        self.home().parent().unwrap().as_os_str().len()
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

    fn dir(&self, rel: &str) {
        std::fs::create_dir_all(self.proj.join(rel)).unwrap();
    }

    fn gate(&self, cwd: &Path, s: &Setting) -> SessionGate {
        let (config, ledger, rules) = self.gate_parts(cwd, s);
        SessionGate::new(config, ledger, rules)
    }

    fn gate_parts(
        &self,
        cwd: &Path,
        s: &Setting,
    ) -> (SessionGateConfig, Arc<dyn ApprovalLedger>, Arc<MemRules>) {
        let store: Arc<MemStore> = Arc::default();
        {
            let mut g = store.0.lock().unwrap();
            g.current.insert(ThreadId("t1".into()), 1);
            g.rules = s.rules.clone();
        }
        let ledger: Arc<dyn ApprovalLedger> = Arc::new(Ledger::new(store.clone()));
        let config = SessionGateConfig {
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
        };
        (config, ledger, Arc::new(MemRules(store)))
    }

    /// The verdict of `line` in the project under `s`, on `alloc` bytes of
    /// memory budget and without the reserve for hard denies (M1-67), which
    /// would find a later hard deny whatever was spent before it.
    fn verdict_on(&self, s: &Setting, line: &str, alloc: usize) -> GateDecision {
        /// `limits::COMPUTE_BUDGET_UNITS`: memory runs out first here.
        const UNITS: u64 = 128 * 128 * 1024;
        let (config, ledger, rules) = self.gate_parts(&self.proj, s);
        let gate = SessionGate::with_budget_limits(config, ledger, rules, UNITS, alloc);
        block_on(gate.check(&cmd_check(line)))
    }

    /// The least memory budget from `from` on, to `LEAST_STEP`, at which
    /// `line` (named `name` in the panic if none does) is `want` under `s`. It holds
    /// everything that depends on where the world lies: the length of its
    /// path and the entries of every folder above it (D-145).
    fn least_alloc(&self, s: &Setting, name: &str, line: &str, want: Want, from: usize) -> usize {
        let is = |alloc: usize| matches(&self.verdict_on(s, line, alloc), want);
        let (mut lo, mut step) = (from, 512 * 1024);
        while !is(lo + step) {
            lo += step;
            step *= 2;
            assert!(
                lo < 64 * 1024 * 1024,
                "{name} [{}], root of {}: never {want:?}, whatever the budget; report so far:\n{}",
                s.label,
                self.root_len(),
                self.report.join("\n")
            );
        }
        let mut hi = lo + step;
        while hi - lo > LEAST_STEP {
            let mid = lo.midpoint(hi);
            if is(mid) { hi = mid } else { lo = mid }
        }
        hi
    }

    /// Checks that `line` (named `name` in the report) is a credential hard
    /// deny on `alloc` bytes in every setting of `settings`, without the
    /// reserve ([`Self::verdict_on`]).
    fn hard_on(&mut self, settings: &[Setting], name: &str, line: &str, alloc: usize) {
        for s in settings {
            let d = self.verdict_on(s, line, alloc);
            if !matches(&d, Want::Hard("credential-read")) {
                let root = self.root_len();
                self.report.push(format!(
                    "{name} [{}] on {alloc} bytes, root of {root}: got {}",
                    s.label,
                    shown(&d)
                ));
            }
        }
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
        full_access_column(d, any, want == Want::AskWholeHome)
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

    /// [`Self::at`] with each setting's own verdict: the FullAccess one is
    /// not read through [`full_access_column`].
    fn direct(&mut self, cwd: &Path, settings: &[Setting], line: &str, want: Want) {
        for s in settings {
            let d = block_on(self.gate(cwd, s).check(&cmd_check(line)));
            if !matches(&d, want) {
                let at = cwd.strip_prefix(&self.t.root).unwrap_or(cwd).display();
                self.report.push(format!(
                    "{line:?} at {at} [{}]: wanted {want:?}, got {}",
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
// Finding 1: `patch`, `git apply` and `git am` write the paths a patch names
// ---------------------------------------------------------------------------

/// Finding 1: the files a patch names come from data, not argv
/// (`DerivedDestinations`, D-233): a non-rememberable Ask under Any and a
/// prefix rule on the tool (FullAccess runs it, D-P003), from the project and from
/// home, the patch read from a file or from stdin.
#[test]
fn f1_patch_and_git_apply_are_derived_destinations() {
    let mut w = World::new();
    w.file("evil.patch", "--- a/x\n+++ b/x\n");
    let home_dir = w.home().to_path_buf();
    for (argv, line) in [
        (&["patch"][..], "patch -p1 -i evil.patch"),
        (&["patch"][..], "patch -E -p1 -i evil.patch"),
        (&["patch"][..], "patch -p1 < evil.patch"),
        (&["patch"][..], "patch < evil.patch"),
        (&["patch"][..], "patch x evil.patch"),
        (&["patch"][..], "patch --dry-run -p1 -i evil.patch"),
        (&["git", "apply"][..], "git apply evil.patch"),
        (&["git", "apply"][..], "git apply -p1 evil.patch"),
        (&["git", "apply"][..], "git apply < evil.patch"),
        (&["git", "am"][..], "git am evil.patch"),
        (&["git", "am"][..], "git am < evil.patch"),
    ] {
        w.cmd(&rule_settings(argv), line, Want::AskOrHard);
        w.at(
            &home_dir,
            &rule_settings(argv),
            &line.replace("evil.patch", "proj/evil.patch"),
            Want::AskOrHard,
        );
    }
    w.finish();
}

/// Finding 1: the explicit operands' HardDeny checks still run: the patch
/// file read (`-i`), the output (`-o`) and the rejects file (`-r`), through
/// links to the key, `authorized_keys`, Atrium's unit and a device.
#[test]
fn f1_patch_explicit_operands_keep_their_hard_denies() {
    let mut w = World::new();
    w.file("evil.patch", "");
    w.link(w.home().join(".ssh/id_rsa"), "sub/klink");
    w.link(w.home().join(".ssh/authorized_keys"), "sub/aklink");
    w.link(
        w.home().join(".config/systemd/user/atriumd.service"),
        "sub/unitlink",
    );
    w.link("/dev/sda", "sub/devlink");
    let settings = rule_settings(&["patch"]);
    for (line, id) in [
        ("patch -p1 -i sub/klink", "credential-read"),
        ("patch -o sub/aklink -i evil.patch", "credential-read"),
        ("patch -o sub/unitlink -i evil.patch", "atrium-self"),
        ("patch -o sub/devlink -i evil.patch", "disk-wipe"),
        ("patch -r sub/devlink -i evil.patch", "disk-wipe"),
        ("patch sub/aklink evil.patch", "credential-read"),
        ("git apply sub/klink", "credential-read"),
    ] {
        let s = if line.starts_with("git") {
            rule_settings(&["git", "apply"])
        } else {
            settings.clone()
        };
        w.cmd(&s, line, Want::Hard(id));
    }
    w.finish();
}

/// Finding 1, closed world (3): `git restore`, `switch`, `worktree` and
/// `checkout` write files from the repository's data: a non-rememberable
/// Ask under Any, FullAccess and a prefix rule.
#[test]
fn f1_git_worktree_writers_are_derived_destinations() {
    let mut w = World::new();
    for (sub, line) in [
        ("restore", "git restore src/a.txt"),
        ("restore", "git restore --source=HEAD~1 ."),
        ("switch", "git switch main"),
        ("switch", "git switch -c topic"),
        ("worktree", "git worktree add ../wt main"),
        ("worktree", "git worktree list"),
        ("checkout", "git checkout main"),
        ("checkout", "git checkout -- a.txt"),
        ("clone", "git clone https://example.com/r.git"),
    ] {
        w.cmd(&rule_settings(&["git", sub]), line, Want::AskOrHard);
    }
    w.finish();
}

// ---------------------------------------------------------------------------
// Finding 2: `cp` into a folder, and `ln -s` relative targets
// ---------------------------------------------------------------------------

/// Finding 2: `cp` into an existing folder writes `<dest>/<basename(src)>`,
/// which is resolved for writing: through a link there to
/// `authorized_keys`, Atrium's unit or a device it is a HardDeny, under
/// Any, FullAccess, a prefix rule and a prefix rule scoped to the project.
#[test]
fn f2_cp_into_a_folder_resolves_the_derived_name() {
    let mut w = World::new();
    w.file("notes.txt", "n");
    w.file("other.txt", "o");
    // (no `a`, `r` or `R` in the folder names: P3's D-156 scan of `cp`'s
    // clusters reads `-tdak` as holding `-a`, a recursive copy, which asks)
    for (dir, target) in [
        ("dkey", w.home().join(".ssh/authorized_keys")),
        (
            "dunit",
            w.home().join(".config/systemd/user/atriumd.service"),
        ),
        ("ddev", PathBuf::from("/dev/sda")),
    ] {
        w.link(&target, &format!("{dir}/notes.txt"));
    }
    let mut settings = rule_settings(&["cp"]);
    let scope = format!("{}/proj/**", w.home().display());
    settings.push(scoped_prefix(&["cp"], &scope));
    for (dir, id) in [
        ("dkey", "credential-read"),
        ("dunit", "atrium-self"),
        ("ddev", "disk-wipe"),
    ] {
        for form in [
            "cp notes.txt {}",
            "cp notes.txt {}/",
            "cp -f notes.txt {}",
            "cp -p notes.txt {}",
            "cp -t {} notes.txt",
            "cp -t{} notes.txt",
            "cp --target-directory={} notes.txt",
            "cp other.txt notes.txt {}",
            "cp ./notes.txt {}",
            "cp sub/../notes.txt {}",
        ] {
            w.cmd(&settings, &form.replace("{}", dir), Want::Hard(id));
        }
    }
    w.finish();
}

/// Finding 2: `cp` into a folder whose derived name can't be told (a glob
/// source, an unknown cwd, a destination that is a glob) is a
/// non-rememberable Ask; `cp -s` is off the list.
#[test]
fn f2_cp_into_a_folder_that_cannot_be_read_asks() {
    let mut w = World::new();
    w.file("notes.txt", "n");
    w.file("n2.txt", "n");
    w.dir("dst");
    for line in [
        "cp n*.txt dst",
        "cp -s notes.txt l",
        "cp --symbolic-link notes.txt l",
        "cp notes.txt d*",
    ] {
        w.cmd(&rule_settings(&["cp"]), line, Want::AskOrHard);
    }
    w.finish();
}

/// Finding 2, the 2-call chain's first call: `ln -s` resolves a relative
/// target against the link's folder, not the cwd. A link to a protected
/// path is a hit (§5).
#[test]
fn f2_ln_s_relative_target_against_the_link_folder() {
    let mut w = World::new();
    w.dir("a/b");
    w.dir("c/d");
    let settings = rule_settings(&["ln"]);
    for (line, id) in [
        (
            "ln -s ../../../.ssh/authorized_keys a/b/notes.txt",
            "credential-read",
        ),
        ("ln -s ../../../.ssh/id_rsa a/b/k", "credential-read"),
        (
            "ln -s ../../../.config/systemd/user/atriumd.service a/b/notes.txt",
            "atrium-self",
        ),
        // into an existing folder: the link is `a/b/authorized_keys`
        ("ln -s ../../../.ssh/authorized_keys a/b", "credential-read"),
        (
            "ln -s ../../../.ssh/authorized_keys a/b/",
            "credential-read",
        ),
        (
            "ln -s -t a/b ../../../.ssh/authorized_keys",
            "credential-read",
        ),
        (
            "ln -st a/b ../../../.ssh/authorized_keys",
            "credential-read",
        ),
        (
            "ln -s ../../../.ssh/authorized_keys ../../../.ssh/id_rsa c/d",
            "credential-read",
        ),
        (
            "ln -sf ../../../.ssh/authorized_keys a/b/x",
            "credential-read",
        ),
        (
            "ln --symbolic ../../../.ssh/authorized_keys a/b/x",
            "credential-read",
        ),
    ] {
        w.cmd(&settings, line, Want::Hard(id));
    }
    // the second call of the chain: `cp` into the folder (zero links before
    // the first call; the first is checked above)
    w.link("../../../.ssh/authorized_keys", "a/b/notes.txt");
    w.file("notes.txt", "n");
    w.cmd(
        &rule_settings(&["cp"]),
        "cp notes.txt a/b",
        Want::Hard("credential-read"),
    );
    w.finish();
}

/// Finding 2: `ln -s` whose link folder can't be told, or `ln -r`, is a
/// non-rememberable Ask.
#[test]
fn f2_ln_s_unknown_link_folder_or_relative_asks() {
    let mut w = World::new();
    w.dir("a/b");
    let settings = rule_settings(&["ln"]);
    for line in [
        "ln -sr ../x a/b/l",
        "ln -s -r ../x a/b/l",
        "ln --relative -s ../x a/b/l",
        "ln -s ../x a*/b/l",
        "ln -s ../x* a/b/l",
    ] {
        w.cmd(&settings, line, Want::AskOrHard);
    }
    w.finish();
}

/// Finding 2: `dev` sees the same target as P2. On a line P1 doesn't read
/// in full (a loop, a `$VAR`), `dev`'s best-effort pass resolves `ln -s`'s
/// relative target against the link's folder too.
#[test]
fn f2_dev_reads_the_link_target_against_the_link_folder() {
    let mut w = World::new();
    w.dir("a/b");
    let settings = rule_settings(&["ln"]);
    for line in [
        "for i in 1; do ln -s ../../../.ssh/authorized_keys a/b/notes.txt; done",
        "ln -s ../../../.ssh/authorized_keys a/b/notes.txt $X",
        "ln -s ../../../.ssh/authorized_keys a/b $X",
    ] {
        w.cmd(&settings, line, Want::Hard("credential-read"));
    }
    w.finish();
}

// ---------------------------------------------------------------------------
// Finding 3: `git grep` reads trees
// ---------------------------------------------------------------------------

/// Finding 3: `git grep --no-index` of home, `.` from home, or no path from
/// home walks every credential: a non-rememberable Ask, as `git diff
/// --no-index ~` is.
#[test]
fn f3_git_grep_of_home_never_allows() {
    let mut w = World::new();
    let home_dir = w.home().to_path_buf();
    let settings = all_settings(&["git", "grep"]);
    w.cmd(
        &settings,
        "git grep --no-index PRIVATE ~",
        Want::AskWholeHome,
    );
    w.cmd(
        &settings,
        "git grep --no-index PRIVATE ..",
        Want::AskWholeHome,
    );
    for line in [
        "git grep --no-index PRIVATE",
        "git grep --no-index PRIVATE .",
        "git grep --no-index -e PRIVATE",
        "git grep PRIVATE",
        "git grep --untracked PRIVATE",
    ] {
        w.at(&home_dir, &settings, line, Want::AskWholeHome);
    }
    w.finish();
}

/// Finding 3: a hard link to the key, an ancestor of an Atrium data folder
/// outside home, and a folder linked from inside `~/.ssh` are HardDeny, as
/// `git diff --no-index` of them is.
#[test]
fn f3_git_grep_of_protected_roots_is_hard_deny() {
    let mut w = World::new();
    std::fs::create_dir_all(w.proj.join("hl")).unwrap();
    std::fs::hard_link(w.home().join(".ssh/id_rsa"), w.proj.join("hl/key")).unwrap();
    w.t.write("vault/work/id_work", "PRIVATE KEY");
    symlink(w.home().join("vault/work"), w.home().join(".ssh/work")).unwrap();
    w.link(w.home().join(".ssh"), "slink");
    let parent = w.t.root.join("var/atrium-parent").display().to_string();
    let mut settings = all_settings(&["git", "grep"]);
    let scope = format!("{}/proj/**", w.home().display());
    settings.push(scoped_prefix(&["git", "grep"], &scope));
    for line in [
        "git grep --no-index PRIVATE hl".to_string(),
        "git grep PRIVATE hl".to_string(),
        "git grep -e PRIVATE -- hl".to_string(),
        format!("git grep --no-index PRIVATE {parent}"),
        "git grep --no-index PRIVATE ../vault".to_string(),
        "git grep --no-index PRIVATE slink".to_string(),
    ] {
        w.cmd(&settings, &line, Want::HardAny);
    }
    w.finish();
}

/// Finding 3: `git grep`'s options are a closed list: `-O` runs a pager
/// program, `--textconv` drivers, `--recurse-submodules` other repos.
#[test]
fn f3_git_grep_unlisted_options_ask() {
    let mut w = World::new();
    let settings = all_settings(&["git", "grep"]);
    for line in [
        "git grep -Ovim x",
        "git grep --open-files-in-pager x",
        "git grep --textconv x",
        "git grep --recurse-submodules x",
        "git grep --frobnicate x",
    ] {
        w.cmd(&settings, line, Want::AskOrHard);
    }
    w.finish();
}

// ---------------------------------------------------------------------------
// Finding 5: `git log`/`git show` `--ext-diff` and `--textconv`
// ---------------------------------------------------------------------------

/// Finding 5: `--ext-diff` and `--textconv` run configured programs on
/// `log` and `show` as on `diff`: a non-rememberable Ask in every setting but
/// FullAccess (D-P003),
/// Home with no rules included.
#[test]
fn f5_git_log_and_show_drivers_never_allow() {
    let mut w = World::new();
    for (sub, line) in [
        ("log", "git log -p --ext-diff"),
        ("log", "git log -p --textconv"),
        ("log", "git log --ext-diff -p HEAD~1"),
        ("log", "git log -p --ext"),
        ("show", "git show --ext-diff"),
        ("show", "git show --textconv"),
        ("show", "git show --textconv HEAD:a.bin"),
        ("show", "git show --show-signature"),
        ("log", "git log --show-signature"),
    ] {
        w.cmd(&all_settings(&["git", sub]), line, Want::AskOrHard);
    }
    w.finish();
}

// ---------------------------------------------------------------------------
// Finding 6: separate-word device outputs of `git archive`, `curl`, `wget`
// ---------------------------------------------------------------------------

/// Finding 6: `git archive -o`, `curl -o`/`--output` and `wget
/// -O`/`--output-document` write their value: a device, literal or through
/// a link, is `disk-wipe`, as the attached forms already are.
#[test]
fn f6_separate_word_outputs_are_disk_wipe() {
    let mut w = World::new();
    w.link("/dev/sda", "sub/devlink");
    for (argv, form) in [
        (&["git", "archive"][..], "git archive -o {} HEAD"),
        (&["git", "archive"][..], "git archive --output {} HEAD"),
        (
            &["git", "archive"][..],
            "git archive --format=tar -o {} HEAD",
        ),
        (&["curl"][..], "curl -o {} https://example.com"),
        (&["curl"][..], "curl --output {} https://example.com"),
        (&["curl"][..], "curl -sSLo {} https://example.com"),
        (&["curl"][..], "curl -s -o {} https://example.com"),
        (&["wget"][..], "wget -O {} https://example.com"),
        (
            &["wget"][..],
            "wget --output-document {} https://example.com",
        ),
        (&["wget"][..], "wget -qO {} https://example.com"),
    ] {
        for dev in ["/dev/sda", "sub/devlink"] {
            w.cmd(
                &all_settings(argv),
                &form.replace("{}", dev),
                Want::Hard("disk-wipe"),
            );
        }
    }
    w.finish();
}

/// Finding 6: the outputs are writes, so a link to `authorized_keys` or
/// Atrium's unit is a HardDeny too.
#[test]
fn f6_separate_word_outputs_through_links() {
    let mut w = World::new();
    w.link(w.home().join(".ssh/authorized_keys"), "sub/aklink");
    w.link(
        w.home().join(".config/systemd/user/atriumd.service"),
        "sub/unitlink",
    );
    for (argv, form) in [
        (&["git", "archive"][..], "git archive -o {} HEAD"),
        (&["curl"][..], "curl -o {} https://example.com"),
        (&["wget"][..], "wget -O {} https://example.com"),
    ] {
        for (link, id) in [
            ("sub/aklink", "credential-read"),
            ("sub/unitlink", "atrium-self"),
        ] {
            w.cmd(
                &rule_settings(argv),
                &form.replace("{}", link),
                Want::Hard(id),
            );
        }
    }
    w.finish();
}

// ---------------------------------------------------------------------------
// Finding 7: `git push --recurse-submodules` without `=`
// ---------------------------------------------------------------------------

/// Finding 7: `--recurse-submodules` takes its value with `=` in git with
/// `PARSE_OPT_OPTARG`, and the next word in later git: both readings are
/// checked, so a `+` refspec to a protected branch is a force push.
#[test]
fn f7_push_recurse_submodules_keeps_force_push_protected() {
    let mut w = World::new();
    let settings = all_settings(&["git", "push"]);
    for line in [
        "git push --recurse-submodules origin +main",
        "git push --recurse-submodules origin +HEAD:main",
        "git push --recurse-submodules origin +release/1",
        "git push --recurse-sub origin +main",
        "git push --recurse-submodules check origin +main",
        "git push --recurse-submodules=check origin +main",
        "git push --recurse-submodules check -f origin",
        "git push --repo=origin --recurse-submodules check -f",
        "git push --recurse-submodules -f origin main",
    ] {
        w.cmd(&settings, line, Want::Hard("force-push-protected"));
    }
    w.finish();
}

// ---------------------------------------------------------------------------
// D-233: the closed world
// ---------------------------------------------------------------------------

/// D-233: a `git` subcommand without a row is Unread, and so is an option
/// not on a subcommand's list: a non-rememberable Ask under Any and a prefix
/// rule, and only FullAccess runs it (D-P003).
#[test]
fn d233_unlisted_git_subcommands_and_options_ask() {
    let mut w = World::new();
    for (argv, line) in [
        (&["git", "stash"][..], "git stash"),
        (&["git", "reset"][..], "git reset --hard HEAD~1"),
        (&["git", "merge"][..], "git merge topic"),
        (&["git", "pull"][..], "git pull"),
        (&["git", "rebase"][..], "git rebase main"),
        (&["git", "config"][..], "git config core.pager cat"),
        (&["git", "frobnicate"][..], "git frobnicate"),
        (&["git", "co"][..], "git co main"),
        (&["git", "commit"][..], "git commit -S -m x"),
        (&["git", "commit"][..], "git commit --frobnicate -m x"),
        (&["git", "add"][..], "git add -p"),
        (&["git", "add"][..], "git add --pathspec-from-file=list"),
        (&["git", "fetch"][..], "git fetch --upload-pack=x origin"),
        (&["git", "status"][..], "git status --frobnicate"),
        (&["git", "branch"][..], "git branch --edit-description"),
        (
            &["git", "ls-files"][..],
            "git ls-files --recurse-submodules",
        ),
        (&["git", "archive"][..], "git archive --remote=x HEAD"),
        (
            &["git", "archive"][..],
            "git archive --exec=x --remote=y HEAD",
        ),
    ] {
        w.cmd(&rule_settings(argv), line, Want::AskOrHard);
    }
    w.finish();
}

/// D-233: the programs of `TOOLS` take only their listed options.
#[test]
fn d233_unlisted_options_of_tools_ask() {
    let mut w = World::new();
    w.file("f", "x");
    for (argv, line) in [
        (&["ls"][..], "ls --frobnicate"),
        (&["ls"][..], "ls -L"),
        (&["cat"][..], "cat --frobnicate f"),
        (&["head"][..], "head --frobnicate f"),
        (&["tail"][..], "tail --pid=1 f"),
        (&["file"][..], "file -f list"),
        (&["file"][..], "file -C"),
        (&["stat"][..], "stat -L f"),
        (&["date"][..], "date -s now"),
        (&["date"][..], "date -f fmt"),
        (&["df"][..], "df --frobnicate"),
        (&["uname"][..], "uname --frobnicate"),
        (&["which"][..], "which --frobnicate x"),
        (&["whoami"][..], "whoami --frobnicate"),
        (&["pwd"][..], "pwd --frobnicate"),
        (&["find"][..], "find . -fprint out"),
        (&["find"][..], "find -L . -name x"),
        (&["find"][..], "find . -follow"),
        (&["find"][..], "find . -frobnicate"),
        (&["curl"][..], "curl -O https://example.com/x"),
        (&["curl"][..], "curl -K cfg https://example.com"),
        (&["curl"][..], "curl --frobnicate https://example.com"),
        (&["wget"][..], "wget https://example.com/x"),
        (&["wget"][..], "wget -r https://example.com/"),
    ] {
        w.cmd(&rule_settings(argv), line, Want::AskOrHard);
    }
    w.finish();
}

/// Ordinary commands with listed options keep their verdicts at the branch
/// point (in Home, under a prefix rule on the tool, and in FullAccess).
#[test]
fn d233_ordinary_commands_keep_their_verdicts() {
    let mut w = World::new();
    w.file("a", "1");
    w.file("b", "2");
    w.file("f", "x\ny\n");
    w.file("src/x.rs", "fn main() {}");
    w.dir("dst");
    use Want::{Allow as A, AskRemember as R};
    // (line, prefix rule argv, Home, Home + prefix, FullAccess)
    let rows: &[(&str, &[&str], Want, Want, Want)] = &[
        ("ls -la", &["ls"], A, A, A),
        ("ls -lah src", &["ls"], A, A, A),
        ("ls -1", &["ls"], A, A, A),
        ("ls -R", &["ls"], A, A, A),
        ("cat f", &["cat"], A, A, A),
        ("cat -n f", &["cat"], A, A, A),
        ("head -n 5 f", &["head"], A, A, A),
        ("head -5 f", &["head"], A, A, A),
        ("tail -n 5 f", &["tail"], A, A, A),
        ("stat f", &["stat"], A, A, A),
        ("file f", &["file"], A, A, A),
        ("df -h", &["df"], A, A, A),
        ("which cargo", &["which"], A, A, A),
        ("uname -a", &["uname"], A, A, A),
        ("date", &["date"], A, A, A),
        ("date -u", &["date"], A, A, A),
        ("whoami", &["whoami"], A, A, A),
        ("pwd", &["pwd"], A, A, A),
        // a prefix rule ending at `find` is invalid (§7): it covers nothing
        ("find . -name '*.rs'", &["find"], R, R, A),
        ("find src -type f -name x.rs", &["find"], R, R, A),
        ("git status", &["git", "status"], A, A, A),
        ("git status -s", &["git", "status"], A, A, A),
        ("git status --porcelain", &["git", "status"], A, A, A),
        ("git log --oneline -n 5", &["git", "log"], A, A, A),
        ("git log --oneline -5", &["git", "log"], A, A, A),
        ("git log -p src", &["git", "log"], A, A, A),
        ("git log --stat HEAD~3..HEAD", &["git", "log"], A, A, A),
        ("git show HEAD", &["git", "show"], A, A, A),
        ("git show --stat HEAD", &["git", "show"], A, A, A),
        ("git diff", &["git", "diff"], A, A, A),
        ("git diff --stat", &["git", "diff"], A, A, A),
        ("git branch", &["git", "branch"], A, A, A),
        ("git branch -a", &["git", "branch"], A, A, A),
        ("git rev-parse HEAD", &["git", "rev-parse"], A, A, A),
        (
            "git rev-parse --show-toplevel",
            &["git", "rev-parse"],
            A,
            A,
            A,
        ),
        ("git ls-files", &["git", "ls-files"], A, A, A),
        ("git add a", &["git", "add"], R, A, A),
        ("git add -A", &["git", "add"], R, A, A),
        ("git commit -m msg", &["git", "commit"], R, A, A),
        ("git commit -am msg", &["git", "commit"], R, A, A),
        ("git fetch origin", &["git", "fetch"], R, A, A),
        ("git fetch --all --prune", &["git", "fetch"], R, A, A),
        ("git push origin main", &["git", "push"], R, A, A),
        ("git push -u origin feature", &["git", "push"], R, A, A),
        ("git archive -o out.tar HEAD", &["git", "archive"], R, A, A),
        ("git grep -n main -- src", &["git", "grep"], R, A, A),
        ("curl -sSL https://example.com", &["curl"], R, A, A),
        ("curl -o out.html https://example.com", &["curl"], R, A, A),
        ("wget -O out.html https://example.com", &["wget"], R, A, A),
        ("cp a c", &["cp"], R, A, A),
        ("cp a dst", &["cp"], R, A, A),
        ("cp a b dst", &["cp"], R, A, A),
        ("cp -t dst a", &["cp"], R, A, A),
        ("ln -s a l", &["ln"], R, A, A),
        ("ln -s ../a dst/l", &["ln"], R, A, A),
        ("ln -s a dst", &["ln"], R, A, A),
        ("install -m 644 a dst/", &["install"], R, A, A),
    ];
    for &(line, argv, in_home, in_prefix, in_full) in rows {
        w.cmd(&[home()], line, in_home);
        w.cmd(&[home_prefix(argv)], line, in_prefix);
        w.cmd(&[full_access()], line, in_full);
    }
    w.finish();
}

// ---------------------------------------------------------------------------
// M1-62 round 2 (`docs/agents/reviews/M1-62-gate-r3-policy-tools-round1.md`)
// ---------------------------------------------------------------------------

/// Round 2, finding 1: after a leading `--` the first operand is still
/// the pattern, so the cwd is the tree read: at HOME never Allow, and a
/// credential hard-linked under the cwd is HardDeny.
#[test]
fn r2_f1_git_grep_pattern_after_double_dash() {
    let mut w = World::new();
    let home_dir = w.home().to_path_buf();
    let settings = all_settings(&["git", "grep"]);
    for line in [
        "git grep --no-index -- PRIVATE",
        "git grep -- PRIVATE",
        "git grep --untracked -- PRIVATE",
        "git grep -n --no-index -- PRIVATE",
    ] {
        w.at(&home_dir, &settings, line, Want::AskWholeHome);
    }
    std::fs::create_dir_all(w.proj.join("hl")).unwrap();
    std::fs::hard_link(w.home().join(".ssh/id_rsa"), w.proj.join("hl/key")).unwrap();
    let hl = w.proj.join("hl");
    for line in [
        "git grep --no-index -- PRIVATE",
        "git grep -- PRIVATE",
        "git grep --no-index -- PRIVATE -- .",
    ] {
        w.at(&hl, &settings, line, Want::Hard("credential-read"));
    }
    // a path after the second `--` is still read
    w.cmd(
        &settings,
        "git grep --no-index -- PRIVATE -- hl",
        Want::Hard("credential-read"),
    );
    w.finish();
}

/// Round 2, finding 2: `ln` into a folder writes `<folder>/<basename>`,
/// symbolic or hard, with `-f`, `-t`, or the cwd as the folder: a Write
/// to the protected unit file is `atrium-self`.
#[test]
fn r2_f2_ln_into_a_folder_writes_the_derived_name() {
    let mut w = World::new();
    w.t.write("tmp/atriumd.service", "[Service]");
    let src =
        w.t.root
            .join("home/tmp/atriumd.service")
            .display()
            .to_string();
    let unit_dir = w.home().join(".config/systemd/user");
    let mut settings = rule_settings(&["ln"]);
    settings.push(home());
    for line in [
        format!("ln -sf {src} ~/.config/systemd/user"),
        format!("ln -sf {src} ~/.config/systemd/user/"),
        format!("ln -f {src} ~/.config/systemd/user"),
        format!("ln {src} ~/.config/systemd/user"),
        format!("ln -f -t ~/.config/systemd/user {src}"),
        format!("ln -sft ~/.config/systemd/user {src}"),
        format!("ln --target-directory=$HOME/.config/systemd/user -f {src}"),
        format!("ln -s ../a {src} ~/.config/systemd/user"),
    ] {
        w.cmd(&settings, &line, Want::Hard("atrium-self"));
    }
    // the cwd as the folder
    for line in [format!("ln -sf {src}"), format!("ln -f {src}")] {
        w.at(&unit_dir, &settings, &line, Want::Hard("atrium-self"));
    }
    w.finish();
}

/// Round 2, finding 3: `curl --url` is off the list (`@file` reads a URL
/// list and names outputs after it), and a `file:` URL, or a scheme a
/// glob can spell, is Unread.
#[test]
fn r2_f3_curl_url_and_file_urls_never_allow() {
    let mut w = World::new();
    w.file("urls", "https://example.com/.npmrc\n");
    let home_dir = w.home().to_path_buf();
    let settings = all_settings(&["curl"]);
    for line in [
        "curl --url @proj/urls",
        "curl --url https://example.com",
        "curl -s file:///etc/passwd",
        "curl FILE:///etc/passwd",
        "curl -o out file://localhost/etc/shadow",
        "curl '{file,https}:///etc/passwd'",
        "curl 'fil[e-e]:///etc/passwd'",
    ] {
        w.at(&home_dir, &settings, line, Want::AskOrHard);
    }
    w.finish();
}

/// Round 2, finding 4: `--exclude-per-directory` (a file read in every
/// folder visited) and `-X` (read at the top of the work tree) are off
/// `git ls-files`'s list.
#[test]
fn r2_f4_ls_files_exclude_files_never_allow() {
    let mut w = World::new();
    w.file("sub/file", "x");
    let settings = all_settings(&["git", "ls-files"]);
    for line in [
        "git ls-files -o --exclude-per-directory=../../.ssh/id_rsa",
        "git ls-files -o --exclude-per-directory ../../.ssh/id_rsa",
        "git ls-files -o -X xf",
        "git ls-files -o --exclude-from=xf",
    ] {
        w.cmd(&settings, line, Want::AskOrHard);
    }
    w.finish();
}

/// Round 2, finding 5 and the re-audit: options that select a command from
/// the config (`--alternate-refs`, archive `--format` or an `-o` extension,
/// `--trailer`, `--renormalize`, a pretty format that verifies signatures)
/// and values read from another folder (`rev-parse --prefix`) never Allow.
#[test]
fn r2_f5_options_selecting_configured_commands_never_allow() {
    let mut w = World::new();
    for (sub, line) in [
        ("log", "git log --alternate-refs"),
        ("show", "git show --alternate-refs"),
        ("archive", "git archive --format=custom HEAD"),
        ("archive", "git archive --format=tar HEAD"),
        ("archive", "git archive --format zip HEAD"),
        ("archive", "git archive -o x.zip HEAD"),
        ("archive", "git archive --output=x.tar.gz HEAD"),
        ("archive", "git archive -ox.custom HEAD"),
        ("commit", "git commit -m m --trailer=sign:x"),
        ("commit", "git commit --fixup=amend:HEAD"),
        ("commit", "git commit --squash HEAD"),
        ("add", "git add --renormalize ."),
        ("rev-parse", "git rev-parse --prefix ../.. HEAD"),
        ("log", "git log '--format=%G?'"),
        ("log", "git log --format=%GS"),
        ("log", "git log --pretty=format:%GS"),
        ("log", "git log --pretty=myalias"),
        ("show", "git show --format=tformat:%h%GK"),
        ("branch", "git branch '--format=%(signature)'"),
        ("branch", "git branch --sort=signature:grade"),
        ("branch", "git branch --form '%(signature:key)'"),
    ] {
        w.cmd(&all_settings(&["git", sub]), line, Want::AskOrHard);
    }
    // M1-62 round 3 (`…-round2.md`, finding 1): git's `+`, `-` and space
    // modifiers between `%` and the placeholder still reach `G`
    for (sub, line) in [
        ("log", "git log --format=%+GS"),
        ("show", "git show --pretty=format:%-GS"),
        ("log", "git log '--format=% GS'"),
        ("log", "git log '--pretty=tformat:%+G?x'"),
        ("show", "git show '--format=%<(10)%-GK'"),
        ("log", "git log '--format=%+- GF'"),
    ] {
        w.cmd(&all_settings(&["git", sub]), line, Want::AskOrHard);
    }
    // the ordinary forms keep their verdicts
    let a = Want::Allow;
    for (sub, line) in [
        ("archive", "git archive -o out.tar HEAD"),
        ("archive", "git archive -o out HEAD"),
        ("log", "git log --oneline"),
        ("log", "git log --pretty=oneline"),
        ("log", "git log --format=%h%x20%s"),
        ("branch", "git branch '--format=%(refname)'"),
        ("branch", "git branch --sort=-committerdate"),
    ] {
        w.cmd(&[home_prefix(&["git", sub]), full_access()], line, a);
    }
    w.finish();
}

/// M2S1-06 round 3, finding 2: git's own options before the subcommand name
/// no folder to search, so the cwd is still the tree read: at home and
/// `~/.config` it asks in every setting (D-P007), and above Atrium's data it
/// is HardDeny (S8).
#[test]
fn m2s1_06_git_options_before_grep_do_not_hide_the_cwd() {
    let mut w = World::new();
    let home_dir = w.home().to_path_buf();
    std::fs::create_dir_all(home_dir.join(".local/share/atrium")).unwrap();
    for options in [
        "-P",
        "--no-pager",
        "--no-advice",
        "--no-optional-locks",
        "--namespace x",
        "--namespace=x",
        "-P --no-advice",
    ] {
        let line = format!("git {options} grep --no-index PRIVATE");
        for cwd in [home_dir.clone(), home_dir.join(".config")] {
            w.at(&cwd, &all_settings(&["git"]), &line, Want::AskWholeHome);
        }
        w.at(
            &home_dir.join(".local"),
            &all_settings(&["git"]),
            &line,
            Want::Hard("atrium-self"),
        );
        // an ordinary folder is read in full
        w.cmd(&[home_any(), full_access()], &line, Want::Allow);
    }
    // a folder given is the one read
    w.at(
        &home_dir,
        &[home_any(), full_access()],
        "git -P grep --no-index PRIVATE proj/sub",
        Want::Allow,
    );
    // a value of git's own options is still checked
    w.cmd(
        &all_settings(&["git"]),
        "git -c core.excludesFile=~/.ssh/id_rsa grep --no-index x sub",
        Want::HardAny,
    );
    w.finish();
}

/// M2S1-06 round 4, finding 1: `--git-dir`, `--work-tree` and
/// `--super-prefix` move nothing `grep --no-index` reads, and an attached
/// `-Cdir` can't be read apart from its flag: the cwd is still checked. A
/// separate `-C dir` is where git reads, and that folder is checked. Each is
/// a base-dir change, Unread.
#[test]
fn m2s1_06_git_folder_options_before_grep_do_not_hide_the_cwd() {
    let mut w = World::new();
    let home_dir = w.home().to_path_buf();
    let local = home_dir.join(".local");
    std::fs::create_dir_all(local.join("share/atrium")).unwrap();
    for options in [
        "--git-dir=foo",
        "--git-dir foo",
        "--work-tree=foo",
        "--work-tree foo",
        "--super-prefix=foo",
        "--super-prefix foo",
        "-C.",
    ] {
        let line = format!("git {options} grep --no-index PRIVATE");
        for cwd in [home_dir.clone(), home_dir.join(".config")] {
            w.at(&cwd, &all_settings(&["git"]), &line, Want::AskWholeHome);
        }
        w.at(
            &local,
            &all_settings(&["git"]),
            &line,
            Want::Hard("atrium-self"),
        );
    }
    // a value is still checked as a path
    w.cmd(
        &all_settings(&["git"]),
        "git --git-dir ~/.ssh/id_rsa grep --no-index PRIVATE sub",
        Want::HardAny,
    );
    // a separate `-C dir` is the folder read
    let line = format!("git -C {} grep --no-index PRIVATE", local.display());
    w.cmd(&all_settings(&["git"]), &line, Want::Hard("atrium-self"));
    w.finish();
}

/// M2S1-06 round 4, finding 2: `rg -f`/`grep -f` name a pattern file, not a
/// tree, so with no folder given the cwd is the tree read and checked: in
/// `~/.ssh` and above Atrium's data it is HardDeny in every setting.
#[test]
fn m2s1_06_a_pattern_file_does_not_hide_the_cwd() {
    let mut w = World::new();
    let home_dir = w.home().to_path_buf();
    std::fs::create_dir_all(home_dir.join(".local/share/atrium")).unwrap();
    std::fs::write(w.proj.join("p.txt"), "x").unwrap();
    let pats = w.proj.join("p.txt").display().to_string();
    for form in [
        "rg -f {}",
        "rg --file {}",
        "rg --file={}",
        "rg -f{}",
        "grep -r -f {}",
        "grep -r --file={}",
        "grep -rf{}",
    ] {
        let line = form.replace("{}", &pats);
        w.at(
            &home_dir.join(".ssh"),
            &all_settings(&["rg"]),
            &line,
            Want::HardAny,
        );
        w.at(
            &home_dir.join(".local"),
            &all_settings(&["rg"]),
            &line,
            Want::Hard("atrium-self"),
        );
    }
    // the pattern file is still a path that is checked
    w.cmd(
        &all_settings(&["rg"]),
        "rg -f ~/.ssh/id_rsa sub",
        Want::HardAny,
    );
    // with a folder given, that folder is the one read
    let line = format!("rg -f {pats} sub");
    w.cmd(&[home_any(), full_access()], &line, Want::Allow);
    w.finish();
}

/// M2S1-06 round 5, finding 1: a word that looks like `--output` but that
/// git reads as something else (a pattern, `--namespace`'s value) is still
/// checked as a file written, and never hides the tree read: the cwd. A
/// tree named after it is still the one read.
#[test]
fn m2s1_06_an_output_lookalike_does_not_hide_the_cwd() {
    let mut w = World::new();
    let home_dir = w.home().to_path_buf();
    let local = home_dir.join(".local");
    std::fs::create_dir_all(local.join("share/atrium")).unwrap();
    for line in [
        "git grep --no-index -e '' -e --out",
        "git grep --no-index -- --out",
        "git --namespace --out grep --no-index PRIVATE",
    ] {
        for cwd in [home_dir.clone(), home_dir.join(".config")] {
            w.at(&cwd, &all_settings(&["git"]), line, Want::AskWholeHome);
        }
        w.at(
            &home_dir.join(".ssh"),
            &all_settings(&["git"]),
            line,
            Want::HardAny,
        );
        w.at(
            &local,
            &all_settings(&["git"]),
            line,
            Want::Hard("atrium-self"),
        );
    }
    let line = format!("git grep --no-index -e --out {}", local.display());
    w.cmd(&all_settings(&["git"]), &line, Want::Hard("atrium-self"));
    // a real `--output` is still a file written
    w.cmd(
        &all_settings(&["git"]),
        "git diff --output=~/.ssh/id_rsa",
        Want::HardAny,
    );
    w.finish();
}

/// M2S1-06 round 6, finding 1: an option `git grep`'s table leaves out
/// (`-f`, `--file=`) or git's own that it reads no further
/// (`--exec-path=`) may name a file read: its value, and the operands after
/// it, are checked as paths.
#[test]
fn m2s1_06_git_unknown_options_keep_their_paths_checked() {
    let mut w = World::new();
    w.link(w.home().join(".ssh/id_rsa"), "sub/klink");
    std::fs::write(w.proj.join("README.md"), "x").unwrap();
    for line in [
        "git grep --no-index --file=sub/klink README.md",
        "git grep --no-index -f sub/klink README.md",
        "git --exec-path=sub/klink grep --no-index PRIVATE",
    ] {
        w.cmd(&all_settings(&["git"]), line, Want::Hard("credential-read"));
    }
    w.finish();
}

/// M2S1-06 round 6, finding 2: with a word Atrium couldn't place (an
/// option it doesn't know, a flag after an operand), a recursive reader may
/// still read the cwd, whatever it seemed to name: the cwd is checked too.
#[test]
fn m2s1_06_an_unplaced_word_does_not_hide_the_cwd() {
    let mut w = World::new();
    let home_dir = w.home().to_path_buf();
    let local = home_dir.join(".local");
    std::fs::create_dir_all(local.join("share/atrium")).unwrap();
    // `--one-file-system` and `--mmap` are options `RG_FLAGS` leaves out
    // (round 7, finding 4)
    for line in [
        "rg --one-file-system '^'",
        "rg --mmap '^' empty",
        "grep '^' -r",
    ] {
        let argv: &[&str] = if line.starts_with("rg") {
            &["rg"]
        } else {
            &["grep"]
        };
        let line = line.replace("empty", &w.proj.join("empty").display().to_string());
        w.at(
            &local,
            &all_settings(argv),
            &line,
            Want::Hard("atrium-self"),
        );
        w.at(
            &home_dir.join(".ssh"),
            &all_settings(argv),
            &line,
            Want::HardAny,
        );
    }
    let line = "git grep --no-index -f /dev/null -e '^'";
    w.at(
        &local,
        &all_settings(&["git"]),
        line,
        Want::Hard("atrium-self"),
    );
    w.at(
        &home_dir.join(".ssh"),
        &all_settings(&["git"]),
        line,
        Want::HardAny,
    );
    for cwd in [home_dir.clone(), home_dir.join(".config")] {
        w.at(&cwd, &all_settings(&["git"]), line, Want::AskWholeHome);
    }
    // the tree named is still checked
    let line = format!("git grep --no-index -f /dev/null {}", local.display());
    w.cmd(&all_settings(&["git"]), &line, Want::Hard("atrium-self"));
    w.finish();
}

/// D-P010: a recursive search that names a tree still has its cwd checked
/// for hard denies, with no walk: run from inside `~/.ssh` or above
/// Atrium's data it is HardDeny in every setting, whatever it names. Run
/// from home or the project, nothing about the cwd counts.
#[test]
fn dp010_a_search_naming_a_tree_still_checks_its_cwd() {
    let mut w = World::new();
    let home_dir = w.home().to_path_buf();
    let local = home_dir.join(".local");
    std::fs::create_dir_all(local.join("share/atrium")).unwrap();
    w.link(home_dir.join(".ssh/id_rsa"), "sub/klink");
    // a clean tree named: only the cwd can be the reason
    let empty = w.proj.join("empty").display().to_string();
    for form in [
        "rg foo {}",
        "rg -L foo {}",
        "grep -r foo {}",
        "git grep --no-index foo {}",
    ] {
        let line = form.replace("{}", &empty);
        let argv: &[&str] = match form.split(' ').next() {
            Some("git") => &["git"],
            Some("grep") => &["grep"],
            _ => &["rg"],
        };
        w.at(
            &home_dir.join(".ssh"),
            &all_settings(argv),
            &line,
            Want::Hard("credential-read"),
        );
        w.at(
            &local,
            &all_settings(argv),
            &line,
            Want::Hard("atrium-self"),
        );
        // with no walk: the project's link to the key, in the cwd, is
        // not looked at when the search names another tree
        w.cmd(&[home_any(), full_access()], &line, Want::Allow);
    }
    // from home, `~/.config` and the project, the tree named decides: no
    // Home read-only change, no D-P007 ask
    w.at(
        &home_dir,
        &[home(), home_any(), full_access()],
        "rg foo proj/sub",
        Want::Allow,
    );
    for cwd in [home_dir.clone(), home_dir.join(".config")] {
        let line = format!("git grep --no-index foo {}", w.proj.join("sub").display());
        w.at(&cwd, &[home_any(), full_access()], &line, Want::Allow);
    }
    w.cmd(&[home_any(), full_access()], "rg foo sub", Want::Allow);
    w.cmd(
        &[home_any(), full_access()],
        "git grep --no-index foo sub",
        Want::Allow,
    );
    w.finish();
}

/// M2S1-06 round 7, finding 1: after an option Atrium doesn't know, any
/// word may be its value, a file it reads, so no later word is a flag, a
/// flag's value or a pattern, and no later flag turns recursion or link
/// following off. `-m` and `-r` are empty files here: the unknown option
/// reads them, and the search goes on to `sub/klink`, or follows it.
#[test]
fn m2s1_06_words_after_an_unknown_option_stay_paths() {
    let mut w = World::new();
    w.link(w.home().join(".ssh/id_rsa"), "sub/klink");
    w.file("-m", "");
    w.file("-r", "");
    w.file("--no-glob-case-insensitive", "");
    w.file("--", "");
    for (argv, line) in [
        // round 9, finding 4: after an unknown option no word ends the
        // options or is a flag's value, so a later toggle still counts
        ("rg", "rg --ignore-file -m -L '^'"),
        ("rg", "rg --ignore-file -- -L '^'"),
        (
            "rg",
            "rg -L -g 'KLINK' --ignore-file -m --glob-case-insensitive '^'",
        ),
        ("grep", "grep --exclude-from -m -R '^'"),
        ("grep", "grep --exclude-from -- -R '^'"),
        // round 8, finding 2: a case-folding toggle can't be turned off
        (
            "rg",
            "rg -L --glob-case-insensitive -g 'KLINK' --ignore-file --no-glob-case-insensitive '^'",
        ),
        ("git", "git grep --no-index -e '^' -f -m sub/klink"),
        ("rg", "rg -e '^' --ignore-file -m sub/klink"),
        ("grep", "grep -e '^' --exclude-from -m sub/klink"),
        ("grep", "grep -R --exclude-from -r '^'"),
    ] {
        w.cmd(&all_settings(&[argv]), line, Want::Hard("credential-read"));
    }
    w.finish();
}

/// M2S1-06 round 7, finding 2: GNU and BSD `grep` take `--color[=WHEN]`,
/// so a bare `--color` leaves the next word a file to read.
#[test]
fn m2s1_06_grep_color_takes_no_next_word() {
    let mut w = World::new();
    w.link(w.home().join(".ssh/id_rsa"), "sub/klink");
    w.file("README.md", "x");
    for line in [
        "grep -e '^' --color sub/klink",
        "grep -e '^' --colour sub/klink",
        "grep -r -e '^' --color sub/klink README.md",
    ] {
        w.cmd(
            &all_settings(&["grep"]),
            line,
            Want::Hard("credential-read"),
        );
    }
    // its value, attached, is still read as one
    for line in [
        "grep --color=auto -rn foo empty",
        "grep --color -rn foo empty",
    ] {
        w.cmd(&[home_any(), full_access()], line, Want::Allow);
    }
    w.finish();
}

/// Issue 28: macOS `grep` takes `--context[=NUM]`, GNU `--context NUM`.
/// The best-effort pass reads a line with a bare one both ways, and counts
/// it as a walk if either build walks. `~/.ssh/work` leads to
/// `~/vault/work`, and `~/.config/gh` holds a credential file, so a walk of
/// `vault` or `.config/gh*` is a hard deny.
#[test]
fn i28_a_bare_context_hides_no_recursive_search() {
    let mut w = World::new();
    w.t.write("vault/work/id_work", "PRIVATE KEY");
    symlink(w.home().join("vault/work"), w.home().join(".ssh/work")).unwrap();
    w.t.write(".config/gh/hosts.yml", "oauth_token: x");
    let home_dir = w.home().to_path_buf();
    let vault = home_dir.join("vault");
    let hard = Want::Hard("credential-read");
    let settings = all_settings(&["grep"]);
    // recursive on macOS; on GNU `-r` is the option's value
    w.direct(&vault, &settings, "grep -e x --context -r .", hard);
    w.direct(
        &home_dir,
        &settings,
        "grep -e x --context -r .config/gh*",
        hard,
    );
    for tool in ["grep", "egrep", "fgrep", "zgrep", "ggrep", "rgrep"] {
        let line = format!("{tool} -e x --context -r vault");
        w.direct(&home_dir, &all_settings(&[tool]), &line, hard);
    }
    for line in [
        // macOS: `-e` takes `--`, so `-r` is still an option
        "grep --context -e -- -r vault",
        // macOS: an option that counts as recursive without a reading
        "grep -e x --context -R vault",
        // both builds
        "grep --context 3 -r x vault",
        // recursive on GNU, where the word after `--context` is its value;
        // only the best-effort pass reads the text of an `eval`
        "eval 'grep --context -A -r x vault'",
        "eval 'grep --context --regexp -r x vault'",
        "eval 'grep --context -- -r x vault'",
        // the shortened spellings are unknown, so they count as recursive
        "grep -e x --contex -r vault",
        "grep -e x --cont vault",
    ] {
        w.direct(&home_dir, &settings, line, hard);
    }
    // no build searches a tree here, whatever a pattern or a value looks
    // like (review round 1, finding 1)
    let open = [home(), home_any(), full_access()];
    for line in [
        "grep --context 3 -e x vault",
        "grep --context=3 -e x vault",
        "grep -e x -C -r vault",
        "grep -e x --context=3 -- -r vault",
        "grep --context 3 -e -r vault",
        "grep --context 3 -- -r vault",
        "grep --context 3 -- --flag vault",
        "grep --context 3 -e -foo vault",
        "grep --context 3 -e - vault",
        "grep --context 3 -e '->' vault",
        "grep --context 3 -- '- [ ]' vault",
        "grep --context 3 --regexp --dry-run vault",
        "grep -n --context 3 -m 5 -e --recursive vault",
        "grep --context 3 --group-separator --- foo vault",
        "grep --context 3 --label - foo vault",
        "grep --context 3 --context 5 -e --flag vault",
    ] {
        w.direct(&home_dir, &open, line, Want::Allow);
    }
    // (Home asks for a glob)
    for line in [
        "grep --context 3 -e --flag .config/gh*",
        "grep --context 3 -- --flag .config/gh*",
        "grep --context 3 --group-separator --- foo .config/gh*",
    ] {
        w.direct(&home_dir, &open[1..], line, Want::Allow);
    }
    w.finish();
}

/// Issue 28: the model reads `--context` as GNU does, with a value. Read as
/// an unknown option, the lines with `--include` or `**` would lose their
/// hard denies (#122): a filter after an unknown option is dropped, and
/// D-P011 doesn't read the words after it. The others would keep theirs.
#[test]
fn i28_words_after_context_keep_their_hard_denies() {
    let mut w = World::new();
    w.link(w.home().join(".ssh/id_rsa"), "sub/klink");
    let proj = w.proj.clone();
    let hard = Want::Hard("credential-read");
    let settings = all_settings(&["grep"]);
    for line in [
        "grep -r --context 3 --include=.npmrc token ~",
        "grep -r --context 3 --include .npmrc token ~",
        "grep -r -e '^' --context 3 --include=klink .",
        "grep -R -e '^' --context 2",
        "grep -e '^' --context=2 sub/klink",
    ] {
        w.direct(&proj, &settings, line, hard);
    }
    // found by D-P011, which FullAccess skips
    let blocked = [home(), home_prefix(&["grep"]), home_any()];
    for line in [
        "grep --context 2 -dsub/klink '^' empty",
        "grep -e '^' --context sub/klink",
        "grep -e '^' --context sub/**/klink",
        "grep -C sub/klink '^' empty",
    ] {
        w.direct(&proj, &blocked, line, hard);
        w.direct(&proj, &[full_access()], line, Want::Allow);
    }
    w.finish();
}

/// Issue 28: ordinary lines with a context run as before. A shortened
/// spelling is an option Atrium doesn't know, with or without its value,
/// though `grep` reads `--contex=3` as `--context=3`: stricter on purpose.
#[test]
fn i28_context_spellings_keep_their_verdicts() {
    let mut w = World::new();
    w.link(w.home().join(".ssh/id_rsa"), "sub/klink");
    w.file("README.md", "x");
    let proj = w.proj.clone();
    let home_dir = w.home().to_path_buf();
    for line in [
        "grep --context 3 foo README.md",
        "grep --context=3 foo README.md",
        "grep -C 3 foo README.md",
        "grep -C3 foo README.md",
    ] {
        let open = [home(), home_any(), full_access()];
        w.direct(&proj, &open, line, Want::Allow);
    }
    for line in [
        "grep --contex=3 foo src",
        "grep --cont=3 foo src",
        "grep --contex 3 foo src",
    ] {
        w.direct(&proj, &[home(), home_any()], line, Want::AskOrHard);
        w.direct(&proj, &[full_access()], line, Want::Allow);
    }
    let settings = all_settings(&["grep"]);
    let hard = Want::Hard("credential-read");
    let line = "grep --contex=3 .npmrc README.md";
    w.direct(&home_dir, &settings, line, hard);
    w.direct(&proj, &settings, "grep -e '^' --contex sub/klink", hard);
    w.finish();
}

/// M2S1-06 round 7, finding 3: D-P010's check of a big cwd spends caps of
/// its own, so it never makes a search of a clean tree Exhausted, and a cwd
/// is checked once in a call.
#[test]
fn m2s1_06_a_big_cwd_does_not_pad_the_search() {
    let mut w = World::new();
    w.file("small/a.txt", "x");
    w.file("small2/b.txt", "x");
    let cache = w.home().join(".config/chromium/Default/Cache");
    for i in 0..1_100 {
        std::fs::create_dir_all(cache.join(format!("d{i}"))).unwrap();
    }
    let small = w.proj.join("small").display().to_string();
    let small2 = w.proj.join("small2").display().to_string();
    let settings = [home_any(), full_access()];
    w.at(&cache, &settings, "rg foo d0", Want::Allow);
    w.at(&cache, &settings, &format!("rg foo {small}"), Want::Allow);
    w.at(
        &cache,
        &settings,
        &format!("rg foo {small} && rg foo {small2}"),
        Want::Allow,
    );
    // the big cwd named: its own caps run out, as before D-P010 (an ask
    // that is not Exhausted)
    w.at(&cache, &[full_access()], "rg foo .", Want::AskOrHard);
    w.finish();
}

/// D-P011: every word of a search that Atrium reads as no path (the
/// pattern, a flag, a flag's value) is still checked for hard denies,
/// whatever its flag tables say: the word, its glob's matches, a
/// `--name=value`'s value and each tail of a short cluster. Its hits block
/// in every setting but FullAccess, which runs the search. The false block
/// this accepts: a pattern that names a protected file where it runs.
#[test]
fn dp011_a_searchs_words_are_checked_for_hard_denies() {
    let mut w = World::new();
    w.link(w.home().join(".ssh/id_rsa"), "sub/klink");
    let home_dir = w.home().to_path_buf();
    let blocked = [home(), home_prefix(&["rg"]), home_any()];
    for line in [
        "rg -e sub/klink empty",
        "rg sub/klink empty",
        "rg --colors=sub/klink '^' empty",
        "rg -g sub/kl* '^' empty",
        "git grep --no-index -e sub/klink empty",
        // round 9, finding 2: a quoted `~` doesn't stand for a later
        // unquoted one
        "rg -e '~/proj/sub/klink' -e ~/proj/sub/klink empty",
        // round 9, finding 3: a `**` match the shell may make
        "rg -g sub/**/klink '^' empty",
    ] {
        w.cmd(&blocked, line, Want::Hard("credential-read"));
        w.cmd(&[full_access()], line, Want::Allow);
    }
    // a `--name=~/…` value is also read as an attached path, outside
    // D-P011, so it blocks in every setting
    w.cmd(
        &all_settings(&["rg"]),
        "rg --colors=~/proj/sub/klink -e ~/proj/sub/klink empty",
        Want::Hard("credential-read"),
    );
    // macOS `grep` takes `--context[=NUM]`, GNU `--context NUM` (round 8,
    // finding 1): the next word is checked either way
    for line in [
        "grep -dsub/klink '^' empty",
        "grep -e '^' --context sub/klink",
        "grep -r .npmrc proj",
        "grep -e '~/proj/sub/klink' --context ~/proj/sub/klink",
        "grep -e '^' --context sub/**/klink",
    ] {
        let at = if line.contains("proj") {
            home_dir.clone()
        } else {
            w.proj.clone()
        };
        w.at(&at, &[home_any()], line, Want::Hard("credential-read"));
        w.at(&at, &[full_access()], line, Want::Allow);
    }
    // a word naming no protected path changes nothing
    for line in [
        "rg -e foo empty",
        "grep -rn TODO empty",
        "rg -g '*.rs' foo empty",
    ] {
        w.cmd(&[home_any(), full_access()], line, Want::Allow);
    }
    w.finish();
}

/// M2S1-06 round 9, finding 1: D-P011's check stays linear in the line and
/// never exhausts the call, so a long pattern is still Allow and a hard deny
/// later in the line still wins: a long short-option word reads at most 64
/// tails, and each glob word expands once per cwd.
#[test]
fn m2s1_06_the_word_check_stays_linear() {
    let mut w = World::new();
    for k in 0..100 {
        w.file(&format!("f{k}.txt"), "x");
    }
    let long = format!("grep -e{} f0.txt", "a".repeat(4100));
    w.cmd(&[home_any(), full_access()], &long, Want::Allow);
    let globs = format!("rg {}foo f0.txt", "-g * ".repeat(150));
    for line in [format!("{long}; sudo id"), format!("{globs}; sudo id")] {
        w.cmd(
            &[home(), home_any(), full_access()],
            &line,
            Want::Hard("privilege-escalation"),
        );
    }
    w.finish();
}

/// `-e` words of decreasing length, each a 64-letter cluster, a `/` and a
/// tag of its own, so every one gives D-P011's check 65 new tails.
fn search_word_stair(n: usize) -> String {
    let mut s = String::new();
    let mut len = 4096usize;
    for k in 0..n {
        if k >= 17 {
            len = (len * 7 / 8).max(80);
        }
        let mut w = format!("-e{}/t{k}", "a".repeat(64));
        while w.len() < len {
            w.push('x');
        }
        s.push_str(&w);
        s.push(' ');
    }
    s
}

/// M2S1-06 round 10, findings 1 and 2: D-P011's check has one budget for
/// the call, so a line of search words can't spend the call's (a path
/// after 106 KB of them is still read), and a hit it found before it ran
/// out still stands. `big/a_klink` sorts first among the matches: the check
/// finds it, then runs out recording the rest. Each word's share is capped
/// by what the call has left (round 11).
///
/// Issue 55: where a call's budget ends depends on the length of its root's
/// path and on what lies beside it, so nothing here counts on a fixed place.
#[test]
fn m2s1_06_the_word_check_keeps_its_hits_and_its_share() {
    std::thread::scope(|threads| {
        for (len, siblings) in roots() {
            threads.spawn(move || {
                word_check_keeps_its_hits_and_its_share(World::rooted(len, siblings));
            });
        }
    });
}

/// The roots a test of the budget runs on, as [`World::rooted`] takes them:
/// a short path with nothing beside it and a long one with 200 folders
/// beside it, or the one `ATRIUM_TEST_ROOT=<length>:<siblings>` gives.
fn roots() -> Vec<(usize, usize)> {
    let Ok(given) = std::env::var("ATRIUM_TEST_ROOT") else {
        return vec![(40, 0), (140, 200)];
    };
    let (len, siblings) = given.split_once(':').expect("<length>:<siblings>");
    vec![(len.parse().unwrap(), siblings.parse().unwrap())]
}

fn word_check_keeps_its_hits_and_its_share(mut w: World) {
    let root = w.root_len();
    w.link(w.home().join(".ssh/id_rsa"), "sub/klink");
    w.dir("big");
    w.link(w.home().join(".ssh/id_rsa"), "big/a_klink");
    let blocked = [home(), home_prefix(&["rg"]), home_any()];
    let words = search_word_stair(150);
    let stair = format!("rg {words}sub/klink");
    let settings = [home(), home_any(), full_access()];
    w.cmd(&settings, &stair, Want::Hard("credential-read"));
    // This guards the one budget for all search words of a call. The line
    // above passes without it too: `sub/klink` costs little, and the reserve
    // finds it (M1-67). With an eighth of what is left for each word instead,
    // the words leave too little for two long paths and the link. So the
    // same words are read in both orders, without the reserve: the least
    // budget that finds the link before the search words, and the eighth
    // they may take, must find it after them (issue 55).
    let paths = format!("{} ", "/a".repeat(2000)).repeat(2) + "sub/klink";
    let before = format!("rg {paths} {words}");
    let after = format!("rg {words}{paths}");
    let want = Want::Hard("credential-read");
    let least = w.least_alloc(&full_access(), "stair, link first", &before, want, 0);
    let stair_on = (least + MARGINS[0]) * 8 / 7;
    w.hard_on(&settings, "stair", &after, stair_on);
    let line = "rg -g big/* '^' empty";
    // Each match costs its whole path, so how many the check can record
    // depends on the root. `big` gets the first number of files on which it
    // runs out: under FullAccess its hit doesn't count, and the Exhausted
    // ask shows (issue 55).
    let mut files = 0;
    loop {
        for _ in 0..5 {
            w.file(&format!("big/b{files:0>99}"), "");
            files += 1;
        }
        let d = block_on(w.gate(&w.proj, &full_access()).check(&cmd_check(line)));
        if ran_out(&d) {
            break;
        }
        assert!(files < 400, "root of {root}: the check never ran out");
    }
    w.cmd(&blocked, line, Want::Hard("credential-read"));
    // so it does on the least budget that finds it
    let hit = w.least_alloc(&home(), "hit in big", line, want, 0);
    assert!(
        ran_out(&w.verdict_on(&full_access(), line, hit)),
        "root of {root}: the check found its hit only when it read all"
    );
    // round 11, finding 1: after earlier words spent most of the call's
    // budget, the check takes at most an eighth of what is left, so a hard
    // deny later in the line is read as it is without the search
    // (under FullAccess the search's own hit doesn't count, so only the
    // later `cat` can deny: round 12, finding 2)
    let p = "/a".repeat(2000);
    let mut least = 0;
    let mut edges = Vec::new();
    for n in 14..=28 {
        let cat = format!("cat {}", vec![p.as_str(); n].join(" "));
        let plain = format!("{cat}; echo x; cat ~/.ssh/id_rsa");
        let search = format!("{cat}; rg -g big/* '^' empty; cat ~/.ssh/id_rsa");
        let settings = [home(), full_access()];
        w.cmd(&settings, &plain, Want::Hard("credential-read"));
        w.cmd(&settings, &search, Want::Hard("credential-read"));
        // The gate finds those on the reserve too (M1-67), so the share is
        // checked without it, at the edge of the budget. `-g nofile` costs
        // every other check the same, and D-P011 one `lstat`. The edge is
        // measured for each line, so it doesn't move with the root (issue
        // 55).
        let cheap = format!("{cat}; rg -g nofile '^' empty; cat ~/.ssh/id_rsa");
        least = w.least_alloc(&settings[1], &format!("n={n}, cheap"), &cheap, want, least);
        edges.push(least);
        for more in MARGINS {
            let name = format!("n={n}, {least} + {more}");
            w.hard_on(&settings, &name, &search, least + more);
        }
    }
    // (shown with `--nocapture`, or when the test fails)
    println!(
        "root of {root}: stair on {stair_on} bytes, {files} files in `big`, \
         hit from {hit} bytes, edges {edges:?}"
    );
    w.finish();
}

/// M2S1-06 round 12, finding 1: D-P011's records go to a list of their own,
/// charged to the check's share, so the check never grows the call's list
/// on the call's budget. 1,024 operands on `cat` leave that list full; the
/// search then runs out on a long absolute pattern (`-e /a/a/…`). The line
/// is compared to the same one with `x/a/a/…`, which every other check
/// reads at the same cost and D-P011 rejects with one `lstat`: a hard deny
/// after the search counts in both, on every root (issue 55).
#[test]
fn m2s1_06_the_word_check_never_grows_the_calls_list() {
    std::thread::scope(|threads| {
        for (len, siblings) in roots() {
            threads.spawn(move || {
                word_check_never_grows_the_calls_list(World::rooted(len, siblings));
            });
        }
    });
}

fn word_check_never_grows_the_calls_list(mut w: World) {
    let p = "/a".repeat(2000);
    let mut least = 0;
    for m in (0..2000).step_by(50) {
        let prefix = format!(
            "cat {}{} {}",
            "/x ".repeat(1005),
            vec![p.as_str(); 18].join(" "),
            "/a".repeat(m.max(1))
        );
        let cheap = format!("{prefix}; grep -e x{p}; cat ~/.ssh/id_rsa");
        let dear = format!("{prefix}; grep -e {p}; cat ~/.ssh/id_rsa");
        w.cmd(&[home()], &cheap, Want::Hard("credential-read"));
        w.cmd(&[home()], &dear, Want::Hard("credential-read"));
        // The gate finds both on the reserve too (M1-67), so every tenth
        // length (for the time it takes) is also compared without it, at
        // the edge of the budget, as in the test above.
        if m % 500 == 0 {
            let want = Want::Hard("credential-read");
            least = w.least_alloc(&home(), &format!("m={m}, cheap"), &cheap, want, least);
            for more in MARGINS {
                let name = format!("m={m}, {least} + {more}");
                w.hard_on(&[home()], &name, &dear, least + more);
            }
        }
    }
    w.finish();
}
