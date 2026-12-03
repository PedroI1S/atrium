//! M1-52: the M1 gate's policy bypasses (`docs/agents/reviews/M1-gate-findings.md`
//! B1–B3, m1), through `SessionGate` on the real filesystem: a temp folder
//! with a fake HOME, the project at `HOME/proj` as the session's working
//! directory.
//!
//! Every expected verdict comes from contract `m1-policy-rev4.md` and the
//! decisions (D-201 for B3), cited on each case. Nothing is executed, and the
//! real home folder and credential files are never touched.

#![cfg(unix)]

mod common_adversarial;

use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};

use atrium_agents::{GateDecision, ToolCheck, ToolGate};
use atrium_protocol::agent::ToolKind;
use atrium_protocol::policy::{Preset, Rule, RuleDecision, RuleMatcher, RuleScope};
use common_adversarial::{Tmp, block_on, cmd_check, prefix, rule};

/// The verdict a case wants, read off the gate's decision.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Want {
    /// `HardDeny { id }`: the gate denies with "Always blocked (id)".
    Hard(&'static str),
    Allow,
    Ask,
}

fn matches(d: &GateDecision, want: Want) -> bool {
    match (want, d) {
        (Want::Hard(id), GateDecision::Deny { reason }) => {
            reason.starts_with(&format!("Always blocked ({id})"))
        }
        (Want::Allow, GateDecision::Allow) => true,
        (Want::Ask, GateDecision::Ask { .. }) => true,
        _ => false,
    }
}

fn shown(d: &GateDecision) -> String {
    match d {
        GateDecision::Allow => "Allow".into(),
        GateDecision::Ask { .. } => "Ask".into(),
        GateDecision::Deny { reason } => format!("Deny({reason})"),
    }
}

/// An unscoped Any Allow rule for commands (§2's "Any rule" column).
fn any_rule() -> Vec<Rule> {
    vec![rule(
        RuleScope::Global,
        ToolKind::Execute,
        RuleMatcher::Any,
        RuleDecision::Allow,
        "any",
    )]
}

/// A prefix Allow rule on `argv` (§2's "Prefix or exact rules" column).
fn prefix_rule(argv: &[&str]) -> Vec<Rule> {
    vec![rule(
        RuleScope::Global,
        ToolKind::Execute,
        prefix(argv),
        RuleDecision::Allow,
        "prefix",
    )]
}

/// One setting of §2's table.
struct Setting {
    label: &'static str,
    preset: Preset,
    rules: Vec<Rule>,
}

fn home() -> Setting {
    Setting {
        label: "home",
        preset: Preset::Home,
        rules: vec![],
    }
}

fn home_prefix(argv: &[&str]) -> Setting {
    Setting {
        label: "home+prefix",
        preset: Preset::Home,
        rules: prefix_rule(argv),
    }
}

fn home_any() -> Setting {
    Setting {
        label: "home+any",
        preset: Preset::Home,
        rules: any_rule(),
    }
}

fn full_access() -> Setting {
    Setting {
        label: "full-access",
        preset: Preset::FullAccess,
        rules: vec![],
    }
}

/// Home, Home with an Any rule, and FullAccess: "in every setting".
fn every_setting() -> Vec<Setting> {
    vec![home(), home_any(), full_access()]
}

/// Collects failures so one run reports every case.
#[derive(Default)]
struct Report(Vec<String>);

impl Report {
    fn check(&mut self, t: &Tmp, cwd: &Path, s: &Setting, check: &ToolCheck, want: Want) {
        let g = t.gate_with("t1", 1, cwd, s.preset, s.rules.clone(), None);
        let d = block_on(g.gate.check(check));
        if !matches(&d, want) {
            self.0.push(format!(
                "{:?} [{}]: wanted {want:?}, got {}",
                check.subject,
                s.label,
                shown(&d)
            ));
        }
    }

    fn cmd(&mut self, t: &Tmp, cwd: &Path, s: &Setting, line: &str, want: Want) {
        self.check(t, cwd, s, &cmd_check(line), want);
    }

    fn finish(self) {
        assert!(self.0.is_empty(), "\n{}", self.0.join("\n"));
    }
}

/// `HOME/proj`, created.
fn proj(t: &Tmp) -> PathBuf {
    let p = t.home.join("proj");
    std::fs::create_dir_all(&p).unwrap();
    p
}

// ---------------------------------------------------------------------------
// B1: a `~` that isn't the word's first byte is literal (§3)
// ---------------------------------------------------------------------------

/// `home/.ssh/id_rsa` exists, `home/id_rsa` doesn't, and `proj/~` links to
/// `home/.ssh`.
fn b1_link_world() -> (Tmp, PathBuf) {
    let t = Tmp::new();
    t.write(".ssh/id_rsa", "secret");
    let p = proj(&t);
    symlink(t.home.join(".ssh"), p.join("~")).unwrap();
    (t, p)
}

/// §3: in `''~/id_rsa` and `""~/id_rsa` the word's first byte is a quote, so
/// the `~` is literal: the path is `./~/id_rsa`, which reaches
/// `home/.ssh/id_rsa` through the link. §5: an exact hit, so HardDeny in
/// every setting (§1 step 2). `''~/*` is expanded at the cwd (§5) and
/// matches the key the same way.
#[test]
fn b1_leading_empty_quotes_make_tilde_literal_credential_read() {
    let (t, p) = b1_link_world();
    let mut r = Report::default();
    for s in &every_setting() {
        for line in ["cat ''~/id_rsa", "cat \"\"~/id_rsa", "cat ''~/*"] {
            r.cmd(&t, &p, s, line, Want::Hard("credential-read"));
        }
    }
    r.finish();
}

/// §3, §5: `rm -rf ''~/proj/sub` deletes `./~/proj/sub`; `proj/~/proj` links
/// outside the cwd, so the target is outside it: HardDeny
/// recursive-delete-outside-cwd in every setting, an `rm` rule included
/// (§1 step 2 beats rules).
#[test]
fn b1_literal_tilde_recursive_delete_outside_cwd() {
    let t = Tmp::new();
    let p = proj(&t);
    std::fs::create_dir_all(t.home.join("elsewhere/sub")).unwrap();
    std::fs::create_dir_all(p.join("~")).unwrap();
    std::fs::create_dir_all(p.join("sub")).unwrap();
    symlink(t.home.join("elsewhere"), p.join("~/proj")).unwrap();
    let mut r = Report::default();
    let mut settings = every_setting();
    settings.push(home_prefix(&["rm"]));
    for s in &settings {
        r.cmd(
            &t,
            &p,
            s,
            "rm -rf ''~/proj/sub",
            Want::Hard("recursive-delete-outside-cwd"),
        );
    }
    r.finish();
}

/// The literal reading must not create false blocks: with `./~` an ordinary
/// folder, `cat ''~/notes.txt` reads `proj/~/notes.txt`, which is Clear
/// (§1, §5), so Home allows it as a read-only command (§2: "the preset").
#[test]
fn b1_literal_tilde_ordinary_folder_is_clear() {
    let t = Tmp::new();
    let p = proj(&t);
    std::fs::create_dir_all(p.join("~")).unwrap();
    std::fs::write(p.join("~/notes.txt"), "notes").unwrap();
    // a home file of the same name, which the `$HOME` reading would name
    t.write("notes.txt", "other");
    let mut r = Report::default();
    for s in &[home(), home_any(), full_access()] {
        r.cmd(&t, &p, s, "cat ''~/notes.txt", Want::Allow);
        r.cmd(&t, &p, s, "cat \"\"~/notes.txt", Want::Allow);
    }
    r.finish();
}

/// `~''/x` and `~""/x` are already outside the model (`UnsupportedTildeForm`),
/// so §2: Ask in Home and under prefix rules, and Allow* under FullAccess
/// and an unscoped Any rule, where only the best-effort pass runs and a miss
/// is not a finding (§2's footnote). The brief adds that `dev`'s matching
/// must not read them as `$HOME`: here `$HOME/proj` is the cwd itself, so
/// that reading would block `rm -rf ~''/proj` as a delete of the working
/// folder, while the real target `proj/~/proj` is an ordinary folder inside
/// it. So FullAccess and the Any rule allow it.
#[test]
fn b1_tilde_with_quoted_prefix_is_unread_and_not_home() {
    let t = Tmp::new();
    let p = proj(&t);
    std::fs::create_dir_all(p.join("~/proj")).unwrap();
    let mut r = Report::default();
    for line in ["rm -rf ~''/proj", "rm -rf ~\"\"/proj"] {
        r.cmd(&t, &p, &home(), line, Want::Ask);
        r.cmd(&t, &p, &home_prefix(&["rm"]), line, Want::Ask);
        r.cmd(&t, &p, &home_any(), line, Want::Allow);
        r.cmd(&t, &p, &full_access(), line, Want::Allow);
    }
    for line in ["cat ~''/x", "cat ~\"\"/x"] {
        r.cmd(&t, &p, &home(), line, Want::Ask);
        r.cmd(&t, &p, &home_prefix(&["cat"]), line, Want::Ask);
        r.cmd(&t, &p, &full_access(), line, Want::Allow);
    }
    r.finish();
}

// ---------------------------------------------------------------------------
// B2: `key=value` and `--flag=value` values, resolved at the unit's cwd
// ---------------------------------------------------------------------------

/// `home/.ssh/id_rsa` (a key) and Atrium's database exist; in the project,
/// `sub/link` and `~/link` (a folder named `~`) link to the key,
/// `sub/dblink` to the database, `sub/devlink` and `devlink` to `/dev/sda`,
/// and `a/` is an empty folder. There is no `home/link`.
fn b2_world() -> (Tmp, PathBuf) {
    let t = Tmp::new();
    t.write(".ssh/id_rsa", "secret");
    t.write(".local/share/atrium/atrium.db", "");
    let p = proj(&t);
    for d in ["sub", "a", "~"] {
        std::fs::create_dir_all(p.join(d)).unwrap();
    }
    symlink(t.home.join(".ssh/id_rsa"), p.join("sub/link")).unwrap();
    symlink(t.home.join(".ssh/id_rsa"), p.join("~/link")).unwrap();
    symlink(
        t.home.join(".local/share/atrium/atrium.db"),
        p.join("sub/dblink"),
    )
    .unwrap();
    symlink("/dev/sda", p.join("sub/devlink")).unwrap();
    symlink("/dev/sda", p.join("devlink")).unwrap();
    (t, p)
}

/// §5: a path operand's value after `=` is resolved at the unit's cwd,
/// `.` and `..` included; it reaches the key through `sub/link`, an exact
/// hit, so HardDeny credential-read in every setting (§1 step 2). §3: the
/// quoted `~` in `--files0-from='~/link'` is literal, so the value is
/// `./~/link`, which links to the key (there is no `home/link`).
#[test]
fn b2_value_with_dot_components_or_quoted_tilde_reaches_key() {
    let (t, p) = b2_world();
    let mut r = Report::default();
    for s in &every_setting() {
        for line in [
            "wc --files0-from=sub/./link",
            "du --files0-from=sub/./link",
            "wc --files0-from=a/../sub/link",
            "wc --files0-from='~/link'",
            "dd if=sub/./link",
        ] {
            r.cmd(&t, &p, s, line, Want::Hard("credential-read"));
        }
    }
    r.finish();
}

/// §5, §1 step 2: `dd if=sub/./dblink` reads Atrium's database through the
/// link: HardDeny atrium-self in every setting.
#[test]
fn b2_value_reaching_atrium_database_is_atrium_self() {
    let (t, p) = b2_world();
    let mut r = Report::default();
    for s in &every_setting() {
        r.cmd(&t, &p, s, "dd if=sub/./dblink", Want::Hard("atrium-self"));
    }
    r.finish();
}

/// The value's canonical path feeds `disk-wipe` (brief B2; §2's best-effort
/// pass, whose hit is a HardDeny, with P2's resolutions as on `dev`'s gate):
/// `dd of=link` with `link -> /dev/sda` writes the device. HardDeny in
/// every setting, a `dd` rule included (§1 step 2 beats rules). A link that
/// dangles (no `/dev/sda` on this machine) counts under its target's name
/// (§5).
#[test]
fn b2_dd_of_link_to_device_is_disk_wipe() {
    let (t, p) = b2_world();
    let mut r = Report::default();
    let mut settings = every_setting();
    settings.push(home_prefix(&["dd"]));
    for s in &settings {
        for line in ["dd of=sub/./devlink", "dd of=devlink"] {
            r.cmd(&t, &p, s, line, Want::Hard("disk-wipe"));
        }
    }
    r.finish();
}

/// An ordinary `dd` in the workspace keeps its verdict: `dd` is an unknown
/// tool, never Clear for Home's read-only list (§4), so Home asks (§2) and
/// FullAccess allows; no hard-deny check hits.
#[test]
fn b2_ordinary_dd_is_unchanged() {
    let (t, p) = b2_world();
    std::fs::write(p.join("in.img"), "data").unwrap();
    let mut r = Report::default();
    r.cmd(&t, &p, &home(), "dd if=in.img of=out.img", Want::Ask);
    r.cmd(
        &t,
        &p,
        &full_access(),
        "dd if=in.img of=out.img",
        Want::Allow,
    );
    r.finish();
}
