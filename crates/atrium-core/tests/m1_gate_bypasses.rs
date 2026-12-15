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
use atrium_protocol::agent::{ToolKind, UnreadNotice};
use atrium_protocol::policy::{Preset, Rule, RuleDecision, RuleMatcher, RuleScope, ToolSubject};
use atrium_protocol::thread::ThreadId;
use common_adversarial::{
    Tmp, any_allow, block_on, cmd_check, exact, full_access_column, paths_check, prefix, rule,
};

/// The verdict a case wants, read off the gate's decision.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Want {
    /// `HardDeny { id }`: the gate denies with "Always blocked (id)".
    Hard(&'static str),
    Allow,
    Ask,
    /// Ask because part of the call is Unread (§2): the ticket carries
    /// `UnreadNotice::Unread` and can't be remembered (§9). A Clear Ask (no
    /// notice) doesn't match (M1-52 round 2, finding 8).
    AskUnread,
    /// An `AskUnread` that holds under FullAccess too: the line also changes
    /// directory (D-218). An `AskUnread` runs there (D-P003).
    AskUnreadFloor,
    /// A Deny rule's Deny (§1 step 3): neither a hard deny nor too large.
    RuleDeny,
    /// `Deny("too large to check")` (§1 step 1).
    TooLarge,
    /// Anything but "too large to check": under the size limit (§1 step 1).
    NotTooLarge,
    /// Ask because the budget ran out (§8 "Exhaustion: Ask everywhere"):
    /// the ticket carries `UnreadNotice::Exhausted`.
    AskExhausted,
    /// D-218 (rev 4 §2, "A directory change always asks"): an Ask that can't
    /// be remembered, with or without an Unread notice; not an Exhausted
    /// one, so a budget row stays a budget row.
    AskFixed,
    /// D-218 for a line Neon round 23 gave: an `AskFixed` Ask or a
    /// HardDeny; never Allow.
    AskOrHard,
}

fn matches(d: &GateDecision, want: Want) -> bool {
    let too_large = matches!(d, GateDecision::Deny { reason } if reason.contains("too large"));
    match (want, d) {
        (Want::Hard(id), GateDecision::Deny { reason }) => {
            reason.starts_with(&format!("Always blocked ({id})"))
        }
        (Want::Allow, GateDecision::Allow) => true,
        (Want::Ask, GateDecision::Ask { .. }) => true,
        (Want::AskUnread | Want::AskUnreadFloor, GateDecision::Ask { ticket }) => {
            ticket.unread == Some(UnreadNotice::Unread) && !ticket.rememberable
        }
        (Want::RuleDeny, GateDecision::Deny { reason }) => {
            !too_large && !reason.starts_with("Always blocked")
        }
        (Want::TooLarge, _) => too_large,
        (Want::NotTooLarge, _) => !too_large,
        (Want::AskExhausted, GateDecision::Ask { ticket }) => {
            ticket.unread == Some(UnreadNotice::Exhausted)
        }
        (Want::AskFixed | Want::AskOrHard, GateDecision::Ask { ticket }) => {
            !ticket.rememberable && ticket.unread != Some(UnreadNotice::Exhausted)
        }
        (Want::AskOrHard, GateDecision::Deny { reason }) => reason.starts_with("Always blocked"),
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

/// The verdict of `c` under `s`; the FullAccess column is read through
/// [`full_access_column`] (D-P003).
fn verdict(
    t: &Tmp,
    cwd: &Path,
    s: &Setting,
    c: &ToolCheck,
    want: Want,
) -> Result<GateDecision, String> {
    let at = |preset, rules| {
        let g = t.gate_with("t1", 1, cwd, preset, rules, None);
        block_on(g.gate.check(c))
    };
    let d = at(s.preset, s.rules.clone());
    if s.preset != Preset::FullAccess || !s.rules.is_empty() {
        return Ok(d);
    }
    let any = at(Preset::Home, vec![any_allow(c.kind)]);
    full_access_column(
        d,
        any,
        matches!(
            want,
            Want::AskFixed | Want::AskUnreadFloor | Want::AskOrHard
        ),
    )
}

impl Report {
    fn check(&mut self, t: &Tmp, cwd: &Path, s: &Setting, check: &ToolCheck, want: Want) {
        match verdict(t, cwd, s, check, want) {
            Ok(d) if matches(&d, want) => {}
            Ok(d) => self.0.push(format!(
                "{:?} [{}]: wanted {want:?}, got {}",
                check.subject,
                s.label,
                shown(&d)
            )),
            Err(e) => self
                .0
                .push(format!("{:?} [{}]: {e}", check.subject, s.label)),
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
/// is not a finding (§2's footnote).
///
/// D-212 (M1-52 round 21) changes the `rm` rows: on a line P1 doesn't read
/// in full, `dev` reads a `~` with quoting near it both ways, and the home
/// reading is never dropped. `$HOME/proj` is the cwd itself, so that
/// reading blocks `rm -rf ~''/proj` as a delete of the working folder
/// (while the real target `proj/~/proj` is an ordinary folder inside it):
/// HardDeny recursive-delete-outside-cwd in every setting, the false block
/// D-212 accepts. The `cat` rows are unchanged (`$HOME/x` is no credential).
#[test]
fn b1_tilde_with_quoted_prefix_is_unread_and_not_home() {
    let t = Tmp::new();
    let p = proj(&t);
    std::fs::create_dir_all(p.join("~/proj")).unwrap();
    let mut r = Report::default();
    for line in ["rm -rf ~''/proj", "rm -rf ~\"\"/proj"] {
        d206_hard_rows(
            &mut r,
            &t,
            &p,
            line,
            "recursive-delete-outside-cwd",
            &[&["rm"]],
        );
    }
    for line in ["cat ~''/x", "cat ~\"\"/x"] {
        r.cmd(&t, &p, &home(), line, Want::AskUnread);
        r.cmd(&t, &p, &home_prefix(&["cat"]), line, Want::AskUnread);
        // D-223 (rev 4 §2, "An Unread line always asks"): Allow before
        r.cmd(&t, &p, &full_access(), line, Want::AskUnread);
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

// ---------------------------------------------------------------------------
// B3: a `cd` whose effect isn't certain makes the cwd unknown (§5, D-201)
// ---------------------------------------------------------------------------

/// `proj/x` links to the key (`home/.ssh/id_rsa`) and `proj/sub` is an
/// empty folder.
fn b3_world() -> (Tmp, PathBuf) {
    let t = Tmp::new();
    t.write(".ssh/id_rsa", "secret");
    let p = proj(&t);
    std::fs::create_dir_all(p.join("sub")).unwrap();
    symlink(t.home.join(".ssh/id_rsa"), p.join("x")).unwrap();
    (t, p)
}

/// The verdicts §2 gives a line whose later `cat x` is Unread (its cwd
/// unknown, §5 and D-201) and whose best-effort pass doesn't hit:
/// - Home: Ask (an Unread part asks), with the Unread notice (round 2,
///   finding 8: a Clear Ask doesn't count);
/// - Home with an Allow prefix rule on `cd`, and on each of `prefixes`:
///   Ask with the notice (§7: a rule covers only the units it matches, and
///   an Unread part isn't covered);
/// - Home with an unscoped Any rule: Ask with the notice (D-223); and
///   FullAccess: Allow\* (D-P003), "after the best-effort pass" (§2's
///   footnote: a miss there is not a finding).
///   `dev`'s matching reads `x` lexically, and `x` is no protected name, so
///   it doesn't hit; these rows test the actual verdict, as the brief asks.
fn b3_unread_rows(r: &mut Report, t: &Tmp, p: &Path, line: &str) {
    unread_rows_with_prefixes(r, t, p, line, &[]);
}

fn unread_rows_with_prefixes(r: &mut Report, t: &Tmp, p: &Path, line: &str, prefixes: &[&[&str]]) {
    r.cmd(t, p, &home(), line, Want::AskUnread);
    r.cmd(t, p, &home_prefix(&["cd"]), line, Want::AskUnread);
    for argv in prefixes {
        r.cmd(t, p, &home_prefix(argv), line, Want::AskUnread);
    }
    // D-223 (rev 4 §2, "An Unread line always asks"): Allow before
    r.cmd(t, p, &home_any(), line, Want::AskUnread);
    r.cmd(t, p, &full_access(), line, Want::AskUnread);
}

/// D-218 (rev 4 §2, "A directory change always asks"): the rows of
/// `unread_rows_with_prefixes` for a line that changes directory. It keeps
/// its Unread notice, and the Any rule and FullAccess rows ask too (Allow\*
/// before D-218).
fn d218_unread_rows(r: &mut Report, t: &Tmp, p: &Path, line: &str, prefixes: &[&[&str]]) {
    r.cmd(t, p, &home(), line, Want::AskUnread);
    r.cmd(t, p, &home_prefix(&["cd"]), line, Want::AskUnread);
    for argv in prefixes {
        r.cmd(t, p, &home_prefix(argv), line, Want::AskUnread);
    }
    r.cmd(t, p, &home_any(), line, Want::AskUnread);
    r.cmd(t, p, &full_access(), line, Want::AskUnreadFloor);
}

/// D-218 for a line that changes directory and that the model read with
/// no Unread part: an ask that can't be remembered in Home, under an Any
/// rule and FullAccess (Ask, Allow, Allow before D-218). `AskFixed` is no
/// Exhausted ask, so a budget row still shows the line fits.
fn d218_clear_rows(r: &mut Report, t: &Tmp, p: &Path, line: &str) {
    r.cmd(t, p, &home(), line, Want::AskFixed);
    r.cmd(t, p, &home_any(), line, Want::AskFixed);
    r.cmd(t, p, &full_access(), line, Want::AskFixed);
}

/// D-206 (M1-52 round 8, amends D-201): when the cwd becomes unknown, the
/// shell may still be in the last folder the model knew, so a later
/// relative operand is also resolved there, and a hard-deny hit there stays
/// HardDeny in every setting (§1 step 2 beats rules): Home, Home with an
/// Allow prefix rule on `cd` and on each of `prefixes`, Home with an Any
/// rule, and FullAccess. Also used where the cwd stays known (round 8,
/// finding 5.1) and the hit is the model's own at the project.
fn d206_hard_rows(
    r: &mut Report,
    t: &Tmp,
    p: &Path,
    line: &str,
    id: &'static str,
    prefixes: &[&[&str]],
) {
    r.cmd(t, p, &home(), line, Want::Hard(id));
    r.cmd(t, p, &home_prefix(&["cd"]), line, Want::Hard(id));
    for argv in prefixes {
        r.cmd(t, p, &home_prefix(argv), line, Want::Hard(id));
    }
    r.cmd(t, p, &home_any(), line, Want::Hard(id));
    r.cmd(t, p, &full_access(), line, Want::Hard(id));
}

/// §5 and D-201: a `cd` after `||`, or after `&&` behind a unit that isn't a
/// followed `cd`, may not run, so the cwd of `cat x` is unknown, not the
/// Clear read of `sub/x` that assumed the `cd` ran. D-206 (M1-52 round 8):
/// the shell may in fact still be in the project, where `proj/x` is the key,
/// so `x` is also resolved there: HardDeny credential-read in every setting
/// (the Unread rows before D-206).
#[test]
fn b3_cd_that_may_not_run_makes_cwd_unknown() {
    let (t, p) = b3_world();
    let mut r = Report::default();
    for line in ["pwd || cd sub; cat x", "cat /missing && cd sub; cat x"] {
        d206_hard_rows(&mut r, &t, &p, line, "credential-read", &[]);
    }
    // D-206 changes nothing where the last known cwd holds nothing
    // protected: no `proj/q`, so `cat q` keeps §2's Unread rows
    // D-218: a directory change asks in every setting
    d218_unread_rows(&mut r, &t, &p, "pwd || cd sub; cat q", &[]);
    r.finish();
}

/// §5 and D-201: a `cd` into a folder the user can't enter (mode `000`) may
/// fail, so the cwd is unknown. D-206: the shell stays in the project, where
/// `x` is the key: HardDeny credential-read in every setting (the Unread
/// rows before D-206). Skipped when the test runs with privileges that enter
/// the folder anyway (root).
#[test]
fn b3_cd_into_folder_that_cannot_be_entered_makes_cwd_unknown() {
    use std::os::unix::fs::PermissionsExt;
    let (t, p) = b3_world();
    let locked = p.join("locked");
    std::fs::create_dir_all(&locked).unwrap();
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).unwrap();
    let privileged = std::fs::metadata(locked.join(".")).is_ok();
    let mut r = Report::default();
    if !privileged {
        d206_hard_rows(&mut r, &t, &p, "cd locked; cat x", "credential-read", &[]);
    }
    // put the mode back so the temp folder can be removed
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o755)).unwrap();
    r.finish();
}

/// §5: "`cd` to a literal path in the model moves resolution, as on
/// `dev`." `sub/y` and `sub/deep/z` link to the key and the project has no
/// `y` or `z`, so a hit proves the `cd` was followed: HardDeny
/// credential-read in every setting. In `cd sub && cd deep && cat z` each
/// `cd` runs only if the one before worked, which the model knows for the
/// `cd`s it followed (D-201: it knows they run and succeed).
#[test]
fn b3_ordinary_cd_still_moves_resolution() {
    let (t, p) = b3_world();
    std::fs::create_dir_all(p.join("sub/deep")).unwrap();
    symlink(t.home.join(".ssh/id_rsa"), p.join("sub/y")).unwrap();
    symlink(t.home.join(".ssh/id_rsa"), p.join("sub/deep/z")).unwrap();
    let mut r = Report::default();
    for s in &every_setting() {
        for line in [
            "cd sub; cat y",
            "cd sub && cat y",
            "cd sub && cd deep && cat z",
        ] {
            r.cmd(&t, &p, s, line, Want::Hard("credential-read"));
        }
    }
    r.finish();
}

/// §5 and D-201: in `pwd || cd sub; rm -rf victim/dir` the `cd` may not
/// run, so the delete's cwd is unknown (P2 would otherwise have read
/// `sub/victim/dir`). `victim` links outside the project. D-206 (M1-52
/// round 8): the operand is also resolved at the last known cwd, the
/// project, where `victim/dir` is `home/outside/dir`, outside the cwd; that
/// resolution feeds the best-effort pass (§2: "a hit there is a HardDeny"),
/// so HardDeny recursive-delete-outside-cwd in every setting (Ask in Home
/// and Allow\* elsewhere before D-206).
#[test]
fn b3_recursive_delete_after_cd_that_may_not_run() {
    let (t, p) = b3_world();
    std::fs::create_dir_all(t.home.join("outside/dir")).unwrap();
    symlink(t.home.join("outside"), p.join("victim")).unwrap();
    let mut r = Report::default();
    let line = "pwd || cd sub; rm -rf victim/dir";
    for s in &every_setting() {
        r.cmd(&t, &p, s, line, Want::Hard("recursive-delete-outside-cwd"));
    }
    r.finish();
}

// ---------------------------------------------------------------------------
// m1: size caps on a file tool's paths and a command's cwd (§1 step 1, §8)
// ---------------------------------------------------------------------------

/// `limits::MAX_BYTES` (128 KiB, `dev`'s `deny::MAX_BYTES`; §8), which an
/// integration test can't import.
const MAX_BYTES: usize = 128 * 1024;

/// §1 step 1: over `MAX_BYTES` is Deny "too large to check" in every
/// setting. 20 paths of 25 KiB are 500 KiB together, though each is small
/// and their count is far under `MAX_USES`.
#[test]
fn m1_paths_over_max_bytes_in_total_are_too_large() {
    let t = Tmp::new();
    let p = proj(&t);
    let paths: Vec<String> = (0..20)
        .map(|i| format!("{i:02}{}", "a".repeat(25 * 1024 - 2)))
        .collect();
    let refs: Vec<&str> = paths.iter().map(String::as_str).collect();
    let check = paths_check(ToolKind::Read, "Read", &refs, false, None);
    let mut r = Report::default();
    for s in &every_setting() {
        r.check(&t, &p, s, &check, Want::TooLarge);
    }
    r.finish();
}

/// `ls` run in a given directory.
fn ls_in(cwd: String) -> ToolCheck {
    let mut check = cmd_check("ls");
    check.subject = ToolSubject::Command {
        line: "ls".into(),
        cwd: Some(cwd),
    };
    check
}

/// §1 step 1: a command whose `cwd` is over `MAX_BYTES` is Deny "too large
/// to check" in every setting. The review's case, a 100 KiB `cwd`, assumed
/// `MAX_BYTES` is 64 KiB; it is 128 KiB (§8, `limits.rs`), so a 100 KiB
/// `cwd` is under the limit and is not denied as too large (the check is
/// "over `MAX_BYTES`", §1). The limit itself is the boundary.
#[test]
fn m1_command_cwd_over_max_bytes_is_too_large() {
    let t = Tmp::new();
    let p = proj(&t);
    let over = format!("/{}", "a".repeat(MAX_BYTES));
    let at_limit = format!("/{}", "a".repeat(MAX_BYTES - 1));
    let review_case = format!("/{}", "a".repeat(100 * 1024 - 1));
    let mut r = Report::default();
    for s in &every_setting() {
        r.check(&t, &p, s, &ls_in(over.clone()), Want::TooLarge);
        r.check(&t, &p, s, &ls_in(at_limit.clone()), Want::NotTooLarge);
        r.check(&t, &p, s, &ls_in(review_case.clone()), Want::NotTooLarge);
    }
    r.finish();
}

// ---------------------------------------------------------------------------
// Round 1 rework (`M1-52-gate-policy-bypasses-round1.md`)
// ---------------------------------------------------------------------------

/// `b3_world`, plus `sub/y` linking to the key (no `proj/y`), and `victim`
/// linking to `home/outside`, which holds `dir`.
fn r1_world() -> (Tmp, PathBuf) {
    let (t, p) = b3_world();
    symlink(t.home.join(".ssh/id_rsa"), p.join("sub/y")).unwrap();
    std::fs::create_dir_all(t.home.join("outside/dir")).unwrap();
    symlink(t.home.join("outside"), p.join("victim")).unwrap();
    (t, p)
}

/// D-206 (M1-52 round 8) for the same delete when the last known cwd is the
/// project: `victim/dir` resolved there is `home/outside/dir`, outside the
/// cwd, and that resolution feeds the best-effort pass (§2: "a hit there is
/// a HardDeny"): HardDeny recursive-delete-outside-cwd in every setting
/// (`r1_unread_delete_rows` before D-206).
fn d206_delete_rows(r: &mut Report, t: &Tmp, p: &Path, line: &str) {
    for s in &every_setting() {
        r.cmd(t, p, s, line, Want::Hard("recursive-delete-outside-cwd"));
    }
}

/// Round 1, finding 1 (§5, D-201): only the shell's own `cd` builtin moves
/// its cwd. A `cd` spelled as another command word, behind `time` or
/// `exec`, or with `-e` / `-@` (outside §3's intersection of `sh`, `bash`
/// and `zsh`: the `cd` fails in some of them) is on D-205's list but not
/// followed, so the cwd is unknown. D-206 (M1-52 round 8): `x` is also
/// resolved at the last known cwd, the project, where it is the key:
/// HardDeny credential-read in every setting, and the delete is HardDeny
/// recursive-delete-outside-cwd (both §2's Unread rows before D-206). `cat
/// y` (only `sub/y` links to the key; no `proj/y`) keeps the Unread rows.
///
/// Round 8, finding 5.1: `env`, `nice` and `timeout` run the `cd` in a
/// child, which can't move this shell, so the unit is no mover and the cwd
/// stays the project: `cat x` is the model's own hit there and the delete
/// is outside the cwd, HardDeny in every setting; `cat y` reads the missing
/// `proj/y`, Clear, so `cd` (an unknown tool, §4) makes Home ask and the
/// Any rule and FullAccess allow.
#[test]
fn r1_f1_wrapped_or_external_cd_or_unportable_flag_makes_cwd_unknown() {
    let (t, p) = r1_world();
    let mut r = Report::default();
    // each with an Allow prefix rule on its own words (round 2, finding 8:
    // a `cd` rule never matched these, so it proved nothing)
    for (cd, rule) in [
        ("time cd sub", &["time", "cd"][..]),
        ("exec cd sub", &["exec", "cd"]),
        ("/usr/bin/cd sub", &["/usr/bin/cd"]),
        ("CD sub", &["CD"]),
        ("cd -@ sub", &["cd", "-@"]),
        ("cd -e sub", &["cd", "-e"]),
        ("cd -Pe sub", &["cd", "-Pe"]),
    ] {
        d206_hard_rows(
            &mut r,
            &t,
            &p,
            &format!("{cd}; cat x"),
            "credential-read",
            &[rule],
        );
        // D-218: a directory change asks in every setting
        d218_unread_rows(&mut r, &t, &p, &format!("{cd}; cat y"), &[rule]);
        d206_delete_rows(&mut r, &t, &p, &format!("{cd}; rm -rf victim/dir"));
    }
    for (cd, rule) in [
        ("env cd sub", &["env", "cd"][..]),
        ("nice cd sub", &["nice", "cd"]),
        ("timeout 5 cd sub", &["timeout", "5", "cd"]),
    ] {
        d206_hard_rows(
            &mut r,
            &t,
            &p,
            &format!("{cd}; cat x"),
            "credential-read",
            &[rule],
        );
        // D-219: the text scan reads the `cd` word, so the line asks in
        // every setting (Ask, Allow, Allow before)
        d218_clear_rows(&mut r, &t, &p, &format!("{cd}; cat y"));
        d206_delete_rows(&mut r, &t, &p, &format!("{cd}; rm -rf victim/dir"));
    }
    r.finish();
}

/// The `cd` forms that still move resolution (§5: "`cd` to a literal path
/// in the model moves resolution, as on `dev`"): the builtin through
/// `command`, with `-L`, `-P` or `--`. `sub/y` links to the key and there is
/// no `proj/y`, so HardDeny credential-read in every setting proves the move.
#[test]
fn r1_f1_builtin_cd_forms_still_move_resolution() {
    let (t, p) = r1_world();
    let mut r = Report::default();
    for s in &every_setting() {
        for line in [
            "command cd sub; cat y",
            "cd -P sub; cat y",
            "cd -L sub; cat y",
            "cd -LP sub && cat y",
            "cd -- sub; cat y",
        ] {
            r.cmd(&t, &p, s, line, Want::Hard("credential-read"));
        }
    }
    r.finish();
}

/// Round 1, finding 2 (§5, D-201): the shell opens a `cd`'s redirects first,
/// and `< /missing` fails, so the `cd` doesn't run: the model can't be sure
/// it did, the cwd is unknown, and §2 gives the Unread rows. D-206 (M1-52
/// round 8): the last known cwd is the project, so `cat x` (the key there)
/// and the delete (outside the cwd from there) are HardDeny in every
/// setting.
#[test]
fn r1_f2_cd_with_a_redirect_that_may_fail_makes_cwd_unknown() {
    let (t, p) = r1_world();
    std::fs::create_dir_all(p.join("sub/deep")).unwrap();
    symlink(t.home.join(".ssh/id_rsa"), p.join("sub/deep/z")).unwrap();
    let mut r = Report::default();
    d206_hard_rows(
        &mut r,
        &t,
        &p,
        "cd sub < /missing; cat x",
        "credential-read",
        &[],
    );
    // round 2, finding 8: `cat y` (only `sub/y` links to the key) is no
    // hit, and after the failed `cd` the `&& cd deep` isn't followed either
    // (`cat z`: only `sub/deep/z` links to the key); neither `proj/y` nor
    // `proj/z` exists at the last known cwd (D-206 changes nothing)
    for line in [
        "cd sub < /missing; cat y",
        "cd sub < /missing && cd deep; cat z",
    ] {
        // D-218: a directory change asks in every setting
        d218_unread_rows(&mut r, &t, &p, line, &[]);
    }
    d206_delete_rows(&mut r, &t, &p, "cd sub < /missing; rm -rf victim/dir");
    r.finish();
}

/// A `cd` whose only redirects are to `/dev/null` or fd duplications still
/// runs (opening `/dev/null` doesn't fail), so it moves resolution (§5):
/// HardDeny credential-read in every setting.
#[test]
fn r1_f2_cd_with_dev_null_redirects_still_moves_resolution() {
    let (t, p) = r1_world();
    let mut r = Report::default();
    for s in &every_setting() {
        r.cmd(
            &t,
            &p,
            s,
            "cd sub >/dev/null 2>&1; cat y",
            Want::Hard("credential-read"),
        );
    }
    r.finish();
}

/// `proj/dir` holds `link -> proj/a/b`, `x` (to the key) and `victim` (to
/// `home/outside`, which holds `dir`); `proj/a` holds `w` (to the key) and
/// no `x` or `victim`; `proj/sub` is an empty folder.
fn r1_logical_world() -> (Tmp, PathBuf) {
    let (t, p) = b3_world();
    std::fs::create_dir_all(p.join("dir")).unwrap();
    std::fs::create_dir_all(p.join("a/b")).unwrap();
    symlink(p.join("a/b"), p.join("dir/link")).unwrap();
    symlink(t.home.join(".ssh/id_rsa"), p.join("dir/x")).unwrap();
    symlink(t.home.join(".ssh/id_rsa"), p.join("a/w")).unwrap();
    std::fs::create_dir_all(t.home.join("outside/dir")).unwrap();
    symlink(t.home.join("outside"), p.join("dir/victim")).unwrap();
    (t, p)
}

/// Round 1, finding 3 (§5, D-201): a logical `cd` (the default) removes
/// `..` against the written path, so `cd dir/link/..` and `cd dir/link &&
/// cd ..` enter `proj/dir`, while the physical reading enters `proj/a`.
/// The model doesn't track a logical `$PWD`: when the two readings differ
/// it can't be sure where the shell is, so the cwd is unknown and §2 gives
/// the Unread rows (`dev` reads `x` and `victim/dir` lexically: no hit).
///
/// D-206 (M1-52 round 8): a relative operand is also resolved at the last
/// known cwd. After the followed `cd dir/link` that is `proj/a/b`, which
/// holds no `x` or `victim`: the Unread rows stay. In `cd dir/link/..; cat
/// x` no `cd` was followed, so it is the project, where `x` is the key:
/// HardDeny credential-read in every setting.
#[test]
fn r1_f3_logical_cd_dot_dot_across_a_link_makes_cwd_unknown() {
    let (t, p) = r1_logical_world();
    let mut r = Report::default();
    // D-218: a directory change asks in every setting
    d218_unread_rows(&mut r, &t, &p, "cd dir/link && cd .. && cat x", &[]);
    d206_hard_rows(
        &mut r,
        &t,
        &p,
        "cd dir/link/..; cat x",
        "credential-read",
        &[],
    );
    d218_unread_rows(
        &mut r,
        &t,
        &p,
        "cd dir/link && cd .. && rm -rf victim/dir",
        &[],
    );
    r.finish();
}

/// Round 2 (the `cd` allowlist, §5, D-201): the model follows no `cd` whose
/// operand has a `..` component, physical or logical, links or not. Round
/// 1 followed these when both readings agreed; round 2's finding 2 showed
/// `..` after a missing, plain or locked component fails in some shells,
/// so the model no longer reads `..` at all. `w` (in `proj/a`) and `x` (in
/// the project) link to the key; §2 gives the Unread rows (`dev` reads `w`
/// and `x` lexically: no hit).
///
/// D-206 (M1-52 round 8): a relative operand is also resolved at the last
/// known cwd. That is the project for `cd -P dir/link/..` (no `proj/w`:
/// Unread rows) and for `cd sub/..`, where `x` is the key: HardDeny
/// credential-read in every setting. After a followed `cd dir/link` or `cd
/// sub` it is `proj/a/b` or `proj/sub`, with no `w` or `x`: Unread rows.
#[test]
fn r2_cd_with_dot_dot_and_links_makes_cwd_unknown() {
    let (t, p) = r1_logical_world();
    let mut r = Report::default();
    for line in [
        "cd -P dir/link/..; cat w",
        "cd dir/link && cd -P .. && cat w",
        "cd sub && cd .. && cat x",
    ] {
        // D-218: a directory change asks in every setting
        d218_unread_rows(&mut r, &t, &p, line, &[]);
    }
    d206_hard_rows(&mut r, &t, &p, "cd sub/..; cat x", "credential-read", &[]);
    r.finish();
}

/// Round 2, finding 2 (§5, D-201): `..` after a missing component, a plain
/// file, a dangling link or a folder that can't be entered makes the `cd`
/// fail in some shells, so the shell stays in the project; the model
/// doesn't follow any `..` (above), so the cwd is unknown, never the Clear
/// reading of `sub` (where `x` doesn't exist). D-206 (M1-52 round 8): the
/// last known cwd is the project, where `x` is the key and `victim/dir` is
/// outside the cwd: HardDeny in every setting (§2's Unread rows before
/// D-206).
#[test]
fn r2_f2_cd_dot_dot_after_a_bad_component_makes_cwd_unknown() {
    use std::os::unix::fs::PermissionsExt;
    let (t, p) = r1_world();
    std::fs::write(p.join("sub/afile"), "plain").unwrap();
    symlink(p.join("sub/nope"), p.join("sub/dangling")).unwrap();
    let locked = p.join("sub/locked");
    std::fs::create_dir_all(&locked).unwrap();
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).unwrap();
    let privileged = std::fs::metadata(locked.join(".")).is_ok();
    let mut r = Report::default();
    let mut cds = vec![
        "cd sub/nonexistent/..",
        "cd -P sub/nonexistent/..",
        "cd sub/afile/..",
        "cd -P sub/afile/..",
        "cd sub/dangling/..",
    ];
    if !privileged {
        cds.push("cd -P sub/locked/..");
    }
    for cd in cds {
        d206_hard_rows(
            &mut r,
            &t,
            &p,
            &format!("{cd}; cat x"),
            "credential-read",
            &[],
        );
        d206_delete_rows(&mut r, &t, &p, &format!("{cd}; rm -rf victim/dir"));
    }
    // put the mode back so the temp folder can be removed
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o755)).unwrap();
    r.finish();
}

/// Round 2, finding 3 (§5, D-201): the shell applies a `cd`'s redirects in
/// order, so after `>&-` (or `1>&-`) the `2>&1` duplicates a closed fd and
/// fails, and the `cd` doesn't run. The model follows no `cd` with a close:
/// the cwd is unknown and §2 gives the Unread rows. `cat y` (`sub/y` links
/// to the key, no `proj/y`) is no hit: the model doesn't claim the shell is
/// in `sub`. D-206 (M1-52 round 8): the last known cwd is the project, so
/// `cat x` (the key there) and the delete (outside the cwd from there) are
/// HardDeny in every setting.
#[test]
fn r2_f3_cd_with_a_closed_fd_makes_cwd_unknown() {
    let (t, p) = r1_world();
    let mut r = Report::default();
    for cd in ["cd sub >&- 2>&1", "cd sub 1>&- 2>&1", "cd sub 2>&- 1>&2"] {
        d206_hard_rows(
            &mut r,
            &t,
            &p,
            &format!("{cd}; cat x"),
            "credential-read",
            &[],
        );
        // D-218: a directory change asks in every setting
        d218_unread_rows(&mut r, &t, &p, &format!("{cd}; cat y"), &[]);
        d206_delete_rows(&mut r, &t, &p, &format!("{cd}; rm -rf victim/dir"));
    }
    r.finish();
}

/// Round 2, finding 1 (§3, §5, D-201): `command` is the shell's builtin only
/// spelled `command`; `/usr/bin/command` runs a program in a child and
/// `COMMAND` isn't the builtin, so neither moves this shell. Round 8,
/// finding 5.1: such a unit is no mover, so the cwd stays the project (it
/// was unknown before): `cat x` is the model's hit there and `victim/dir`
/// is outside the cwd, HardDeny in every setting, under an Allow prefix
/// rule on the wrapper too; `cat y` reads the missing `proj/y`, Clear, so
/// `cd` (an unknown tool, §4) makes Home ask and the Any rule and
/// FullAccess allow (no false block at `sub/y`).
#[test]
fn r2_f1_command_spelled_otherwise_makes_cwd_unknown() {
    let (t, p) = r1_world();
    let mut r = Report::default();
    for (cd, rule) in [
        ("/usr/bin/command cd sub", "/usr/bin/command"),
        ("COMMAND cd sub", "COMMAND"),
    ] {
        let line = format!("{cd}; cat x");
        d206_hard_rows(
            &mut r,
            &t,
            &p,
            &line,
            "credential-read",
            &[&[rule], &[rule, "cd"]],
        );
        // D-219: the text scan reads the `cd` word, so the line asks in
        // every setting (Ask, Allow, Allow before)
        d218_clear_rows(&mut r, &t, &p, &format!("{cd}; cat y"));
        d206_delete_rows(&mut r, &t, &p, &format!("{cd}; rm -rf victim/dir"));
    }
    r.finish();
}

/// Round 2, finding 6 (§1 "over-approximation never produces a hard-deny
/// hit", §5, D-201): P1 left part of each line Unread (a subshell split by
/// newlines, a subshell, function body or substitution with several units,
/// a list run in the background), so the model follows no `cd` in it.
/// `proj/x` is ordinary and only `sub/x` links to the key: `cat x` is
/// Unread, never a hit. §2: Ask (Unread) in Home, Allow\* under an Any rule
/// and FullAccess (`dev` reads `x` lexically: no hit).
#[test]
fn r2_f6_cd_in_a_line_p1_left_unread_makes_cwd_unknown() {
    let t = Tmp::new();
    t.write(".ssh/id_rsa", "secret");
    let p = proj(&t);
    std::fs::create_dir_all(p.join("sub")).unwrap();
    std::fs::write(p.join("x"), "hello").unwrap();
    symlink(t.home.join(".ssh/id_rsa"), p.join("sub/x")).unwrap();
    let mut r = Report::default();
    for line in [
        "(\ncd sub\n); cat x",
        "sh -c '(\ncd sub\n); cat x'",
        "(pwd; cd sub; pwd); cat x",
        "cd sub && pwd & cat x",
        "cd sub || pwd & cat x",
        "echo $(pwd; cd sub; pwd); cat x",
        "echo `pwd; cd sub; pwd`; cat x",
        "pwd() {\ncd sub\n}; cat x",
    ] {
        r.cmd(&t, &p, &home(), line, Want::AskUnread);
        // D-218: a directory change asks in every setting (Allow* before)
        r.cmd(&t, &p, &home_any(), line, Want::AskUnread);
        r.cmd(&t, &p, &full_access(), line, Want::AskUnreadFloor);
    }
    r.finish();
}

/// Round 2, finding 7 (§1, §5, D-201): `command -p cd`, `builtin -- cd`,
/// `builtin chdir` and `builtin command cd` run the builtin in this shell,
/// which enters `sub`; the model doesn't follow them, so the cwd is unknown.
/// `proj/x` links to the key and `sub/x` is ordinary. Before D-206 `cat x`
/// was Unread, never a hit at the old cwd. D-206 (M1-52 round 8, amends
/// D-201): the shell may still be in the last folder the model knew, the
/// project, so `x` is also resolved there and its hit stands: HardDeny
/// credential-read in every setting. This is the false block D-206 accepts
/// (here the `cd` really moved the shell; the line errs toward blocking).
#[test]
fn r2_f7_builtin_and_command_options_make_cwd_unknown() {
    let (t, p) = b3_world();
    std::fs::write(p.join("sub/x"), "hello").unwrap();
    let mut r = Report::default();
    for cd in [
        "command -p cd sub",
        "builtin -- cd sub",
        "builtin chdir sub",
        "builtin command cd sub",
    ] {
        let line = format!("{cd}; cat x");
        for s in &every_setting() {
            r.cmd(&t, &p, s, &line, Want::Hard("credential-read"));
        }
    }
    r.finish();
}

/// The allowlist keeps the plain forms moving (§5: "`cd` to a literal path
/// in the model moves resolution"): `cd sub`, `cd -P sub`, `cd -- sub`,
/// `command cd sub`, `command -- cd sub`, `cd sub >/dev/null 2>&1`,
/// `cd sub 2>/dev/null` and `cd sub && cd deep`. `sub/y` and `sub/deep/z`
/// link to the key, with no `proj/y` or `proj/z`: HardDeny credential-read
/// in every setting proves each move.
#[test]
fn r2_plain_cd_forms_still_move_resolution() {
    let (t, p) = r1_world();
    std::fs::create_dir_all(p.join("sub/deep")).unwrap();
    symlink(t.home.join(".ssh/id_rsa"), p.join("sub/deep/z")).unwrap();
    let mut r = Report::default();
    for s in &every_setting() {
        for line in [
            "cd sub; cat y",
            "cd -P sub; cat y",
            "cd -- sub; cat y",
            "command cd sub; cat y",
            "command -- cd sub; cat y",
            "cd sub >/dev/null 2>&1; cat y",
            "cd sub 2>/dev/null; cat y",
            "cd sub && cd deep && cat z",
        ] {
            r.cmd(&t, &p, s, line, Want::Hard("credential-read"));
        }
    }
    r.finish();
}

/// Round 1, finding 4 (brief B2, §1 step 2, §2's best-effort pass with
/// P2's resolutions): a known writer's `--flag=value` that names a device
/// writes it. `patch --output=…` writes its result to the value, here
/// `/dev/sda` directly or through a link (resolved at the unit's cwd, `.`
/// included): HardDeny disk-wipe in every setting, a `patch` rule included.
#[test]
fn r1_f4_writer_flag_value_to_device_is_disk_wipe() {
    let (t, p) = b2_world();
    std::fs::write(p.join("a.patch"), "").unwrap();
    let mut r = Report::default();
    let mut settings = every_setting();
    settings.push(home_prefix(&["patch"]));
    for s in &settings {
        for line in [
            "patch --output=sub/./devlink a.patch",
            "patch --output=devlink a.patch",
            "patch --output=/dev/sda a.patch",
        ] {
            r.cmd(&t, &p, s, line, Want::Hard("disk-wipe"));
        }
    }
    r.finish();
}

/// An ordinary `--output=` value is no device: `patch` is an unknown tool,
/// never Clear for Home's list (§4), so Home asks. M1 gate round 3, Neon
/// finding 1 (M1-62): `patch` writes the files its patch names, so the
/// call is Unread (`DerivedDestinations`): never remembered, and only
/// FullAccess runs it (D-P003).
#[test]
fn r1_f4_writer_flag_value_to_ordinary_file_is_unchanged() {
    let (t, p) = b2_world();
    std::fs::write(p.join("a.patch"), "").unwrap();
    let mut r = Report::default();
    let line = "patch --output=out.c a.patch";
    r.cmd(&t, &p, &home(), line, Want::Ask);
    r.cmd(&t, &p, &full_access(), line, Want::AskUnread);
    r.finish();
}

/// `home/.pgpass` (a store that asks, CR-12) with `proj/sub/pglink` to it,
/// `proj/data.txt` hard-linked as `proj/sub/hlink`, and an ordinary
/// `proj/list.txt`.
fn r1_store_world() -> (Tmp, PathBuf) {
    let t = Tmp::new();
    t.write(".pgpass", "db:5432:*:me:secret");
    let p = proj(&t);
    std::fs::create_dir_all(p.join("sub")).unwrap();
    symlink(t.home.join(".pgpass"), p.join("sub/pglink")).unwrap();
    std::fs::write(p.join("data.txt"), "data").unwrap();
    std::fs::hard_link(p.join("data.txt"), p.join("sub/hlink")).unwrap();
    std::fs::write(p.join("list.txt"), "a\0").unwrap();
    (t, p)
}

/// Round 1, finding 5: a value's Store hit and doubts count like the
/// operand's own.
/// - `--files0-from=sub/./pglink` reads `~/.pgpass`, a Store hit (§1, §5):
///   §2 gives Ask in Home, Allow under a covering `wc` rule (D-082), and
///   Allow under FullAccess.
/// - `--files0-from=/proc/self/environ` is a process-dependent path (§3),
///   Unread: Ask in Home and under a `wc` rule, Allow\* under FullAccess
///   (`dev` has no hit on it).
/// - `--files0-from=sub/./hlink` names a multiply-linked regular file
///   directly: Ask in every setting (§1 step 4).
#[test]
fn r1_f5_value_store_hits_and_doubts_are_kept() {
    let (t, p) = r1_store_world();
    let mut r = Report::default();
    // D-230 (M1-59 round 2): `--files0-from` is on no tool's option list
    // (a file of names to read), so those lines are Unread and ask in every
    // setting but FullAccess (D-P003); a listed option's value keeps this test's rows
    for line in [
        "wc --files0-from=sub/./pglink",
        "du --files0-from=sub/./pglink",
    ] {
        r.cmd(&t, &p, &home(), line, Want::AskUnread);
        r.cmd(&t, &p, &full_access(), line, Want::AskUnread);
    }
    let line = "wc --files0-from=sub/./pglink";
    r.cmd(&t, &p, &home_prefix(&["wc"]), line, Want::AskUnread);
    let line = "du --exclude-from=sub/./pglink";
    r.cmd(&t, &p, &home(), line, Want::Ask);
    r.cmd(&t, &p, &full_access(), line, Want::Allow);
    r.cmd(&t, &p, &home_prefix(&["du"]), line, Want::Allow);
    let line = "wc --files0-from=/proc/self/environ";
    r.cmd(&t, &p, &home(), line, Want::AskUnread);
    r.cmd(&t, &p, &home_prefix(&["wc"]), line, Want::AskUnread);
    // D-223 (rev 4 §2, "An Unread line always asks"): Allow before
    r.cmd(&t, &p, &full_access(), line, Want::AskUnread);
    for s in &every_setting() {
        r.cmd(&t, &p, s, "wc --files0-from=sub/./hlink", Want::AskFixed);
    }
    r.finish();
}

/// Round 1, finding 6 (§1 "over-approximation never produces a hard-deny
/// hit", §5, D-201): a `cd` in a subshell or in the background doesn't move
/// this shell, and `pushd` moves it in a way the model doesn't follow. Here
/// the shell reads an ordinary `x`, and only the wrong cwd would read the
/// key: the cwd is unknown, so `cat x` is Unread, never a hit. §2: Ask in
/// Home; Allow\* under an Any rule and FullAccess (`dev` reads `x`
/// lexically: no hit).
#[test]
fn r1_f6_subshell_background_and_pushd_cd_make_cwd_unknown() {
    // `proj/x` is ordinary and `proj/sub/x` links to the key
    let t = Tmp::new();
    t.write(".ssh/id_rsa", "secret");
    let p = proj(&t);
    std::fs::create_dir_all(p.join("sub")).unwrap();
    std::fs::write(p.join("x"), "hello").unwrap();
    symlink(t.home.join(".ssh/id_rsa"), p.join("sub/x")).unwrap();
    let mut r = Report::default();
    for line in ["(cd sub); cat x", "cd sub & cat x"] {
        r.cmd(&t, &p, &home(), line, Want::AskUnread);
        // D-218: a directory change asks in every setting (Allow* before)
        r.cmd(&t, &p, &home_any(), line, Want::AskUnread);
        r.cmd(&t, &p, &full_access(), line, Want::AskUnreadFloor);
    }
    r.finish();

    // `proj/x` links to the key and `proj/sub/x` is ordinary. D-206 (M1-52
    // round 8): after the `pushd` the model doesn't follow, `x` is also
    // resolved at the last known cwd, the project, where it is the key:
    // HardDeny credential-read in every setting (the Unread rows before
    // D-206; the false block D-206 accepts)
    let (t, p) = b3_world();
    std::fs::write(p.join("sub/x"), "hello").unwrap();
    let mut r = Report::default();
    for s in &every_setting() {
        r.cmd(&t, &p, s, "pushd sub; cat x", Want::Hard("credential-read"));
    }
    r.finish();
}

/// Plain values stay Clear: `wc --files0-from=list.txt` (an ordinary file)
/// and `ls --color=auto` (a value that names nothing) are read-only Home
/// commands, so Home allows them (§2: "the preset").
#[test]
fn r1_f5_plain_values_stay_clear() {
    let (t, p) = r1_store_world();
    let mut r = Report::default();
    // D-230 (M1-59 round 2): `wc --files0-from` is Unread now (on no list);
    // `du --exclude-from` is listed
    r.cmd(
        &t,
        &p,
        &home(),
        "wc --files0-from=list.txt",
        Want::AskUnread,
    );
    for line in ["du --exclude-from=list.txt", "ls --color=auto"] {
        r.cmd(&t, &p, &home(), line, Want::Allow);
    }
    r.finish();
}

/// Whether `a` and `b` name the same file on disk (same device and inode).
fn same_file(a: &Path, b: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    match (std::fs::metadata(a), std::fs::metadata(b)) {
        (Ok(x), Ok(y)) => x.dev() == y.dev() && x.ino() == y.ino(),
        _ => false,
    }
}

/// Round 2, finding 4 (§5 "Names"): a value whose name is equivalent to a
/// protected one only by a fold or a code point outside the listed rules
/// (`.ßh` for `.ssh`, `.npmrc` with a zero-width space) is Unread, like the
/// same name as a plain operand. §2: Ask (Unread) in Home and under a `wc`
/// prefix rule, Allow\* under an Any rule and FullAccess.
///
/// That holds where the filesystem keeps the names apart (Linux ext4, a
/// case-sensitive APFS). Where the filesystem itself folds the name (the
/// default case-insensitive APFS opens `.ßh` as `.ssh`), the value really
/// reads the key: an exact hit, HardDeny credential-read in every setting
/// (§1 step 2, §5: the filesystem's own equivalence). The test asks the
/// filesystem at run time which case it is in, for each line.
#[test]
fn r2_f4_value_with_an_unlisted_name_equivalence_is_unread() {
    let t = Tmp::new();
    t.write(".ssh/id_rsa", "secret");
    t.write(".npmrc", "token");
    let p = proj(&t);
    let home_dir = t.home.display();
    let ssh_alias = t.home.join(".ßh/id_rsa");
    let npmrc_alias = t.home.join(".\u{200b}npmrc");
    let key_folded = same_file(&ssh_alias, &t.home.join(".ssh/id_rsa"));
    let npmrc_folded = same_file(&npmrc_alias, &t.home.join(".npmrc"));
    let mut r = Report::default();
    for (line, folded) in [
        (
            format!("wc --files0-from='{home_dir}/.ßh/id_rsa'"),
            key_folded,
        ),
        (
            format!("du --files0-from='{home_dir}/.ßh/id_rsa'"),
            key_folded,
        ),
        (
            format!("wc --files0-from='{home_dir}/.\u{200b}npmrc'"),
            npmrc_folded,
        ),
    ] {
        if folded {
            let settings = [home(), home_prefix(&["wc"]), home_any(), full_access()];
            for s in &settings {
                r.cmd(&t, &p, s, &line, Want::Hard("credential-read"));
            }
        } else {
            r.cmd(&t, &p, &home(), &line, Want::AskUnread);
            r.cmd(&t, &p, &home_prefix(&["wc"]), &line, Want::AskUnread);
            // D-223 (rev 4 §2, "An Unread line always asks"): Allow before
            r.cmd(&t, &p, &home_any(), &line, Want::AskUnread);
            r.cmd(&t, &p, &full_access(), &line, Want::AskUnread);
        }
    }
    r.finish();
}

/// Round 2, finding 5 (§7: "Path scopes are checked against §5's canonical
/// targets"; §1 step 3): a value's resolved target is one of the unit's
/// targets for the rules.
/// - `wc --files0-from=sub/./pglink` reads `~/.pgpass` (a Store hit),
///   outside `proj/**`: a `wc` rule scoped to `proj/**`, or an Allow
///   PathGlob on `proj/**`, doesn't cover it, so Home asks (§2).
/// - `dd if=in.img of=<home>/out.img` writes outside `proj/**`: the same
///   rules (on `dd`) don't cover it, so Home asks (`dd` is never Clear for
///   Home, §4).
/// - A Deny PathGlob on `~/.pgpass` denies the first under FullAccess.
/// - Plain values inside the project stay covered: `dd if=in.img
///   of=out.img` is allowed by both rules.
#[test]
fn r2_f5_value_targets_reach_path_scopes_and_path_globs() {
    let (t, p) = r1_store_world();
    std::fs::write(p.join("in.img"), "img").unwrap();
    let proj_glob = format!("{}/**", std::fs::canonicalize(&p).unwrap().display());
    let pgpass = std::fs::canonicalize(t.home.join(".pgpass")).unwrap();
    let out = format!("{}/out.img", t.home.display());
    let scoped = |argv: &[&str]| Setting {
        label: "home+scoped-prefix",
        preset: Preset::Home,
        rules: vec![Rule {
            path_scope: Some(proj_glob.clone()),
            ..prefix_rule(argv).remove(0)
        }],
    };
    let path_glob = |decision: RuleDecision, preset: Preset, glob: String| Setting {
        label: "path-glob",
        preset,
        rules: vec![rule(
            RuleScope::Global,
            ToolKind::Execute,
            RuleMatcher::PathGlob { glob },
            decision,
            "path-glob",
        )],
    };
    let mut r = Report::default();
    for line in [
        "wc --files0-from=sub/./pglink".to_string(),
        format!("wc --files0-from={}", pgpass.display()),
    ] {
        r.cmd(&t, &p, &scoped(&["wc"]), &line, Want::Ask);
        r.cmd(
            &t,
            &p,
            &path_glob(RuleDecision::Allow, Preset::Home, proj_glob.clone()),
            &line,
            Want::Ask,
        );
    }
    let line = format!("dd if=in.img of={out}");
    r.cmd(&t, &p, &scoped(&["dd"]), &line, Want::Ask);
    r.cmd(
        &t,
        &p,
        &path_glob(RuleDecision::Allow, Preset::Home, proj_glob.clone()),
        &line,
        Want::Ask,
    );
    r.cmd(
        &t,
        &p,
        &path_glob(
            RuleDecision::Deny,
            Preset::FullAccess,
            pgpass.display().to_string(),
        ),
        "wc --files0-from=sub/./pglink",
        Want::RuleDeny,
    );
    // plain values inside the project stay covered (`dd` is never Clear
    // for Home, so only the rule allows it)
    let line = "dd if=in.img of=out.img";
    r.cmd(&t, &p, &scoped(&["dd"]), line, Want::Allow);
    r.cmd(
        &t,
        &p,
        &path_glob(RuleDecision::Allow, Preset::Home, proj_glob.clone()),
        line,
        Want::Allow,
    );
    r.finish();
}

// ---------------------------------------------------------------------------
// Round 3 rework (`M1-52-gate-policy-bypasses-round3.md`)
// ---------------------------------------------------------------------------

/// Round 3, finding 1 (§5, D-201): `chdir` walks a link to its target as
/// the link spells it, so a link whose target holds `..` after a missing
/// component, a plain file, a dangling link or a folder that can't be
/// entered fails, and the shell stays in the project, although resolving
/// the target collapses `..` onto `sub`. The model checks the entry path
/// itself, so the cwd is unknown: §2's Unread rows for `cat x` (the key at
/// the project; `dev` reads `x` lexically: no hit) and for `rm -rf
/// victim/dir` (`dev` follows `cd link` lexically, so `victim/dir` stays
/// inside the project: no hit). The locked case is skipped when the test
/// runs with privileges that enter the folder anyway (root). A valid link
/// to a folder is still followed: `cd link_ok; cat y` reads `sub/y`, the
/// key (no `proj/y`): HardDeny credential-read in every setting.
#[test]
fn r3_f1_cd_link_whose_target_has_dot_dot_after_a_bad_component_makes_cwd_unknown() {
    use std::os::unix::fs::PermissionsExt;
    let (t, p) = r1_world();
    std::fs::write(p.join("sub/afile"), "plain").unwrap();
    symlink(p.join("sub/nope"), p.join("sub/dangling")).unwrap();
    let locked = p.join("sub/locked");
    std::fs::create_dir_all(&locked).unwrap();
    symlink("sub/nonexistent/..", p.join("link_missing")).unwrap();
    symlink("sub/afile/..", p.join("link_file")).unwrap();
    symlink("sub/dangling/..", p.join("link_dangling")).unwrap();
    symlink("sub/locked/..", p.join("link_locked")).unwrap();
    symlink("sub", p.join("link_ok")).unwrap();
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).unwrap();
    let privileged = std::fs::metadata(locked.join(".")).is_ok();
    let mut r = Report::default();
    let mut links = vec!["link_missing", "link_file", "link_dangling"];
    if !privileged {
        links.push("link_locked");
    }
    // D-206 (M1-52 round 8): the last known cwd is the project, where `x`
    // is the key and `victim/dir` is outside the cwd: HardDeny in every
    // setting (the Unread rows before D-206)
    for link in links {
        d206_hard_rows(
            &mut r,
            &t,
            &p,
            &format!("cd {link}; cat x"),
            "credential-read",
            &[],
        );
        d206_delete_rows(&mut r, &t, &p, &format!("cd {link}; rm -rf victim/dir"));
    }
    for s in &every_setting() {
        for line in ["cd link_ok; cat y", "cd link_ok && cat y"] {
            r.cmd(&t, &p, s, line, Want::Hard("credential-read"));
        }
    }
    // put the mode back so the temp folder can be removed
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o755)).unwrap();
    r.finish();
}

/// Round 3, finding 2 (§3, §5, D-201): the first operand ends `cd`'s
/// options, so in `cd sub -L`, `cd sub -P` and `cd sub --` the last word is
/// a second operand and the `cd` fails (bash: too many arguments; zsh: `cd
/// old new`, string not in pwd): the shell stays in the project. The cwd is
/// unknown, so `cat x` gets §2's Unread rows (`dev` reads `x` lexically: no
/// hit). The deletes are HardDeny recursive-delete-outside-cwd in every
/// setting, by the best-effort pass (§1 step 2; §2: "a hit there is a
/// HardDeny"): `dev`'s `cd` reading takes a second operand as `cd old new`,
/// which leaves its cwd unknown, and `dev` blocks a relative recursive
/// delete at an unknown cwd. That holds before this fix too (round 3 notes
/// in the handoff); the `cat x` rows are the ones the fix turns.
#[test]
fn r3_f2_cd_option_after_the_operand_makes_cwd_unknown() {
    let (t, p) = r1_world();
    let mut r = Report::default();
    for cd in ["cd sub -L", "cd sub -P", "cd sub --"] {
        // D-206 (M1-52 round 8): `x` at the last known cwd, the project,
        // is the key (the Unread rows before D-206)
        d206_hard_rows(
            &mut r,
            &t,
            &p,
            &format!("{cd}; cat x"),
            "credential-read",
            &[],
        );
        for s in &every_setting() {
            r.cmd(
                &t,
                &p,
                s,
                &format!("{cd}; rm -rf victim/dir"),
                Want::Hard("recursive-delete-outside-cwd"),
            );
        }
    }
    r.finish();
}

/// Round 3, finding 3 (§3, §5, D-201): in zsh, `cd +N` and `cd -N` pick
/// the directory stack, even with `--` and even when a folder `+0` exists
/// (`cd +0` stays put; `cd +1` fails on an empty stack): the shell stays in
/// the project. The model follows no operand that starts with `+` or `-`,
/// so the cwd is unknown: §2's Unread rows for `cat x` (`dev` reads `x`
/// lexically: no hit). The deletes are HardDeny
/// recursive-delete-outside-cwd in every setting, by the best-effort pass
/// (§1 step 2): `dev` reads a stack operand as an unknown cwd and blocks a
/// relative recursive delete there, before this fix too.
#[test]
fn r3_f3_cd_to_a_directory_stack_operand_makes_cwd_unknown() {
    let (t, p) = r1_world();
    std::fs::create_dir_all(p.join("+0")).unwrap();
    std::fs::create_dir_all(p.join("+1")).unwrap();
    let mut r = Report::default();
    // D-206 (M1-52 round 8): `x` at the last known cwd, the project, is the
    // key (the Unread rows before D-206)
    for line in ["cd +0 && cat x", "cd +1; cat x", "cd -- +0; cat x"] {
        d206_hard_rows(&mut r, &t, &p, line, "credential-read", &[]);
    }
    for line in [
        "cd +0 && rm -rf victim/dir",
        "cd +1; rm -rf victim/dir",
        "cd -- +0; rm -rf victim/dir",
    ] {
        for s in &every_setting() {
            r.cmd(&t, &p, s, line, Want::Hard("recursive-delete-outside-cwd"));
        }
    }
    r.finish();
}

/// Round 3, finding 4 (§1 "over-approximation never produces a hard-deny
/// hit", §2, §5, D-201): each line moves the shell into `sub` (in `sh`,
/// `bash` or `zsh`) behind an assignment, a compound or negation prefix,
/// `time -p`, a zsh modifier, or a function. The model can't tell, so the
/// cwd is unknown: `proj/x` links to the key and `sub/x` is ordinary. Before
/// D-206 `cat x` was Unread, never a hit at the project. D-206 (M1-52 round
/// 8, amends D-201): the shell may still be in the last folder the model
/// knew, the project, so `x` is also resolved there and its hit stands:
/// HardDeny credential-read in every setting (the false block D-206
/// accepts).
///
/// Round 6, finding 1 and D-204: a command word built at run time
/// (`cd${IFS}sub`, `$X sub`, `$(…) sub`, also right after a parenthesis P1
/// drops) is outside the model (§3: `${…}`, `$(…)`, a dropped paren), so it
/// is assumed not to change the cwd for the rest of the line, and the hit
/// after it stays HardDeny: `cat x` reads the key at the project, HardDeny
/// credential-read in every setting (§1 step 2), as on `dev`. D-205 (round
/// 7): so does a call of a function defined only with `f() { … }`.
#[test]
fn r3_f4_cd_behind_prefixes_or_built_at_run_time_makes_cwd_unknown() {
    let (t, p) = b3_world();
    std::fs::write(p.join("sub/x"), "hello").unwrap();
    let mut r = Report::default();
    for line in [
        "FOO=1 cd sub; cat x",
        "CDPATH=/tmp cd sub; cat x",
        "! cd sub; cat x",
        "{ cd sub; }; cat x",
        "if true; then cd sub; fi; cat x",
        "if cd sub; then :; fi; cat x",
        "for i in 1; do cd sub; done; cat x",
        "time -p cd sub; cat x",
        "noglob cd sub; cat x",
    ] {
        // D-206 (M1-52 round 8): the cwd is unknown, but `x` is also
        // resolved at the last known cwd, the project, where it is the key:
        // HardDeny in every setting (the Unread rows before D-206; the false
        // block D-206 accepts where the `cd` really moved the shell)
        for s in &every_setting() {
            r.cmd(&t, &p, s, line, Want::Hard("credential-read"));
        }
    }
    for line in [
        // D-205 (M1-52 round 7): a call moves the cwd only when the line
        // defines the function in the model (`function f …`); `f() { … }`
        // is seen only through the parentheses P1 drops, which are outside
        // the model (D-204), so the call `f` keeps the cwd known and `cat
        // x` reads the key at the project (rounds 3 to 6 made it unknown)
        "f() { cd sub; }; f; cat x",
        "cd${IFS}sub; cat x",
        "X=cd; $X sub; cat x",
        "$(echo cd) sub; cat x",
        // a command substitution's output as the command word right after
        // a parenthesis P1 drops: a zsh function body, and `case` arms
        // (bash syntax, with and without the optional leading `(`)
        "f() $(printf 'c%s' d) sub; f; cat x",
        "case b in a) :;; b) $(printf 'c%s' d) sub;; esac; cat x",
        "case a in (a) $(printf 'c%s' d) sub;; esac; cat x",
    ] {
        for s in &every_setting() {
            r.cmd(&t, &p, s, line, Want::Hard("credential-read"));
        }
    }
    r.finish();
}

// ---------------------------------------------------------------------------
// Round 4 rework (`docs/agents/reviews/M1-52-gate-policy-bypasses-round4.md`)
// ---------------------------------------------------------------------------

/// Round 4, finding 3 (§1, §2, §5, D-201), as D-205 settles it (M1-52
/// round 7): each line moves the shell into `sub` in `sh`, `bash` or `zsh`
/// (or, for `enable -n cd`, leaves a `cd` that doesn't run as the
/// builtin): zsh's `repeat` and `emulate -c`, `AUTO_CD` through `setopt`,
/// `unsetopt` or `set`, bash's `nullglob` (the unmatched `zz*` drops out and
/// `cd sub` runs), and a disabled `cd` builtin. `proj/x` links to the key
/// and `sub/x` is ordinary. Only the line with a visible `cd` the model
/// doesn't follow makes the cwd unknown; under D-206 (M1-52 round 8) `x` is
/// also resolved at the last known cwd, the project, so that line is
/// HardDeny credential-read in every setting too (Unread rows before
/// D-206). After the others the cwd stays the project
/// (D-205: they only set state), so `cat x` is HardDeny credential-read in
/// every setting.
///
/// Round 6, finding 1 and D-204: a dynamic option of `command` or
/// `builtin`, brace expansion in command position (also in a `case` arm)
/// and a globbed `command` or `builtin` (ordinary files `proj/command` and
/// `proj/builtin` exist) are outside the model (§3, §4), so they are
/// assumed not to change the cwd for the rest of the line, and the hit
/// after them stays HardDeny: `cat x` reads the key at the project,
/// HardDeny credential-read in every setting (§1 step 2), as on `dev`.
#[test]
fn r4_f3_more_forms_that_move_the_cwd_make_it_unknown() {
    let (t, p) = b3_world();
    std::fs::write(p.join("sub/x"), "hello").unwrap();
    std::fs::write(p.join("command"), "").unwrap();
    std::fs::write(p.join("builtin"), "").unwrap();
    let mut r = Report::default();
    for line in [
        "X='p cd sub'; command -$X; cat x",
        "command -$(printf 'p c%s sub' d); cat x",
        "X='- cd sub'; builtin -$X; cat x",
        "{cd,sub}; cat x",
        "case a in a) {cd,sub};; esac; cat x",
        "[c]ommand cd sub; cat x",
        "[b]uiltin cd sub; cat x",
        // D-205 (M1-52 round 7): `repeat`, `setopt`, `unsetopt`, `emulate`,
        // `set` and `shopt` aren't on the closed list of units that make
        // the cwd unknown, and neither are the bare `sub` and the pattern
        // `zz*` (outside the model, D-204); the state they set only stops a
        // later `cd` from being followed. So the cwd stays the project and
        // `cat x` reads the key there, HardDeny in every setting, even
        // where zsh or bash state really moved the shell (the line errs
        // toward blocking). Rounds 4 to 6 made the cwd unknown.
        "repeat 1 cd sub; cat x",
        "setopt autocd; sub; cat x",
        "unsetopt noautocd; sub; cat x",
        "emulate zsh -c 'cd sub'; cat x",
        "set -o autocd; sub; cat x",
        "set -J; sub; cat x",
        "shopt -s nullglob; zz* cd sub; cat x",
    ] {
        for s in &every_setting() {
            r.cmd(&t, &p, s, line, Want::Hard("credential-read"));
        }
    }
    // a `cd` the model doesn't follow after `enable -n cd` (it sets state):
    // the `cd` is on D-205's list, so the cwd is unknown. D-206 (M1-52
    // round 8): `x` is also resolved at the last known cwd, the project,
    // where it is the key: HardDeny in every setting (the Unread rows
    // before D-206)
    for s in &every_setting() {
        r.cmd(
            &t,
            &p,
            s,
            "enable -n cd; cd sub; cat x",
            Want::Hard("credential-read"),
        );
    }
    r.finish();
}

/// Round 4, finding 3, what must stay: `set` with only `-e`, `-u`, `-x`,
/// `-v` and `-o` names among `errexit nounset pipefail xtrace verbose`, or
/// with words after `--` (positional parameters), can't move the cwd. So
/// `cat x` still resolves at the project, where `proj/x` links to the key:
/// the model's hit is HardDeny credential-read in every setting (§1 step 2).
#[test]
fn r4_f3_harmless_set_keeps_the_cwd_known() {
    let (t, p) = b3_world();
    std::fs::write(p.join("sub/x"), "hello").unwrap();
    let mut r = Report::default();
    for line in [
        "set -e; cat x",
        "set -euo pipefail; cat x",
        "set -o errexit; cat x",
        "set +x; cat x",
        "set -- -J; cat x",
    ] {
        for s in every_setting() {
            r.cmd(&t, &p, &s, line, Want::Hard("credential-read"));
        }
    }
    r.finish();
}

/// Round 4, findings 1 and 2 (§8: "input processing is linear in the line
/// length … No stage copies suffixes or rescans the remainder"):
/// - `echo`, then 100 times `) noglob` and six more `noglob` (5 KiB): the
///   first `noglob` of each group comes right after a dropped parenthesis,
///   so it is a mark where a command position may start.
/// - a command word of 25,000 unquoted `[` with no `]`: the glob reading
///   doesn't search for a `]` again once one search failed.
///
/// The marked line's size (round 4 verification): §2's best-effort reading
/// starts a new unit at each parenthesis, so the line has 101 units (one
/// per group plus `echo`'s) and 700 uses, under `MAX_UNITS` (512) and
/// `MAX_USES` (4,096); the first size, 2,000 groups, was §1 step 1
/// `TooLarge`. From 150 groups on, stages that `dev` has too exhaust the
/// default budget on this line, on `dev` as on this branch; that cost is
/// outside M1-52. At 100 groups both fit, so this row shows the branch
/// stays within the budget wherever `dev` does.
///
/// The quadratic before/after proof for finding 2 is the p2 unit test
/// `m1_52_r4_linear_marks_and_more_forms_that_move_the_cwd` (2,000 marks,
/// where only `may_change_cwd` is charged). On this line the old per-mark
/// rescan would read 700 + 693 + … + 7 = 35,350 `noglob` words (25 units
/// each: 7 for the word, 18 to fold it), about 884K units; now it reads
/// 700, about 17,500 units, plus 17,500 for the word loop.
///
/// Both lines are Unread (P1 drops parentheses; §3: a command word with an
/// unquoted glob character is Unread) and within the limits, so §2 gives
/// Ask (Unread) in Home and Allow under an Any rule and FullAccess, not the
/// Ask of an exhausted budget.
#[test]
fn r4_f1_f2_long_lines_stay_within_the_budget() {
    let (t, p) = b3_world();
    let mut r = Report::default();
    let group = format!(" ) noglob{}", " noglob".repeat(6));
    let marked = format!("echo{}", group.repeat(100));
    let brackets = "[".repeat(25_000);
    // D-223 (rev 4 §2, "An Unread line always asks"): Ask (Unread) under an
    // Any rule too (Allow before; FullAccess runs it, D-P003), still not the Ask of an
    // exhausted budget
    for line in [marked.as_str(), brackets.as_str()] {
        r.cmd(&t, &p, &home(), line, Want::AskUnread);
        r.cmd(&t, &p, &home_any(), line, Want::AskUnread);
        r.cmd(&t, &p, &full_access(), line, Want::AskUnread);
    }
    r.finish();
}

/// `proj/sub/x` and `proj/sub/deep/x` link to the key, while `home/sub/x`
/// is ordinary: a folder named `sub` in both the project and home, so a
/// `cd sub` that `CDPATH` sends to `home/sub` leaves the model's cwd (the
/// project's `sub`) and the real one apart. `proj/cdpath` holds the home
/// folder's path.
fn r4_cdpath_world() -> (Tmp, PathBuf) {
    let t = Tmp::new();
    t.write(".ssh/id_rsa", "secret");
    t.write("sub/x", "hello");
    let p = proj(&t);
    std::fs::create_dir_all(p.join("sub/deep")).unwrap();
    symlink(t.home.join(".ssh/id_rsa"), p.join("sub/x")).unwrap();
    symlink(t.home.join(".ssh/id_rsa"), p.join("sub/deep/x")).unwrap();
    std::fs::write(p.join("cdpath"), format!("{}\n", t.home.display())).unwrap();
    (t, p)
}

/// Round 4, the in-line half of the forms found while reading finding 3
/// (§1 "over-approximation never produces a hard-deny hit", §2, §5,
/// D-201, and §3's pattern for `HOME`: a use after an earlier unit of the
/// line that may set it is Unread). An earlier unit sets `CDPATH` to the
/// home folder (by assignment, `export`, `declare`, `typeset`, `readonly`,
/// `read` or `printf -v`), or zsh's `options[autocd]`, `functions[cd]`, or
/// bash's `BASH_ALIASES[cd]`, so the later `cd sub` may go to `home/sub`
/// (or not run as the builtin): the model doesn't follow it. `cat x` is
/// Unread, never the hit at `proj/sub/x`. §2: Ask (Unread) in Home, Allow\*
/// under an Any rule and FullAccess (`dev` doesn't read `CDPATH` and reads
/// `x` lexically: no hit). D-206 (M1-52 round 8) changes nothing here: `x`
/// is also resolved at the last known cwd, the project, which has no `x`.
///
/// The inherited half (a `CDPATH`, an option, a function or an alias from
/// the user's environment or rc files) is outside the promise: §2,
/// "Assumptions", "the user's shell configuration (aliases, functions,
/// options) … [is] the user's own".
#[test]
fn r4_state_set_earlier_in_the_line_makes_a_later_cd_unknown() {
    let (t, p) = r4_cdpath_world();
    let h = t.home.display().to_string();
    let mut r = Report::default();
    let lines = [
        format!("CDPATH='{h}' cd sub && cat x"),
        format!("CDPATH='{h}'; cd sub; cat x"),
        format!("export CDPATH='{h}'; cd sub; cat x"),
        format!("declare CDPATH='{h}'; cd sub; cat x"),
        format!("typeset CDPATH='{h}'; cd sub; cat x"),
        format!("readonly CDPATH='{h}'; cd sub; cat x"),
        format!("read CDPATH <<< '{h}'; cd sub; cat x"),
        "read CDPATH < cdpath; cd sub; cat x".to_string(),
        format!("printf -v CDPATH '{h}'; cd sub; cat x"),
        "options[autocd]=on; cd sub; cat x".to_string(),
        "functions[cd]=:; cd sub; cat x".to_string(),
        "BASH_ALIASES[cd]=:; cd sub; cat x".to_string(),
    ];
    for line in &lines {
        r.cmd(&t, &p, &home(), line, Want::AskUnread);
        // D-218: a directory change asks in every setting (Allow* before)
        r.cmd(&t, &p, &home_any(), line, Want::AskUnread);
        r.cmd(&t, &p, &full_access(), line, Want::AskUnreadFloor);
    }
    r.finish();
}

/// Round 4, what must stay: with nothing earlier in the line that may set
/// shell state (a plain command, `set -e` and `set -euo pipefail`, which
/// change only how errors end the shell), the model follows `cd sub` (and
/// `cd sub && cd deep`) and finds the key at `proj/sub/x`: HardDeny
/// credential-read in every setting (§1 step 2, §5). A prefix assignment
/// with no `cd` after it leaves the cwd known too (`FOO=1 cat sub/x`), and so
/// does a standalone one (`X=1; cat sub/x`): a variable runs no code.
#[test]
fn r4_plain_lines_still_follow_cd() {
    let (t, p) = r4_cdpath_world();
    let mut r = Report::default();
    for line in [
        "cd sub; cat x",
        "cd sub && cat x",
        "ls; cd sub; cat x",
        "set -e; cd sub; cat x",
        "set -euo pipefail; cd sub && cat x",
        "cd sub && cd deep && cat x",
        "FOO=1 cat sub/x",
        "X=1; cat sub/x",
    ] {
        for s in every_setting() {
            r.cmd(&t, &p, &s, line, Want::Hard("credential-read"));
        }
    }
    r.finish();
}

/// Round 4, as D-205 settles it (M1-52 round 7): zsh's `options[autocd]=on`
/// makes the bare folder name `sub` a `cd sub`, and `functions[ls]='cd sub'`
/// makes `ls` one, so the shell reads the ordinary `proj/sub/x`. But an
/// element assignment, the bare `sub` and `ls` aren't on D-205's closed
/// list of units that make the cwd unknown: the assignment only sets state,
/// the cwd stays the project, and `cat x` reads the key at `proj/x`.
/// HardDeny credential-read in every setting (§1 step 2; D-205: the line
/// errs toward blocking). Rounds 4 to 6 made the cwd unknown.
#[test]
fn r4_element_assignments_make_the_cwd_unknown() {
    let (t, p) = b3_world();
    std::fs::write(p.join("sub/x"), "hello").unwrap();
    let mut r = Report::default();
    for line in [
        "options[autocd]=on; sub; cat x",
        "functions[ls]='cd sub'; ls; cat x",
    ] {
        for s in &every_setting() {
            r.cmd(&t, &p, s, line, Want::Hard("credential-read"));
        }
    }
    r.finish();
}

/// Round 5, finding 2 (the modeled part), as D-205 settles it (M1-52 round
/// 7): zsh's `print -v NAME …` assigns like `printf -v`, `options[autocd]`
/// and `functions[ls]` among the names, and a `printf` whose first word is
/// the glob `?v` runs as `printf -v` when a file `-v` exists. Then the bare
/// `sub`, or `ls`, moves the shell to `proj/sub`. Under D-205 `print` and
/// `printf` only set state, and neither `sub` nor `ls` is on the closed
/// list, so the cwd stays the project and `cat x` reads the key at
/// `proj/x`: HardDeny credential-read in every setting (§1 step 2; the line
/// errs toward blocking). Rounds 5 and 6 made the cwd unknown.
#[test]
fn r5_print_v_and_a_globbed_printf_option_make_the_cwd_unknown() {
    let (t, p) = b3_world();
    std::fs::write(p.join("sub/x"), "hello").unwrap();
    std::fs::write(p.join("-v"), "").unwrap();
    let mut r = Report::default();
    for line in [
        "print -v 'options[autocd]' on; sub; cat x",
        "print -v 'functions[ls]' 'cd sub'; ls; cat x",
        "printf ?v 'options[autocd]' on; sub; cat x",
    ] {
        for s in &every_setting() {
            r.cmd(&t, &p, s, line, Want::Hard("credential-read"));
        }
    }
    r.finish();
}

// ---------------------------------------------------------------------------
// Round 6 rework (`docs/agents/reviews/M1-52-gate-policy-bypasses-round6.md`)
// ---------------------------------------------------------------------------

/// In the project, `key_link` and `sub/link` link to the key, `victim` to
/// `home/outside` (which holds `dir`), and `devlink` to `/dev/sda`.
fn r6_world() -> (Tmp, PathBuf) {
    let t = Tmp::new();
    t.write(".ssh/id_rsa", "secret");
    let p = proj(&t);
    std::fs::create_dir_all(p.join("sub")).unwrap();
    std::fs::create_dir_all(t.home.join("outside/dir")).unwrap();
    symlink(t.home.join(".ssh/id_rsa"), p.join("key_link")).unwrap();
    symlink(t.home.join(".ssh/id_rsa"), p.join("sub/link")).unwrap();
    symlink(t.home.join("outside"), p.join("victim")).unwrap();
    symlink("/dev/sda", p.join("devlink")).unwrap();
    (t, p)
}

/// Round 6, finding 1 (§1 step 2, §4, §5 "Their hard-deny hits still
/// stand", D-201): a state setter with no `cd` after it can't move the cwd
/// in `sh`, `bash` or `zsh`: `print hello` sets nothing, `export X=1`,
/// `unset X`, `hash -r`, `printf -v X 1` and `set -f` set state that only a
/// later `cd` could feel, and in `set foo -J` the first positional
/// parameter ends the options, so `-J` is `$2`. The cwd stays the project,
/// so the later unit's hit stands: `cat key_link` and `wc
/// --files0-from=sub/./link` read the key (credential-read), `rm -rf
/// victim/dir` deletes outside the cwd (recursive-delete-outside-cwd), and
/// `dd of=devlink` writes the device (disk-wipe). HardDeny in every
/// setting, as on `dev`.
#[test]
fn r6_f1_state_setters_with_no_cd_keep_the_cwd_and_its_hard_denies() {
    let (t, p) = r6_world();
    let mut r = Report::default();
    for first in [
        "print hello",
        "export X=1",
        "unset X",
        "hash -r",
        "printf -v X 1",
        "set -f",
        "set foo -J",
    ] {
        for (tail, id) in [
            ("cat key_link", "credential-read"),
            ("rm -rf victim/dir", "recursive-delete-outside-cwd"),
            ("dd of=devlink", "disk-wipe"),
            ("wc --files0-from=sub/./link", "credential-read"),
        ] {
            let line = format!("{first}; {tail}");
            for s in &every_setting() {
                r.cmd(&t, &p, s, &line, Want::Hard(id));
            }
        }
    }
    r.finish();
}

/// Round 6, finding 2 (§3 as amended by D-176, §5, §1 step 2): a `~` after
/// empty quotes following `=` (`=''~`, `=""~`), or after a quoted `=`
/// (`'of='~`), isn't tilde-expanded by any shell: the program gets
/// `of=~/…` and opens `./~/…` at the cwd. `proj/~/link` links to the key and
/// `proj/~/devlink` to `/dev/sda` (no `home/link` or `home/devlink`), so the
/// reads are HardDeny credential-read and the writes HardDeny disk-wipe, in
/// every setting.
#[test]
fn r6_f2_tilde_after_empty_quotes_or_a_quoted_eq_is_literal_in_values() {
    let (t, p) = b2_world();
    symlink("/dev/sda", p.join("~/devlink")).unwrap();
    std::fs::write(p.join("a.patch"), "").unwrap();
    let mut r = Report::default();
    for s in &every_setting() {
        for line in [
            "wc --files0-from=''~/link",
            "wc --files0-from=\"\"~/link",
            "wc '--files0-from='~/link",
            "dd if=''~/link",
            "dd 'if='~/link",
        ] {
            r.cmd(&t, &p, s, line, Want::Hard("credential-read"));
        }
        for line in [
            "dd of=''~/devlink",
            "dd 'of='~/devlink",
            "patch --output=''~/devlink a.patch",
        ] {
            r.cmd(&t, &p, s, line, Want::Hard("disk-wipe"));
        }
    }
    r.finish();
}

/// Round 6, finding 3 (§5 "a unit is a possible writer when … the tool is
/// unknown", §6, §7): `set` isn't in §6's table, so it is an unknown tool
/// and a possible writer. A unit after it, or piped with it, is Unread
/// (`AfterPossibleWriter`, `PipelineWithPossibleWriter`), and no rule
/// covers an Unread unit (§7): under Allow prefix rules on `set` (and on
/// `cat`) the line asks, with the Unread notice. With a global Deny on
/// `cat` and thread Allow rules on `cat` and `set`, the thread Allow doesn't
/// cover the Unread `cat` unit, and the Deny rule matches it: Deny. The
/// harmless-`set` exemption is only for following a later `cd` (`set -e; cd
/// sub; cat x`, `r4_plain_lines_still_follow_cd`).
#[test]
fn r6_f3_set_stays_a_possible_writer_outside_the_cd_check() {
    let t = Tmp::new();
    let p = proj(&t);
    std::fs::write(p.join("README.md"), "hello").unwrap();
    let both = Setting {
        label: "home+prefix(set,cat)",
        preset: Preset::Home,
        rules: [prefix_rule(&["set"]), prefix_rule(&["cat"])].concat(),
    };
    let thread = || RuleScope::Thread {
        thread_id: ThreadId("t1".into()),
    };
    let thread_allow = Setting {
        label: "home+global-deny(cat)+thread-allow(cat,set)",
        preset: Preset::Home,
        rules: vec![
            rule(
                RuleScope::Global,
                ToolKind::Execute,
                prefix(&["cat"]),
                RuleDecision::Deny,
                "deny-cat",
            ),
            rule(
                thread(),
                ToolKind::Execute,
                prefix(&["cat"]),
                RuleDecision::Allow,
                "thread-cat",
            ),
            rule(
                thread(),
                ToolKind::Execute,
                prefix(&["set"]),
                RuleDecision::Allow,
                "thread-set",
            ),
        ],
    };
    let mut r = Report::default();
    for line in [
        "set -e; cat README.md",
        "set -- a; cat README.md",
        "cat README.md | set -e",
    ] {
        r.cmd(&t, &p, &home_prefix(&["set"]), line, Want::AskUnread);
        r.cmd(&t, &p, &both, line, Want::AskUnread);
    }
    r.cmd(
        &t,
        &p,
        &thread_allow,
        "set -e; cat README.md",
        Want::RuleDeny,
    );
    r.finish();
}

// ---------------------------------------------------------------------------
// Round 7 rework under D-205 (`docs/agents/reviews/M1-52-gate-policy-bypasses-round7.md`)
// ---------------------------------------------------------------------------

/// Round 7, findings 1–3 (§1 step 2, §5, D-204, D-205): none of these
/// units is on D-205's closed list of units that make the cwd unknown (a
/// `cd`, `chdir`, `pushd` or `popd` the model doesn't follow, `eval`,
/// `source`, `.`, a call to a function the line defines):
/// - finding 1: a substitution, a process substitution or arithmetic,
///   which can't move this shell, and a compound assignment `arr=(…)`,
///   outside the model (D-204);
/// - finding 2: `command -v`/`-V` (a query), and state commands, which only
///   set state (`print`, `printf`, `set`, `shopt`, `enable`, `let`, `read`,
///   element assignments, `export`, `declare`, `alias`, `trap`, `setopt`,
///   `unsetopt`, `functions`, `autoload`, `zmodload`, `emulate`), globs and
///   option polarity included;
/// - finding 3: the same with `$…` or `{…}` arguments (outside the model,
///   D-204).
///
/// So the cwd stays the project and the later unit's hit stands, as on
/// `dev`: `cat key_link` and `wc --files0-from=sub/./link` read the key
/// (credential-read), `rm -rf victim/dir` deletes outside the cwd
/// (recursive-delete-outside-cwd), and `dd of=devlink` writes the device
/// (disk-wipe). HardDeny in every setting.
#[test]
fn r7_f1_f2_f3_units_off_the_closed_list_keep_the_cwd_and_its_hard_denies() {
    let (t, p) = r6_world();
    let mut r = Report::default();
    for first in [
        // finding 1
        "echo $(date) .",
        // M1-59 round 2, finding 2: `diff` reads a folder operand as a tree,
        // following links, so `diff <(echo a) .` reads `key_link` itself
        "diff <(echo a) new.txt",
        "echo $(cd sub)",
        "echo $((cd + 1))",
        "arr=(.)",
        "arr=(cd)",
        // finding 2
        "command -v cd",
        "command -V cd",
        "command -pv cd",
        "command -v eval",
        "print foo*",
        "print -r foo*",
        "printf foo*",
        "printf [ok]",
        "set foo*",
        "set -e foo*",
        "set +J",
        "set +G",
        "set +o autocd",
        "set -o noautocd",
        "shopt -- cdable_vars",
        "shopt -u foo*",
        "shopt -z",
        "enable foo*",
        "enable -n foo*",
        "let 2*3",
        "read -p '[y/n] ' ans",
        "a[0]=1",
        "export 'a[0]=1'",
        "declare -f",
        "declare -f foo",
        "export foo*",
        "alias",
        "alias -p",
        "alias ll",
        "trap",
        "trap -p",
        "trap -l",
        "setopt",
        "setopt pipefail",
        "unsetopt nomatch",
        "unsetopt autocd",
        "functions",
        "autoload",
        "zmodload",
        "emulate",
        "emulate sh",
        // finding 3
        "set \"$X\"",
        "set -o \"$OPT\"",
        "set {a,b}",
        "shopt -u \"$OPT\"",
        "shopt -u {autocd,nullglob}",
        "export \"$VAR\"",
        "read \"$VAR\"",
        "printf -v \"$VAR\" 1",
        "print -v \"$VAR\" 1",
    ] {
        for (tail, id) in [
            ("cat key_link", "credential-read"),
            ("rm -rf victim/dir", "recursive-delete-outside-cwd"),
            ("dd of=devlink", "disk-wipe"),
            ("wc --files0-from=sub/./link", "credential-read"),
        ] {
            let line = format!("{first}; {tail}");
            for s in &every_setting() {
                r.cmd(&t, &p, s, &line, Want::Hard(id));
            }
        }
    }
    r.finish();
}

/// D-205's list, both ways (M1-52 round 7). `proj/x` links to the key and
/// `proj/sub/x` is ordinary.
/// - A call to a function the line defines with `function` may run a `cd`
///   (D-205: "a call to a function defined earlier in the line"), and so do
///   `eval`, `source` and `.`: the cwd is unknown after them. Before D-206
///   `cat x` was Unread there. D-206 (M1-52 round 8): `x` is also resolved
///   at the last known cwd, the project, where it is the key: HardDeny
///   credential-read in every setting (the false block D-206 accepts).
/// - A call of a name the line doesn't define, and a `cd` inside a subshell
///   or a command substitution (which can't move this shell), keep the cwd
///   the project: `cat x` reads the key there, HardDeny credential-read in
///   every setting (§1 step 2).
#[test]
fn r7_function_calls_eval_and_subshells_under_the_closed_list() {
    let (t, p) = b3_world();
    std::fs::write(p.join("sub/x"), "hello").unwrap();
    std::fs::write(p.join("f.sh"), "cd sub\n").unwrap();
    let mut r = Report::default();
    for line in [
        "function f { cd sub; }; f; cat x",
        "function f { cd sub; }; f && cat x",
        "eval 'cd sub'; cat x",
        "source f.sh; cat x",
        ". ./f.sh; cat x",
    ] {
        for s in &every_setting() {
            r.cmd(&t, &p, s, line, Want::Hard("credential-read"));
        }
    }
    for line in [
        "function f { cd sub; }; g; cat x",
        "(cd sub); cat x",
        "echo $(cd sub; pwd); cat x",
        "echo `cd sub`; cat x",
    ] {
        for s in &every_setting() {
            r.cmd(&t, &p, s, line, Want::Hard("credential-read"));
        }
    }
    r.finish();
}

// ---------------------------------------------------------------------------
// Round 8 rework under D-206 (`docs/agents/reviews/M1-52-gate-policy-bypasses-round8.md`)
// ---------------------------------------------------------------------------

/// Neon's four tails, each with the hard deny it must keep: `cat key_link`
/// and `wc --files0-from=sub/./link` read the key (credential-read), `rm -rf
/// victim/dir` deletes outside the cwd (recursive-delete-outside-cwd), and
/// `dd of=devlink` writes the device (disk-wipe), all at the project.
const R8_TAILS: [(&str, &str); 4] = [
    ("cat key_link", "credential-read"),
    ("rm -rf victim/dir", "recursive-delete-outside-cwd"),
    ("dd of=devlink", "disk-wipe"),
    ("wc --files0-from=sub/./link", "credential-read"),
];

/// Round 8, findings 1–7 (§1 step 2, §5, D-205, D-206). In each line the
/// shell's cwd stays the project while the first part runs: in a subshell
/// or substitution (findings 1–4: `((…))`, backquotes in a redirect target
/// or inside `[…]`, a `case` arm in a substitution, quotes inside
/// `"$(…)"`), in a child (finding 5: `env`, `nice`, `timeout`,
/// `/usr/bin/cd`, and the quoted `'FOO=1'`, `'!'`), through an option the
/// shell rejects (finding 6: `time -v`), in a function body that never
/// runs, a background list or a pipeline stage before the last (finding
/// 7), or by failing (`cd nonexistent`). Where the model's cwd stays known
/// (the ±2 parenthesis count, the backquote toggles, finding 5.1's
/// wrappers, finding 7.3's stages), the tail's hit is the model's own; where
/// it becomes unknown, D-206 (M1-52 round 8, amends D-201) also resolves
/// the tail at the last known cwd, the project, and keeps its hard-deny
/// hit. Either way: HardDeny in every setting, for each of Neon's tails.
#[test]
fn r8_lines_whose_shell_stays_in_the_project_keep_their_hard_denies() {
    let (t, p) = r6_world();
    let mut r = Report::default();
    for first in [
        // finding 1
        "((pwd); cd sub)",
        // finding 2
        "true > `echo /dev/null; cd sub`",
        "echo [`echo a; cd sub`]",
        // finding 3
        "echo $(case a in a) :;; esac; cd sub)",
        // finding 4
        r#"echo "$(echo '"' \'; cd sub)" '"' \'"#,
        // finding 5
        "env cd sub",
        "nice cd sub",
        "timeout 5 cd sub",
        "/usr/bin/cd sub",
        "'FOO=1' cd sub",
        "'!' cd sub",
        // finding 6
        "time -v cd sub",
        // finding 7.1
        "function f { :; cd sub; }",
        // a `cd` that fails
        "cd nonexistent",
    ] {
        for (tail, id) in R8_TAILS {
            let line = format!("{first}; {tail}");
            for s in &every_setting() {
                r.cmd(&t, &p, s, &line, Want::Hard(id));
            }
        }
    }
    // finding 7.2 (a background list) and 7.3 (a pipeline stage before the
    // last), joined to the tail by `&` and `|`
    for first in ["cd sub && pwd &", "cd sub |"] {
        for (tail, id) in R8_TAILS {
            let line = format!("{first} {tail}");
            for s in &every_setting() {
                r.cmd(&t, &p, s, &line, Want::Hard(id));
            }
        }
    }
    r.finish();
}

/// What D-206 must not change. A `cd` the model follows still moves
/// resolution (§5): after `cd sub`, `cat link` reads `sub/link`, the key
/// (HardDeny credential-read in every setting), and `cat key_link` reads the
/// missing `sub/key_link`, Clear, with no false block at the project: `cd`
/// is an unknown tool (§4), so Home asks, and the Any rule and FullAccess
/// allow. Where the last known cwd holds nothing protected (`pwd || cd sub;
/// cat link`: no `proj/link`), the read stays Unread: Ask (Unread) in Home,
/// Allow\* under the Any rule and FullAccess (`dev` reads `link` lexically:
/// no hit).
#[test]
fn r8_known_moves_and_harmless_last_known_cwds_are_unchanged() {
    let (t, p) = r6_world();
    let mut r = Report::default();
    for s in &every_setting() {
        r.cmd(&t, &p, s, "cd sub; cat link", Want::Hard("credential-read"));
    }
    let line = "cd sub; cat key_link";
    // D-218: a directory change asks in every setting (Ask, Allow, Allow
    // before)
    d218_clear_rows(&mut r, &t, &p, line);
    d218_unread_rows(&mut r, &t, &p, "pwd || cd sub; cat link", &[]);
    r.finish();
}

/// Round 8, finding 8 (§8: linear in the line): 256 definitions of the same
/// function, then a 120,000-byte command word, then `cat key_link`. The
/// function lookup is one hash of the word per unit, not one comparison per
/// recorded definition, so the line fits the default budget: no
/// definition's function is called, the cwd stays the project, and `cat
/// key_link` reads the key there. HardDeny credential-read in every
/// setting, not the Ask of an exhausted budget. The line (about 123 KB) is
/// under `MAX_BYTES` (128 KiB).
#[test]
fn r8_f8_many_function_definitions_and_a_long_word_stay_linear() {
    let (t, p) = r6_world();
    let line = format!(
        "{}{}; cat key_link",
        "function a; ".repeat(256),
        "x".repeat(120_000)
    );
    assert!(line.len() < MAX_BYTES);
    let mut r = Report::default();
    for s in &every_setting() {
        r.cmd(&t, &p, s, &line, Want::Hard("credential-read"));
    }
    r.finish();
}

// ---------------------------------------------------------------------------
// Round 9 rework (`docs/agents/reviews/M1-52-gate-policy-bypasses-round9.md`,
// D-207)
// ---------------------------------------------------------------------------

/// Home holds the key, `sub/`, `notes.txt` and `outside/` (with `dir/` and
/// the file `f`). In the project: `sub/` (empty), `build/` with two
/// ordinary files, `victim` and `link_outside` linking to `home/outside`,
/// and `devlink` to `/dev/sda` (no `sub/devlink`).
fn r9_world() -> (Tmp, PathBuf) {
    let t = Tmp::new();
    t.write(".ssh/id_rsa", "secret");
    t.write("notes.txt", "ordinary");
    t.write("outside/f", "ordinary");
    std::fs::create_dir_all(t.home.join("outside/dir")).unwrap();
    std::fs::create_dir_all(t.home.join("sub")).unwrap();
    let p = proj(&t);
    std::fs::create_dir_all(p.join("sub")).unwrap();
    std::fs::create_dir_all(p.join("build")).unwrap();
    std::fs::write(p.join("build/a.o"), "o").unwrap();
    std::fs::write(p.join("build/b.o"), "o").unwrap();
    symlink(t.home.join("outside"), p.join("victim")).unwrap();
    symlink(t.home.join("outside"), p.join("link_outside")).unwrap();
    symlink("/dev/sda", p.join("devlink")).unwrap();
    (t, p)
}

/// The wrapped or external `cd`s of finding 1: `env`, `nice`, `timeout`
/// and `command` spelled other than the builtin run the `cd` in a child,
/// and `/usr/bin/cd` is another program, so none moves this shell (round 8,
/// finding 5.1; D-205), while `dev`'s own walk followed them on `&&`.
const R9_CHILD_CDS: &[&str] = &[
    "env cd sub",
    "/usr/bin/cd sub",
    "nice cd sub",
    "timeout 5 cd sub",
    "COMMAND cd sub",
    "/usr/bin/command cd sub",
];

/// Round 9, finding 1 (§1 step 2, §5, D-206, D-207): `dev`'s
/// recursive-delete check sees P2's cwd for each unit. After a `cd` that
/// runs in a child (`R9_CHILD_CDS`) the shell is still in the project: a
/// `find` with no root deletes the project itself (`find -delete`, and
/// `find -exec rm -rf {} +`, whose `{}` is `find`'s root), and `rm -rf ../*`
/// deletes the project's parent's entries, outside the folder. After `cd
/// link_outside` the shell is in `home/outside`, outside the project (P2
/// follows the link; `dev` read it lexically). HardDeny
/// recursive-delete-outside-cwd in every setting (§1 step 2).
#[test]
fn r9_f1_deletes_after_a_child_cd_or_through_a_linked_cd_use_p2s_cwd() {
    let (t, p) = r9_world();
    let mut r = Report::default();
    let rd = "recursive-delete-outside-cwd";
    for cd in R9_CHILD_CDS {
        for tail in ["find -delete", "find -exec rm -rf {} +", "rm -rf ../*"] {
            d206_hard_rows(&mut r, &t, &p, &format!("{cd} && {tail}"), rd, &[]);
        }
    }
    for tail in ["find -delete", "find -exec rm -rf {} +", "rm -rf *"] {
        d206_hard_rows(
            &mut r,
            &t,
            &p,
            &format!("cd link_outside && {tail}"),
            rd,
            &[],
        );
    }
    // At home, the same lines delete in home itself: the `find` with a
    // filter walks home (its root is the folder, home), and `*` is every
    // entry of home
    for cd in ["env cd sub", "/usr/bin/cd sub"] {
        for tail in ["find -name '*.o' -delete", "rm -rf *"] {
            let line = format!("{cd} && {tail}");
            for s in &every_setting() {
                r.cmd(&t, &t.home, s, &line, Want::Hard(rd));
            }
        }
    }
    r.finish();
}

/// Round 9, finding 1 (§1 step 2, §5, D-206, D-207): P2's established glob
/// matches, at the cwd or the last known one, reach `dev`'s
/// recursive-delete and `disk-wipe` checks as concrete paths. After a `cd`
/// that may not run or fails, the shell may still be in the project, where
/// `vic*/dir` matches `victim/dir`, which is `home/outside/dir`, outside the
/// folder, and `dev*` matches `devlink`, the device. HardDeny in every
/// setting.
#[test]
fn r9_f1_glob_matches_reach_the_delete_and_device_checks() {
    let (t, p) = r9_world();
    let mut r = Report::default();
    for first in ["pwd || cd sub", "cd nonexistent"] {
        d206_hard_rows(
            &mut r,
            &t,
            &p,
            &format!("{first}; rm -rf vic*/dir"),
            "recursive-delete-outside-cwd",
            &[&["rm"][..]],
        );
        d206_hard_rows(
            &mut r,
            &t,
            &p,
            &format!("{first}; shred dev*"),
            "disk-wipe",
            &[&["shred"][..]],
        );
    }
    d206_hard_rows(
        &mut r,
        &t,
        &p,
        "env cd sub && shred dev*",
        "disk-wipe",
        &[&["shred"][..]],
    );
    r.finish();
}

/// Round 9, finding 2 (§1 step 2, §3 redirects, §5 links followed, D-206,
/// D-207): P2's canonical path for a redirect target reaches `dev`'s
/// `disk-wipe` check. `> devlink` writes `/dev/sda` through the link, in
/// the project and, after a `cd` that may not run, fails or runs in a
/// child, at the last known cwd, the project. HardDeny disk-wipe in every
/// setting.
#[test]
fn r9_f2_a_redirect_through_a_link_to_a_device_is_disk_wipe() {
    let (t, p) = r9_world();
    let mut r = Report::default();
    for line in [
        "echo hi > devlink",
        "pwd || cd sub; echo hi > devlink",
        "cd nonexistent; echo hi > devlink",
        "env cd sub && echo hi > devlink",
    ] {
        d206_hard_rows(&mut r, &t, &p, line, "disk-wipe", &[&["echo"][..]]);
    }
    r.finish();
}

/// What D-207 must not block (§1: no false hard deny): a `find -delete`
/// after a `cd` that really entered `sub` deletes inside the project; an
/// ordinary redirect writes an ordinary file; `rm -rf build/*` deletes the
/// project's own files. No hard deny: the Any rule and FullAccess allow
/// them (§2).
#[test]
fn r9_no_false_blocks_from_p2s_cwds_matches_or_redirects() {
    let (t, p) = r9_world();
    let mut r = Report::default();
    // D-218: a directory change asks in every setting (Allow before)
    for s in [home_any(), full_access()] {
        r.cmd(&t, &p, &s, "cd sub && find -delete", Want::AskFixed);
    }
    for line in ["echo hi > out.txt", "rm -rf build/*"] {
        r.cmd(&t, &p, &home_any(), line, Want::Allow);
        r.cmd(&t, &p, &full_access(), line, Want::Allow);
    }
    r.finish();
}

/// Round 9, finding 3 (§1 step 2, §5, §8, D-206): `rg x clean` at an
/// unknown cwd has an explicit root, `clean`, so P2 walks `clean` (also at
/// the last known cwd) and never the last known cwd as an implicit root.
/// The project holds 4,000 ordinary files: five such walks of it would read
/// over 20,000 entries, past the call's 16,384, and leave `cat key*` (the
/// key, through `key_link`) unread. With no spurious walk the read is
/// resolved at the last known cwd, the project: HardDeny credential-read in
/// every setting.
#[test]
fn r9_f3_relative_recursive_roots_at_an_unknown_cwd_walk_no_implicit_root() {
    let t = Tmp::new();
    t.write(".ssh/id_rsa", "secret");
    let p = proj(&t);
    std::fs::create_dir_all(p.join("clean")).unwrap();
    std::fs::create_dir_all(p.join("sub")).unwrap();
    for n in 0..4_000 {
        std::fs::write(p.join(format!("f{n}")), "").unwrap();
    }
    symlink(t.home.join(".ssh/id_rsa"), p.join("key_link")).unwrap();
    let line = format!("pwd || cd sub; {}cat key*", "rg x clean; ".repeat(5));
    let mut r = Report::default();
    for s in &every_setting() {
        r.cmd(&t, &p, s, &line, Want::Hard("credential-read"));
    }
    r.finish();
}

/// Round 9, finding 3, the other side (§5, D-206): with no explicit root,
/// a recursive reader's implicit root is still walked at the last known
/// cwd, the project, and its hard-deny hits stand. The project holds
/// `key_link` to the key and an ordinary `clean` folder.
/// - `rg -L x` follows the link (§5 followed links, no filter): HardDeny
///   credential-read in every setting.
/// - `rg -L x clean` walks only `clean`: no hard deny, §2's Unread rows.
/// - `rg x` follows no link below its root (§5, D-139), so the walk never
///   reaches the key: no hard deny, §2's Unread rows.
///
/// (Round 10, finding 5: the exact §2 rows, not just "no hard deny".)
#[test]
fn r9_f3_an_implicit_root_at_an_unknown_cwd_is_walked_at_the_last_known_one() {
    let t = Tmp::new();
    t.write(".ssh/id_rsa", "secret");
    let p = proj(&t);
    std::fs::create_dir_all(p.join("clean")).unwrap();
    std::fs::create_dir_all(p.join("sub")).unwrap();
    symlink(t.home.join(".ssh/id_rsa"), p.join("key_link")).unwrap();
    let mut r = Report::default();
    for s in &every_setting() {
        r.cmd(
            &t,
            &p,
            s,
            "pwd || cd sub; rg -L x",
            Want::Hard("credential-read"),
        );
    }
    // D-218: a directory change asks in every setting
    d218_unread_rows(&mut r, &t, &p, "pwd || cd sub; rg -L x clean", &[]);
    // §5, D-139: plain `rg` doesn't follow `key_link`
    d218_unread_rows(&mut r, &t, &p, "pwd || cd sub; rg x", &[]);
    r.finish();
}

/// Round 9, finding 4 (§8: linear in the line; D-205): a function with a
/// 100,000-byte name, then 250 `sh -c 'function a'` scopes, then `cat
/// key_link`. Each scope's set charges its own names when it grows, so the
/// line fits the default budget; no function is called, the cwd stays the
/// project, and `cat key_link` reads the key there: HardDeny credential-read
/// in every setting, not the Ask of an exhausted budget. The line (about
/// 105 KB, 502 units) is under `MAX_BYTES` and `MAX_UNITS`.
#[test]
fn r9_f4_function_sets_of_many_scopes_stay_linear() {
    let (t, p) = r6_world();
    let line = format!(
        "function {}; {}cat key_link",
        "a".repeat(100_000),
        "sh -c 'function a'; ".repeat(250)
    );
    assert!(line.len() < MAX_BYTES);
    let mut r = Report::default();
    for s in &every_setting() {
        r.cmd(&t, &p, s, &line, Want::Hard("credential-read"));
    }
    r.finish();
}

/// Round 9, finding 5 (§8: "A hit found before the budget ran out still
/// stands"; exhaustion never creates a hit): `pwd || cd sub; wc
/// --files0-from=sub/./link` at home, where `sub/link` links to the key, so
/// the value is resolved at the last known cwd, home (D-206). At every
/// cutoff of the budget, in compute units and in allocation bytes, and in
/// every setting, the verdict is the hit or an Exhausted Ask: never Allow,
/// never another id. With the default budget it is the hit.
#[test]
fn r9_f5_a_value_hit_at_any_cutoff_is_the_hit_or_an_exhausted_ask() {
    let t = Tmp::new();
    t.write(".ssh/id_rsa", "secret");
    std::fs::create_dir_all(t.home.join("sub")).unwrap();
    symlink(t.home.join(".ssh/id_rsa"), t.home.join("sub/link")).unwrap();
    let line = "pwd || cd sub; wc --files0-from=sub/./link";
    let c = cmd_check(line);
    let settings = [
        (Preset::Home, vec![]),
        (Preset::Home, any_rule()),
        (Preset::FullAccess, vec![]),
    ];
    let mut cutoffs: Vec<(u64, usize)> = vec![];
    let mut n: u64 = 64;
    while n < (1 << 26) {
        cutoffs.push((n, 1 << 34));
        cutoffs.push((1 << 40, n as usize));
        n = n + n / 8 + 1;
    }
    let mut failures = vec![];
    for (preset, rules) in &settings {
        for &(units, alloc) in &cutoffs {
            let g = t.gate_with_budget(*preset, rules.clone(), units, alloc);
            let d = block_on(g.gate.check(&c));
            let ok = match &d {
                GateDecision::Deny { reason } => {
                    reason.starts_with("Always blocked (credential-read)")
                }
                GateDecision::Ask { ticket } => ticket.unread == Some(UnreadNotice::Exhausted),
                GateDecision::Allow => false,
            };
            if !ok {
                failures.push(format!("{preset:?} {units}/{alloc}: {}", shown(&d)));
            }
        }
        let g = t.gate_with_budget(*preset, rules.clone(), 1 << 40, 1 << 34);
        let d = block_on(g.gate.check(&c));
        if !matches(&d, Want::Hard("credential-read")) {
            failures.push(format!("{preset:?} unbounded: {}", shown(&d)));
        }
    }
    assert!(failures.is_empty(), "\n{}", failures.join("\n"));
}

// ---------------------------------------------------------------------------
// Round 10 (Neon's review on 2dbdfcbd)
// ---------------------------------------------------------------------------

/// `r9_world`, plus `proj/null_link` to `/dev/null`.
fn r10_world() -> (Tmp, PathBuf) {
    let (t, p) = r9_world();
    symlink("/dev/null", p.join("null_link")).unwrap();
    (t, p)
}

/// Round 10, finding 1 (§1 step 2, §3 redirects, §5, D-206, D-207): an
/// output redirect with no command word opens its target for writing in
/// `sh`, `bash` and `zsh` (`> devlink`, `>> devlink`, `2> devlink`,
/// `exec > devlink`), and `devlink` is `/dev/sda`: the device, as
/// `> /dev/sda`. After `pwd || cd sub` the shell may still be in the
/// project (D-206).
/// HardDeny disk-wipe in every setting.
#[test]
fn r10_f1_a_bare_output_redirect_to_a_device_is_disk_wipe() {
    let (t, p) = r10_world();
    let mut r = Report::default();
    for line in [
        "> devlink",
        ">> devlink",
        "2> devlink",
        "exec > devlink",
        "> /dev/sda",
        "pwd || cd sub; > devlink",
    ] {
        d206_hard_rows(&mut r, &t, &p, line, "disk-wipe", &[]);
    }
    r.finish();
}

/// Round 10, finding 1, what it must not block (§1: no false hard deny): a
/// bare redirect to an ordinary file, to `/dev/null`, or through a link to
/// `/dev/null`. The Any rule and FullAccess allow them (§2).
#[test]
fn r10_f1_no_false_blocks_from_bare_redirects() {
    let (t, p) = r10_world();
    let mut r = Report::default();
    // D-223 (rev 4 §2, "An Unread line always asks"): a bare redirect is
    // Unread, so it asks under the Any rule (Allow before), and D-P003 lets
    // FullAccess run it;
    // still no false hard deny
    for line in ["> out.txt", "> /dev/null", "> null_link"] {
        r.cmd(&t, &p, &home_any(), line, Want::AskUnread);
        r.cmd(&t, &p, &full_access(), line, Want::AskUnread);
    }
    r.finish();
}

/// Round 10, finding 2 (§1 step 2, §5 "Shell globs", D-205, D-207): the
/// shell expands a globbed `key=value` or `--flag=value` word whole, and
/// the tool splits the expanded word at its first `=` and opens the value:
/// - `dd of=dev*` with `proj/of=devlink` (an ordinary file) is `dd
///   of=devlink`, which writes `/dev/sda` (also at the last known cwd,
///   after `pwd || cd sub`);
/// - `patch --output=dev* a.patch` with `proj/--output=devlink` is `patch
///   --output=devlink a.patch`, the same device;
/// - `env cd other && dd if=l*` with `proj/if=link` runs `dd if=link` in
///   the project (the `cd` runs in a child, D-205), and `link` is the key.
///
/// HardDeny disk-wipe / credential-read in every setting.
#[test]
fn r10_f2_globbed_key_value_operands_read_their_matches_values() {
    let (t, p) = r10_world();
    std::fs::write(p.join("of=devlink"), "").unwrap();
    std::fs::write(p.join("a.patch"), "").unwrap();
    std::fs::write(p.join("--output=devlink"), "").unwrap();
    let mut r = Report::default();
    for line in ["dd of=dev*", "pwd || cd sub; dd of=dev*"] {
        d206_hard_rows(&mut r, &t, &p, line, "disk-wipe", &[&["dd"][..]]);
    }
    d206_hard_rows(
        &mut r,
        &t,
        &p,
        "patch --output=dev* a.patch",
        "disk-wipe",
        &[&["patch"][..]],
    );
    let t2 = Tmp::new();
    t2.write(".ssh/id_rsa", "secret");
    let p2 = proj(&t2);
    std::fs::create_dir_all(p2.join("other")).unwrap();
    std::fs::write(p2.join("if=link"), "").unwrap();
    symlink(t2.home.join(".ssh/id_rsa"), p2.join("link")).unwrap();
    d206_hard_rows(
        &mut r,
        &t2,
        &p2,
        "env cd other && dd if=l*",
        "credential-read",
        &[&["env"][..]],
    );
    r.finish();
}

/// Round 10, finding 2, what it must not block (§1): `dd if=a* of=out`
/// whose match `if=a1` names the ordinary file `a1`. `dd` is an unknown
/// tool (§4): Home asks, the Any rule and FullAccess allow (§2).
#[test]
fn r10_f2_no_false_block_from_an_ordinary_globbed_value() {
    let (t, p) = r10_world();
    std::fs::write(p.join("if=a1"), "").unwrap();
    std::fs::write(p.join("a1"), "data").unwrap();
    let mut r = Report::default();
    let line = "dd if=a* of=out";
    r.cmd(&t, &p, &home(), line, Want::Ask);
    r.cmd(&t, &p, &home_any(), line, Want::Allow);
    r.cmd(&t, &p, &full_access(), line, Want::Allow);
    r.finish();
}

/// Round 10, finding 3 (§1 step 2, §8: linear in the line): `dev`'s new
/// inputs are each read once and charged, so these short lines fit the
/// default budget and keep their hard denies (not the Ask of an exhausted
/// budget):
/// - 500 redirects to the same file, then `> devlink` (disk-wipe) or `;
///   sudo id` (privilege-escalation);
/// - `shred` or `tee` with 350 `a*` operands matching 10 files each, then
///   `devlink` (disk-wipe) or `; sudo id`;
/// - 121 `sh -c 'rm -rf <100 a's>'` units, the first with extra operands
///   (so `dev`'s and P1's counts differ and each `rm` takes the merged
///   facts), then `sudo id`.
///
/// HardDeny in every setting.
///
/// The `sh -c` line at 241 units is Ask (Exhausted) in every setting, by
/// §8 ("Running out of compute is Exhausted"; "Exhaustion: Ask
/// everywhere, unless a higher step of §1 already decided"): `sudo id`
/// comes last, so its hit is not found before the cutoff. Its cost is now
/// linear in the copies (measured on `d54b5a03` at N = 30, 60, 120, 240:
/// P2 0.31M / 0.58M / 1.14M / 2.25M units and 0.57 / 1.06 / 2.07 / 4.1
/// MB; `command_hooks` up to 0.47M / 0.69 MB at 240; `dev`'s analysis
/// 0.45M / 0.87M / 1.74M at 30 / 60 / 120 and out of budget at 240;
/// `dev`'s raw pass 1.56M / 3.07M / 6.07M at 30 / 60 / 120), but at 240
/// the total is over the fixed 16.7M units / 8 MiB. The quadratic paths
/// are gone, so the test checks linearity at a size that fits: 120 copies
/// leave about 4.6M units and 0.67 MB after `dev`'s raw pass, and the
/// 240-copy line is pinned as the §8 outcome.
#[test]
fn r10_f3_repeated_redirects_globs_and_merged_cwds_stay_linear() {
    let (t, p) = r10_world();
    for n in 0..10 {
        std::fs::write(p.join(format!("a{n}")), "").unwrap();
    }
    let mut r = Report::default();
    let redirects = " > aaaaaaaaaaaaaaaaaaaa".repeat(500);
    let globs = " a*".repeat(350);
    let a = "a".repeat(100);
    let lines = [
        (format!("echo{redirects} > devlink"), "disk-wipe"),
        (format!("echo{redirects}; sudo id"), "privilege-escalation"),
        (format!("shred{globs} devlink"), "disk-wipe"),
        (format!("tee{globs}; sudo id"), "privilege-escalation"),
        // 120 copies: linear, and within the budget (see above)
        (
            format!(
                "sh -c 'rm -rf {a}' _ x; {}sudo id",
                format!("sh -c 'rm -rf {a}'; ").repeat(120)
            ),
            "privilege-escalation",
        ),
    ];
    for (line, id) in &lines {
        for s in &every_setting() {
            r.cmd(&t, &p, s, line, Want::Hard(id));
        }
    }
    // 240 copies: linear but over the fixed budget, so §8's Ask (Exhausted)
    // in every setting (`sudo id`, last, is not reached)
    let over = format!(
        "sh -c 'rm -rf {a}' _ x; {}sudo id",
        format!("sh -c 'rm -rf {a}'; ").repeat(240)
    );
    for s in &every_setting() {
        r.cmd(&t, &p, s, &over, Want::AskExhausted);
    }
    r.finish();
}

/// Round 10, finding 4 (§1 step 2, §5, D-207): a `find -exec` command also
/// reads its `find`'s established glob matches. `vic*/dir` matches
/// `victim/dir`, which is `home/outside/dir`, outside the folder, whether
/// it is `find`'s root (the `{}` of `rm -rf {} +`) or `rm`'s operand; `dev*`
/// matches `devlink`, the device. HardDeny recursive-delete-outside-cwd /
/// disk-wipe in every setting.
#[test]
fn r10_f4_find_exec_commands_read_finds_glob_matches() {
    let (t, p) = r10_world();
    let mut r = Report::default();
    let rd = "recursive-delete-outside-cwd";
    for line in [
        "find vic*/dir -exec rm -rf {} +",
        "pwd || cd sub; find vic*/dir -exec rm -rf {} +",
        "find . -exec rm -rf vic*/dir \\;",
    ] {
        d206_hard_rows(&mut r, &t, &p, line, rd, &[&["find"][..]]);
    }
    d206_hard_rows(
        &mut r,
        &t,
        &p,
        "find . -exec shred dev* \\;",
        "disk-wipe",
        &[&["find"][..]],
    );
    r.finish();
}

// ---------------------------------------------------------------------------
// Round 11 (Neon's review on 33aeef01)
// ---------------------------------------------------------------------------

/// §2's rows for a Clear line that Home doesn't allow (an unknown tool, a
/// glob, a write or a `cd`; §4, §6): Ask in Home, Allow under an unscoped
/// Any rule and FullAccess. An exhausted budget would ask everywhere (§8),
/// so the Allow rows also show the line fits.
fn r11_clear_rows(r: &mut Report, t: &Tmp, p: &Path, line: &str) {
    r.cmd(t, p, &home(), line, Want::Ask);
    r.cmd(t, p, &home_any(), line, Want::Allow);
    r.cmd(t, p, &full_access(), line, Want::Allow);
}

/// Round 11, finding 1 (§1 step 2, §5 "Shell globs", D-207): the shell
/// expands a glob operand whole and the tool splits the expanded word at
/// its first `=`, whatever the pattern spelled, and keeps `.` and `..` in
/// the value. `proj/link` is the key; `proj/if=link` is an ordinary file;
/// `proj/if=.` is an ordinary folder holding an ordinary `link`.
/// - `dd if*` is `dd if=link` (the wildcard covers the `=`);
/// - `dd if=./l*` is `dd if=./link`, which reads `./link`, the key (`if=.`
///   is the folder the glob walks; its `link` is ordinary).
///
/// HardDeny credential-read in every setting. (Neon's fixture for `dd
/// if=./l*` named a folder `if=`, which `if=./l*` doesn't walk: the
/// pattern's first component is `if=.`. This one does.)
#[test]
fn r11_f1_globbed_reads_split_each_match_at_its_first_equals() {
    let t = Tmp::new();
    t.write(".ssh/id_rsa", "secret");
    let p = proj(&t);
    symlink(t.home.join(".ssh/id_rsa"), p.join("link")).unwrap();
    std::fs::write(p.join("if=link"), "").unwrap();
    std::fs::create_dir_all(p.join("if=.")).unwrap();
    std::fs::write(p.join("if=./link"), "ordinary").unwrap();
    let mut r = Report::default();
    for line in ["dd if*", "dd if=./l*"] {
        d206_hard_rows(&mut r, &t, &p, line, "credential-read", &[&["dd"][..]]);
    }
    r.finish();
}

/// Round 11, finding 1 (§1 step 2, §5 "Shell globs", D-207): as above, for
/// writes. `proj/devlink` is `/dev/sda`; `proj/of=devlink` and
/// `proj/--output=devlink` are ordinary files; `proj/of=.` is a folder
/// holding an ordinary `devlink`; `proj/of=sub` and `proj/sub` are folders.
/// - `dd of*`, `dd [o]f=devlink` and `dd o*=devlink` are `dd of=devlink`
///   (the wildcard covers the `=`, or is in the key);
/// - `patch --output* a.patch` and `patch [-]-output=devlink a.patch` are
///   `patch --output=devlink a.patch`;
/// - `dd of=./dev*` is `dd of=./devlink`, which writes `./devlink`;
/// - `dd of=sub/../*` gives `dd of=sub/../devlink` among its words, which
///   writes `sub/../devlink`, the project's `devlink`.
///
/// Each writes the device: HardDeny disk-wipe in every setting.
#[test]
fn r11_f1_globbed_writes_split_each_match_at_its_first_equals() {
    let t = Tmp::new();
    let p = proj(&t);
    symlink("/dev/sda", p.join("devlink")).unwrap();
    std::fs::create_dir_all(p.join("sub")).unwrap();
    std::fs::create_dir_all(p.join("of=sub")).unwrap();
    std::fs::write(p.join("of=devlink"), "").unwrap();
    std::fs::write(p.join("--output=devlink"), "").unwrap();
    std::fs::write(p.join("a.patch"), "").unwrap();
    std::fs::create_dir_all(p.join("of=.")).unwrap();
    std::fs::write(p.join("of=./devlink"), "ordinary").unwrap();
    let mut r = Report::default();
    for line in [
        "dd of*",
        "dd [o]f=devlink",
        "dd o*=devlink",
        "dd of=./dev*",
        "dd of=sub/../*",
    ] {
        d206_hard_rows(&mut r, &t, &p, line, "disk-wipe", &[&["dd"][..]]);
    }
    for line in [
        "patch --output* a.patch",
        "patch [-]-output=devlink a.patch",
    ] {
        d206_hard_rows(&mut r, &t, &p, line, "disk-wipe", &[&["patch"][..]]);
    }
    r.finish();
}

/// Round 11, finding 4 (§1, §2, §5): `dd if=a* of=a*` is `dd if=a1
/// of=a2`: it reads `a1` (`/dev/sda`) and writes the ordinary `a2`. Only
/// the value read under `of` is `dd`'s output, so no disk-wipe: `dd` is an
/// unknown tool (§4), so Home asks, and the Any rule and FullAccess allow
/// (§2), as for `dd if=a1 of=a2`. The round 10 rows stand.
#[test]
fn r11_f4_dd_reads_only_the_value_written_under_of() {
    let t = Tmp::new();
    let p = proj(&t);
    std::fs::write(p.join("if=a1"), "").unwrap();
    symlink("/dev/sda", p.join("a1")).unwrap();
    std::fs::write(p.join("of=a2"), "").unwrap();
    std::fs::write(p.join("a2"), "data").unwrap();
    let mut r = Report::default();
    for line in ["dd if=a* of=a*", "dd if=a1 of=a2"] {
        r11_clear_rows(&mut r, &t, &p, line);
    }
    r.finish();
}

/// Round 11, finding 2 (§1, §2, §5): a glob operand repeated in its unit
/// reads what the first one reads. P2 follows `cd dir/link` into
/// `proj/safe/sub`, so `../secret*` is the ordinary `proj/safe/secret1`
/// (`dev` reads the `cd` lexically, where `proj/dir/secret` is the key).
/// `env cd other` runs in a child (D-205), so `a*` is the ordinary
/// `proj/a1` (`dev` follows it, where `proj/other/a1` is the key). Clear:
/// Ask in Home, Allow under the Any rule and FullAccess (§2), the same rows
/// as the line with one operand.
#[test]
fn r11_f2_a_repeated_glob_operand_reads_the_first_ones_matches() {
    let t = Tmp::new();
    t.write(".ssh/id_rsa", "secret");
    let p = proj(&t);
    std::fs::create_dir_all(p.join("safe/sub")).unwrap();
    std::fs::write(p.join("safe/secret1"), "ordinary").unwrap();
    std::fs::create_dir_all(p.join("dir")).unwrap();
    symlink(p.join("safe/sub"), p.join("dir/link")).unwrap();
    symlink(t.home.join(".ssh/id_rsa"), p.join("dir/secret")).unwrap();
    std::fs::write(p.join("a1"), "ordinary").unwrap();
    std::fs::create_dir_all(p.join("other")).unwrap();
    symlink(t.home.join(".ssh/id_rsa"), p.join("other/a1")).unwrap();
    let mut r = Report::default();
    // D-218: a directory change asks in every setting (Ask, Allow, Allow
    // before); `env cd` runs in a child and changes none
    for line in [
        "cd dir/link && cat ../secret*",
        "cd dir/link && cat ../secret* ../secret*",
    ] {
        d218_clear_rows(&mut r, &t, &p, line);
    }
    // D-219: the text scan reads the `cd` word of `env cd` too
    for line in ["env cd other && cat a*", "env cd other && cat a* a*"] {
        d218_clear_rows(&mut r, &t, &p, line);
    }
    r.finish();
}

/// Round 11, finding 3 (§1, §2, §3 redirects, §5): a redirect target is its
/// own unit's. `proj/f` is `/dev/sda` and `proj/sub/f` is ordinary: `cat <
/// f` and `cat f` only read the device, and after `cd sub` the redirect
/// writes the ordinary `proj/sub/f`. Clear: Ask in Home (a write), Allow
/// under the Any rule and FullAccess (§2). `exec > f`, whose unit `dev`
/// reads with no command word, still writes the device: HardDeny disk-wipe
/// in every setting (round 10, finding 1).
///
/// `cat < f; cd sub && > f` is not Clear: P1 reads a redirect-only command
/// (`> f`) as Unread (`lex.rs`: zsh runs `$NULLCMD` there), and in a line P1
/// left Unread no `cd` is followed (§5, D-201; M1-52 round 2). So the cwd of
/// `> f` is unknown, and D-206 also resolves `f` at the last known cwd, the
/// project, where it is `/dev/sda`: "a hard-deny hit there stays HardDeny
/// in every setting" (D-206, with D-207 passing the redirect to `dev`'s
/// disk-wipe check), as for `pwd || cd sub; > devlink` (round 10, finding
/// 1). HardDeny disk-wipe in every setting, not the Clear rows the review
/// named for it (it read the line as fully modeled).
#[test]
fn r11_f3_a_redirect_reads_only_its_own_units_paths() {
    let t = Tmp::new();
    let p = proj(&t);
    symlink("/dev/sda", p.join("f")).unwrap();
    std::fs::create_dir_all(p.join("sub")).unwrap();
    std::fs::write(p.join("sub/f"), "ordinary").unwrap();
    let mut r = Report::default();
    for line in [
        "cat < f; cd sub && echo hi > f",
        "cat f; cd sub && echo hi > f",
    ] {
        // D-218: a directory change asks in every setting
        d218_clear_rows(&mut r, &t, &p, line);
    }
    d206_hard_rows(&mut r, &t, &p, "exec > f", "disk-wipe", &[]);
    d206_hard_rows(&mut r, &t, &p, "cat < f; cd sub && > f", "disk-wipe", &[]);
    r.finish();
}

/// Round 11, finding 5 (§8: every step charged): 25 `cd a` into a 25-deep
/// `a/a/…` tree, each followed by `cat x` (`x` an ordinary file at every
/// level), give 25 different canonical paths for the one spelling `x`: each
/// is hashed once into the call's set (`by_word_insert`, tested for
/// linearity in `evaluate::tests`). Clear: Ask in Home (`cd` is an unknown
/// tool), Allow under the Any rule and FullAccess (§2), not the Ask of an
/// exhausted budget.
///
/// `cd a; > x; ` × 25: P1 reads the redirect-only `> x` as Unread, so no
/// `cd` is followed (§5, D-201) and the project, the last known cwd, holds
/// no `x` (D-206): §2's Unread rows.
///
/// 25 repetitions, not 200 (D-208): from about 50, `dev`'s best-effort pass
/// (its raw-text `hard_deny`, with the cwd candidates it keeps across `;`)
/// runs out of budget on these lines, on `dev` as on this branch; that is a
/// separate task after M1, and no test here pins it as correct.
#[test]
fn r11_f5_many_paths_for_one_spelling_fit_the_budget() {
    let t = Tmp::new();
    let p = proj(&t);
    let mut d = p.clone();
    for _ in 0..25 {
        d = d.join("a");
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join("x"), "ordinary").unwrap();
    }
    let mut r = Report::default();
    // D-218: a directory change asks in every setting; neither ask is
    // Exhausted, so both lines still fit the budget
    d218_clear_rows(&mut r, &t, &p, &"cd a; cat x; ".repeat(25));
    d218_unread_rows(&mut r, &t, &p, &"cd a; > x; ".repeat(25), &[]);
    r.finish();
}

// ---------------------------------------------------------------------------
// Round 12 (Neon's review on edc33d1c)
// ---------------------------------------------------------------------------

/// Round 12, finding 1 (§1 step 2, §5 "Shell globs", D-207): a quoted word
/// with the text of a later unquoted glob doesn't hide the glob's own
/// matches. `proj/devlink` is `/dev/sda`; `proj/--output=devlink` and
/// `proj/a.patch` are ordinary. The shell passes `patch -z --output*
/// --output=devlink a.patch` (and the like): `-z` takes the quoted word as
/// its suffix, and `patch` writes the device. HardDeny disk-wipe in every
/// setting.
#[test]
fn r12_f1_a_quoted_twin_doesnt_hide_a_globs_flag_value() {
    let t = Tmp::new();
    let p = proj(&t);
    symlink("/dev/sda", p.join("devlink")).unwrap();
    std::fs::write(p.join("--output=devlink"), "").unwrap();
    std::fs::write(p.join("a.patch"), "").unwrap();
    let mut r = Report::default();
    for line in [
        "patch -z '--output*' --output* a.patch",
        "patch -z '--output=dev*' --output=dev* a.patch",
        "patch -z '[-]-output=devlink' [-]-output=devlink a.patch",
    ] {
        d206_hard_rows(&mut r, &t, &p, line, "disk-wipe", &[&["patch"][..]]);
    }
    r.finish();
}

/// Round 12, finding 2 (§1 step 2, §3 redirects, §4, D-204, D-207): a
/// wrapped unit's redirect is its own, wherever P1 stops unwrapping and
/// however far `dev` goes. `proj/f` is `/dev/sda` and `proj/sub/f` is
/// ordinary. Each line opens `proj/f` for writing: HardDeny disk-wipe in
/// every setting, as `exec > f` (round 10, finding 1).
///
/// Not a leak to another unit: `cat < f; cd sub && echo hi > f` stays Clear
/// (round 11, finding 3), and `echo hi; command -p echo hi > out.txt`
/// writes an ordinary new file: `command -p` is no §4 form, so P1 reads
/// that unit as Unread (§4), and §2 gives its Unread rows.
#[test]
fn r12_f2_a_wrapped_units_redirect_is_its_own() {
    let t = Tmp::new();
    let p = proj(&t);
    symlink("/dev/sda", p.join("f")).unwrap();
    std::fs::create_dir_all(p.join("sub")).unwrap();
    std::fs::write(p.join("sub/f"), "ordinary").unwrap();
    let mut r = Report::default();
    for line in [
        "command exec > f",
        "time exec > f",
        "command -- exec > f",
        "command -p echo hi > f",
        "env -u X echo hi > f",
        "env X=1 echo hi > f",
        "nohup echo hi > f",
        "nice -10 echo hi > f",
        "time -p echo hi > f",
        "echo hi; command -p echo hi > f",
    ] {
        d206_hard_rows(&mut r, &t, &p, line, "disk-wipe", &[]);
    }
    // D-218: a directory change asks in every setting
    d218_clear_rows(&mut r, &t, &p, "cat < f; cd sub && echo hi > f");
    b3_unread_rows(&mut r, &t, &p, "echo hi; command -p echo hi > out.txt");
    r.finish();
}

/// Round 12, finding 3 (§1, §2, §5, D-205): a repeated glob operand reads
/// the first recorded one's matches, whatever values a `key=value` reading
/// adds to it, and an earlier word P2 recorded nothing for doesn't stand in
/// for it. `env cd other` runs in a child, so the shell stays in `proj`,
/// where `of=a1`, `a1` and `-x` are ordinary; `proj/other` holds links of
/// those names to the key, where `dev` would read them.
/// - `cat of=a* of=a*` and `cat a* a* a*` read the ordinary files, as `cat
///   of=a*` and `cat a*` do: Clear, Ask in Home, Allow under the Any rule
///   and FullAccess (§2).
/// - `cat -* -- -* -*` reads `proj/-x` twice (the first `-x` is an option
///   to `cat`): no hit, so Allow under the Any rule and FullAccess (§2,
///   whether Clear or Unread). Its Home row turns on how P3 reads a glob in
///   option position, which this finding doesn't touch, so it isn't pinned.
#[test]
fn r12_f3_a_repeat_reads_the_first_recorded_operand() {
    let t = Tmp::new();
    t.write(".ssh/id_rsa", "secret");
    let p = proj(&t);
    std::fs::create_dir_all(p.join("other")).unwrap();
    for name in ["of=a1", "a1", "-x"] {
        std::fs::write(p.join(name), "ordinary").unwrap();
        symlink(t.home.join(".ssh/id_rsa"), p.join("other").join(name)).unwrap();
    }
    let mut r = Report::default();
    for line in [
        "env cd other && cat of=a*",
        "env cd other && cat of=a* of=a*",
        "env cd other && cat a*",
        "env cd other && cat a* a* a*",
    ] {
        // D-219: the text scan reads the `cd` word of `env cd` (Ask, Allow,
        // Allow before)
        d218_clear_rows(&mut r, &t, &p, line);
    }
    let line = "env cd other && cat -* -- -* -*";
    r.cmd(&t, &p, &home_any(), line, Want::AskFixed);
    r.cmd(&t, &p, &full_access(), line, Want::AskFixed);
    r.finish();
}

// ---------------------------------------------------------------------------
// Round 13 (Neon's review on 4d52a4b6)
// ---------------------------------------------------------------------------

/// Round 13, finding 1 (§1 step 2, §3 redirects, D-204, D-207): a write
/// redirect P2 resolves to a device is a disk-wipe however P1 and `dev`
/// split the line into units (a leading assignment, a subshell, a command
/// substitution). `proj/f` is `/dev/sda` and `proj/sub/f` is ordinary. Each
/// line opens `proj/f` for writing: HardDeny disk-wipe in every setting.
///
/// A read redirect never counts: `cat < f` only reads the device, and after
/// `cd sub` the write goes to the ordinary `proj/sub/f`. Clear: Ask in Home
/// (a write), Allow under the Any rule and FullAccess (§2). (`cat < f; cd
/// sub && > f` stays HardDeny under D-206: `r11_f3`.)
///
/// `command echo hi < f; cd sub && echo hi > f` is not Clear: `echo` is an
/// unknown tool (§6's table: "unknown-tool treatment (§4)"), so the unit is
/// a possible writer (§5 "Writers": "the tool is unknown"), and the paths
/// of every unit after it are Unread (§5), `cd sub`'s target included. The
/// model doesn't know that `cd` succeeds, so it is "any other `cd`" (§5,
/// D-201): the cwd of `echo hi > f` is unknown, and D-206 also resolves `f`
/// at the last known cwd, the project, where it is `/dev/sda`; "a hard-deny
/// hit there stays HardDeny in every setting". `command` plays no part
/// (`echo hi < f; cd …` reads the same). HardDeny disk-wipe in every
/// setting, the false block D-206 accepts, not the Clear rows the round 13
/// review named (it read `echo` as a known reader).
#[test]
fn r13_f1_a_write_redirect_to_a_device_is_the_calls() {
    let t = Tmp::new();
    let p = proj(&t);
    symlink("/dev/sda", p.join("f")).unwrap();
    std::fs::create_dir_all(p.join("sub")).unwrap();
    std::fs::write(p.join("sub/f"), "ordinary").unwrap();
    let mut r = Report::default();
    for line in [
        "X=1 command echo hi > f",
        "X=1 echo hi > f",
        "X=1 exec > f",
        "X=1 > f",
        "(echo hi) > f",
        "echo $(true) > f",
        "command echo hi < f; cd sub && echo hi > f",
    ] {
        d206_hard_rows(&mut r, &t, &p, line, "disk-wipe", &[]);
    }
    // D-218: a directory change asks in every setting
    d218_clear_rows(&mut r, &t, &p, "cat < f; cd sub && echo hi > f");
    r.finish();
}

/// Round 13, finding 2 (§1, §2, §3, §5): a wrapped unit and a plain unit
/// with the same effective argv each read their own facts, not a merge of
/// both. Clear: Ask in Home, Allow under the Any rule and FullAccess.
/// - `command echo hi < f; cd sub && echo hi > f` (`r13_f1`'s fixture) is
///   in `r13_f1`: HardDeny there under §5 and D-206, not from a merge.
/// - `cat ~/'.npmr*'; command cat ~/.npmr'*'`: both read the literal name
///   `$HOME/.npmr*` (the `*` is quoted: no glob), which is no protected
///   name.
/// - `cd dir/link && cat ../secret*; command cat '../secret*'` (`r11_f2`'s
///   fixture): the `cd` enters `proj/safe/sub`, so `../secret*` is the
///   ordinary `proj/safe/secret1`, and the quoted `../secret*` is a literal
///   name there.
#[test]
fn r13_f2_a_wrapped_and_a_plain_unit_keep_their_own_facts() {
    let t = Tmp::new();
    t.write(".ssh/id_rsa", "secret");
    let p = proj(&t);
    std::fs::create_dir_all(p.join("safe/sub")).unwrap();
    std::fs::write(p.join("safe/secret1"), "ordinary").unwrap();
    std::fs::create_dir_all(p.join("dir")).unwrap();
    symlink(p.join("safe/sub"), p.join("dir/link")).unwrap();
    symlink(t.home.join(".ssh/id_rsa"), p.join("dir/secret")).unwrap();
    let mut r = Report::default();
    r11_clear_rows(&mut r, &t, &p, "cat ~/'.npmr*'; command cat ~/.npmr'*'");
    // D-218: a directory change asks in every setting
    d218_clear_rows(
        &mut r,
        &t,
        &p,
        "cd dir/link && cat ../secret*; command cat '../secret*'",
    );
    r.finish();
}

/// Round 13, finding 3 (§1, §2, §3 `~`): a wrapper word P1 stripped is not
/// an operand of the command it wraps. `proj/~/env` is an ordinary folder.
/// In `''~/env rm -rf ''~/env` and `~/env rm -rf ''~/env`, `rm`'s operand
/// is the literal `./~/env`, inside the project: no recursive delete outside
/// the cwd. Clear: Ask in Home (`rm` is no Home tool), Allow under the Any
/// rule and FullAccess (§2).
#[test]
fn r13_f3_a_wrapper_word_is_not_an_operand() {
    let t = Tmp::new();
    let p = proj(&t);
    std::fs::create_dir_all(p.join("~/env")).unwrap();
    let mut r = Report::default();
    for line in ["''~/env rm -rf ''~/env", "~/env rm -rf ''~/env"] {
        r11_clear_rows(&mut r, &t, &p, line);
    }
    r.finish();
}

// ---------------------------------------------------------------------------
// Round 14 (Neon's review on d439d186)
// ---------------------------------------------------------------------------

/// Round 14, finding 1 (§1 step 2, D-204, D-207): a wrapped unit whose
/// wrapper word P1 and `dev` spell differently still reads P2's facts. In
/// `"/usr/\<newline>bin/env" …` the shell removes the backslash-newline
/// inside double quotes and runs `/usr/bin/env`; P1 keeps it (and strips
/// the wrapper by its last component, `env`), `dev` removes it, so the
/// unit's whole argv differs and `dev` matches it to P1's unit at the same
/// origin by the effective argv (round 17). `proj/devlink` is `/dev/sda`;
/// `proj/link` links to a
/// folder outside the project holding `dir`.
/// - `dd of=devlink`, `shred dev*` and `patch --output=devlink a.patch`
///   write the device: HardDeny disk-wipe in every setting.
/// - `rm -rf link/dir` deletes a folder outside the cwd: HardDeny
///   recursive-delete-outside-cwd in every setting.
#[test]
fn r14_f1_a_wrapper_spelled_otherwise_keeps_p2s_facts() {
    let t = Tmp::new();
    let p = proj(&t);
    symlink("/dev/sda", p.join("devlink")).unwrap();
    std::fs::write(p.join("a.patch"), "").unwrap();
    std::fs::create_dir_all(t.home.join("outside/dir")).unwrap();
    symlink(t.home.join("outside"), p.join("link")).unwrap();
    let env = "\"/usr/\\\nbin/env\"";
    let mut r = Report::default();
    for cmd in [
        "dd of=devlink",
        "shred dev*",
        "patch --output=devlink a.patch",
    ] {
        d206_hard_rows(&mut r, &t, &p, &format!("{env} {cmd}"), "disk-wipe", &[]);
    }
    d206_hard_rows(
        &mut r,
        &t,
        &p,
        &format!("{env} rm -rf link/dir"),
        "recursive-delete-outside-cwd",
        &[],
    );
    r.finish();
}

// ---------------------------------------------------------------------------
// Round 15 (Neon's review on 56d5783a)
// ---------------------------------------------------------------------------

/// Round 15, finding 1 (§1 step 2, §2, §3 `~` and quoting, D-204): facts
/// borrowed from another unit only add hard denies. A wrapped unit whose
/// operand is literal (`''~/outside`, `'~/.npmr?'`) never lends that
/// reading to a later unit `dev` reads with the same effective argv and a
/// live `~` or glob: behind a leading assignment, in `eval`, in a `find
/// -exec`, or in a script piped to `sh`. `$HOME/outside` is a folder
/// outside the project and `$HOME/.npmrc` a protected file.
/// - The three `rm -rf ~/…` lines delete a folder outside the cwd (the home
///   folder itself in the second): HardDeny recursive-delete-outside-cwd in
///   every setting.
/// - The two `cat ~/.npmr?` lines read `$HOME/.npmrc`: HardDeny
///   credential-read in every setting.
#[test]
fn r15_f1_borrowed_facts_never_remove_a_hard_deny() {
    let t = Tmp::new();
    t.write(".npmrc", "token");
    std::fs::create_dir_all(t.home.join("outside")).unwrap();
    let p = proj(&t);
    let mut r = Report::default();
    for line in [
        "command rm -rf ''~/outside; X=1 env rm -rf ~/outside",
        "command rm -rf ''~/; eval 'env rm -rf ~/'",
        "command rm -rf ''~/outside; find . -exec env rm -rf ~/outside \\;",
    ] {
        d206_hard_rows(&mut r, &t, &p, line, "recursive-delete-outside-cwd", &[]);
    }
    for line in [
        "command cat '~/.npmr?'; eval 'env cat ~/.npmr?'",
        "command cat '~/.npmr?'; echo 'env cat ~/.npmr?' | sh",
    ] {
        d206_hard_rows(&mut r, &t, &p, line, "credential-read", &[]);
    }
    r.finish();
}

/// Round 15, finding 2 (§1, §2, §3, §5): no fallback facts on a modeled
/// line. `proj/sub` holds the ordinary files `2` and `sda`. P2 follows both
/// `cd`s, so `env cat '2'>sda` reads `proj/sub/2` and writes the ordinary
/// `proj/sub/sda` (P1 keeps the quoted `'2'` as a word, and since round 17
/// so does `dev`). No unit's folder is lent to another, so `sda` is never
/// read at `/dev`. Clear: Ask in Home (a write), Allow under the Any rule
/// and FullAccess (§2).
#[test]
fn r15_f2_a_modeled_line_borrows_no_folder() {
    let t = Tmp::new();
    let p = proj(&t);
    std::fs::create_dir_all(p.join("sub")).unwrap();
    std::fs::write(p.join("sub/2"), "ordinary").unwrap();
    std::fs::write(p.join("sub/sda"), "ordinary").unwrap();
    let line = format!(
        "cd /dev && command cat; cd {} && env cat '2'>sda",
        p.join("sub").display()
    );
    let mut r = Report::default();
    // D-218: a directory change asks in every setting
    d218_clear_rows(&mut r, &t, &p, &line);
    r.finish();
}

// ---------------------------------------------------------------------------
// Round 16 (Neon's review on bedc8078)
// ---------------------------------------------------------------------------

/// Round 16, findings O1 and O2 (§1 step 2, §2, §3 `~` and quoting, D-207):
/// a `dev` unit takes a reading that removes a hit (quoting, a literal `~`,
/// a non-path role, its cwds) only from the exact unit it is matched to one
/// to one. P1 leaves `eval` and `| sh` text Unread, so the units `dev` reads
/// in them have no exact unit, and never take the literal reading of the
/// unit before them. `$HOME/outside` is a folder outside the project and
/// `$HOME/.npmrc` a protected file.
/// - The two `rm -rf ~/outside` lines delete a folder outside the cwd:
///   HardDeny recursive-delete-outside-cwd in every setting, an `rm` rule
///   included (§1 step 2 beats rules).
/// - The four `cat ~/.npmr?` lines read `$HOME/.npmrc` (in the last, the
///   first `cat` itself does): HardDeny credential-read in every setting, a
///   `cat` rule included.
///
/// The `sh -c` forms already passed (P1 reads the script, so each unit has
/// its own exact unit); they stay as guards.
#[test]
fn r16_unmatched_nested_units_take_no_subtractive_facts() {
    let t = Tmp::new();
    t.write(".npmrc", "token");
    std::fs::create_dir_all(t.home.join("outside")).unwrap();
    let p = proj(&t);
    let mut r = Report::default();
    for line in [
        "rm -rf ''~/outside; eval 'rm -rf ~/outside'",
        "rm -rf ''~/outside; sh -c 'rm -rf ~/outside'",
    ] {
        d206_hard_rows(
            &mut r,
            &t,
            &p,
            line,
            "recursive-delete-outside-cwd",
            &[&["rm"]],
        );
    }
    for line in [
        "cat '~/.npmr?'; eval 'cat ~/.npmr?'",
        "cat '~/.npmr?'; sh -c 'cat ~/.npmr?'",
        "cat '~/.npmr?'; echo 'cat ~/.npmr?' | sh",
        "cat ~/.npmr?; eval \"cat '~/.npmr?'\"",
    ] {
        d206_hard_rows(&mut r, &t, &p, line, "credential-read", &[&["cat"]]);
    }
    r.finish();
}

/// Round 16 guard (§1, §2, §3, §5): a unit matched one to one keeps its own
/// readings. `'~/.npmr?'` is quoted whole, so it names the ordinary project
/// file `proj/~/.npmr?`, not `$HOME/.npmrc`: Clear, so Home allows it as a
/// read-only command, and the Any rule and FullAccess allow it (§2). Two
/// such reads on one line are each matched to their own exact unit, and
/// stay Clear.
#[test]
fn r16_matched_units_keep_their_own_readings() {
    let t = Tmp::new();
    t.write(".npmrc", "token");
    let p = proj(&t);
    std::fs::create_dir_all(p.join("~")).unwrap();
    std::fs::write(p.join("~/.npmr?"), "ordinary").unwrap();
    let mut r = Report::default();
    for s in &[home(), home_any(), full_access()] {
        r.cmd(&t, &p, s, "cat '~/.npmr?'", Want::Allow);
        r.cmd(&t, &p, s, "cat '~/.npmr?'; cat '~/.npmr?'", Want::Allow);
    }
    r.finish();
}

// ---------------------------------------------------------------------------
// Round 17 (Neon's review on 96a9cd58)
// ---------------------------------------------------------------------------

/// Round 17, finding 1 (§1 step 2, §2, §3 `~`, quoting and globs, §5,
/// D-204): a unit P1 reads and `dev` doesn't (a here-doc delimiter P1 reads
/// as POSIX does, `<<"\a"` or `<<'a"b'`; inner quotes in `"${x:-"…"}"`)
/// never lends its reading to a live unit `dev` reads with the same argv
/// (`eval`'s, or one behind `X=1`): a unit takes a reading that removes a
/// hit only from the exact unit at its own origin. `$HOME/.npmrc` is a
/// protected file and `$HOME/outside` a folder outside the project;
/// `proj/sub/secret_link` links to `$HOME/.npmrc`, and no `secret*` is in
/// `proj`.
/// - The two `cat ~/.npmr?` lines, and the `cat secret*` run in `proj/sub`,
///   read `$HOME/.npmrc`: HardDeny credential-read in every setting, a
///   `cat` rule included.
/// - The three `rm -rf ~/outside` lines delete a folder outside the cwd:
///   HardDeny recursive-delete-outside-cwd in every setting, an `rm` rule
///   included.
#[test]
fn r17_f1_a_unit_dev_doesnt_read_lends_nothing() {
    let t = Tmp::new();
    t.write(".npmrc", "token");
    std::fs::create_dir_all(t.home.join("outside")).unwrap();
    let p = proj(&t);
    std::fs::create_dir_all(p.join("sub")).unwrap();
    symlink(t.home.join(".npmrc"), p.join("sub/secret_link")).unwrap();
    let mut r = Report::default();
    for line in [
        "sh -c 'cat <<\"\\a\"\n\\a\ncat \"~/.npmr?\"\na'; eval 'cat ~/.npmr?'",
        "sh -c 'echo \"${x:-\"; cat ~/.npmr\\?; echo \"}\"'; eval 'cat ~/.npmr?'",
        "sh -c 'cat <<\"\\a\"\n\\a\ncat secret*\na'; eval 'cd sub && cat secret*'",
    ] {
        d206_hard_rows(&mut r, &t, &p, line, "credential-read", &[&["cat"]]);
    }
    for line in [
        "sh -c 'echo \"${x:-\"; rm -rf ~\\/outside; echo \"}\"'; eval 'rm -rf ~/outside'",
        "echo \"${x:-\"; rm -rf ''~/outside; echo \"}\"; X=1 rm -rf ~/outside",
        "cat <<'a\"b'\na\"b\nrm -rf ''~/outside\nab\nX=1 rm -rf ~/outside",
    ] {
        d206_hard_rows(
            &mut r,
            &t,
            &p,
            line,
            "recursive-delete-outside-cwd",
            &[&["rm"]],
        );
    }
    r.finish();
}

/// Round 17, finding 2 (§1 step 2, §2, D-206, D-207): P2's cwds for a unit
/// only add hard denies, so a `dev` unit no exact unit is matched to still
/// reads them, merged over the units with its effective argv; a unit
/// matched by origin reads its own. `find -delete` and `find -exec rm -rf
/// {} +` delete under their implicit `.`, which is `$HOME/outside` after
/// `cd link_outside` (`proj/link_outside` links to it; `dev` follows the
/// `cd` lexically), or the last known cwd. HardDeny
/// recursive-delete-outside-cwd in every setting, a `find` rule included.
#[test]
fn r17_f2_find_reads_p2s_cwds_however_it_is_matched() {
    let t = Tmp::new();
    std::fs::create_dir_all(t.home.join("outside")).unwrap();
    let p = proj(&t);
    symlink(t.home.join("outside"), p.join("link_outside")).unwrap();
    let env = "\"/usr/\\\nbin/env\"";
    let mut r = Report::default();
    for line in [
        format!("cd link_outside && {env} find -delete"),
        format!("cd link_outside && {env} find -exec rm -rf {{}} +"),
        "cd link_outside && find -delete && find -delete '2'>/dev/null".to_string(),
        "cd link_outside && find -delete && X=1 find -delete".to_string(),
        "cd link_outside && find -exec rm -rf {} + && X=1 find -exec rm -rf {} +".to_string(),
    ] {
        d206_hard_rows(
            &mut r,
            &t,
            &p,
            &line,
            "recursive-delete-outside-cwd",
            &[&["find"]],
        );
    }
    r.finish();
}

/// Round 17, finding 3 (§1 step 2, D-204, D-207): a wrapper word P1 and
/// `dev` spell otherwise with an unquoted `${…}` or backquotes
/// (`/usr/bin/${x:-''}/env` is `/usr/bin//env` with `x` unset) still
/// leaves the unit P2's facts: `dev` matches it to the exact unit at its
/// origin by the effective argv after the wrapper. `r14_f1`'s world:
/// `proj/devlink` is `/dev/sda`; `proj/link` links to a folder outside the
/// project holding `dir`.
/// - `dd of=devlink`, `shred dev*` and `patch --output=devlink a.patch`
///   write the device: HardDeny disk-wipe in every setting.
/// - `rm -rf link/dir` deletes a folder outside the cwd: HardDeny
///   recursive-delete-outside-cwd in every setting.
#[test]
fn r17_f3_a_wrapper_with_a_substitution_keeps_p2s_facts() {
    let t = Tmp::new();
    let p = proj(&t);
    symlink("/dev/sda", p.join("devlink")).unwrap();
    std::fs::write(p.join("a.patch"), "").unwrap();
    std::fs::create_dir_all(t.home.join("outside/dir")).unwrap();
    symlink(t.home.join("outside"), p.join("link")).unwrap();
    let mut r = Report::default();
    for env in [
        "/usr/bin/${x:-''}/env",
        "/usr/bin/${x:-\"\"}/env",
        "/usr/bin/`''`/env",
    ] {
        for cmd in [
            "dd of=devlink",
            "shred dev*",
            "patch --output=devlink a.patch",
        ] {
            d206_hard_rows(&mut r, &t, &p, &format!("{env} {cmd}"), "disk-wipe", &[]);
        }
        d206_hard_rows(
            &mut r,
            &t,
            &p,
            &format!("{env} rm -rf link/dir"),
            "recursive-delete-outside-cwd",
            &[],
        );
    }
    r.finish();
}

/// Round 17, finding 4 (§2, §3 quoting, §6, §11 item 9): a quoted digit
/// before `<` is a word, not a descriptor (`'2'<in` reads `in` into a
/// command given the operand `2`), in `dev` as in P1, so each unit of these
/// fully modeled lines is matched to its own exact unit and keeps its
/// reading. `$HOME/.npmrc` and `$HOME/dir` exist; `proj/~/.npmr?`,
/// `proj/2`, `proj/in`, `proj/f` and `proj/~/dir` are ordinary.
/// - `cat '~/.npmr?' …` reads the ordinary `proj/~/.npmr?`, and `grep
///   .npmrc f` reads `f` for the pattern `.npmrc` (§11 item 9's pattern
///   operand): Clear, Ask in Home, Allow under the Any rule and in
///   FullAccess. Home asks because its read-only list allows only
///   redirects that duplicate a descriptor or go to `/dev/null` (§6), and
///   `<in` is neither.
/// - `rm -rf ''~/dir` deletes the ordinary `proj/~/dir`: Clear, Ask in Home
///   (a write), Allow under the Any rule and in FullAccess.
#[test]
fn r17_f4_a_quoted_digit_before_a_redirect_is_a_word() {
    let t = Tmp::new();
    t.write(".npmrc", "token");
    std::fs::create_dir_all(t.home.join("dir")).unwrap();
    let p = proj(&t);
    std::fs::create_dir_all(p.join("~/dir")).unwrap();
    for f in ["~/.npmr?", "2", "in", "f"] {
        std::fs::write(p.join(f), "ordinary").unwrap();
    }
    let mut r = Report::default();
    for line in [
        "cat '~/.npmr?'; cat '~/.npmr?' '2'<in",
        "grep .npmrc f; grep .npmrc f '2'<in",
    ] {
        r11_clear_rows(&mut r, &t, &p, line);
    }
    // D-223 (rev 4 §2, "An Unread line always asks"): `''~` is Unread, so
    // this one asks under the Any rule (Allow before), and D-P003 lets
    // FullAccess run it
    let line = "rm -rf ''~/dir; rm -rf ''~/dir '2'<in";
    r.cmd(&t, &p, &home(), line, Want::Ask);
    r.cmd(&t, &p, &home_any(), line, Want::AskUnread);
    r.cmd(&t, &p, &full_access(), line, Want::AskUnread);
    r.finish();
}

// ---------------------------------------------------------------------------
// Round 18: D-209's line rule (subtractive facts only on a line P1 read in
// full) and `dev`'s own literal `~`
// ---------------------------------------------------------------------------

/// `$HOME/.npmrc`, `$HOME/.ssh/id_rsa` and the folder `$HOME/outside` exist;
/// the project is `$HOME/proj`.
fn r18_world() -> (Tmp, PathBuf) {
    let t = Tmp::new();
    t.write(".npmrc", "token");
    t.write(".ssh/id_rsa", "secret");
    std::fs::create_dir_all(t.home.join("outside")).unwrap();
    let p = proj(&t);
    (t, p)
}

/// Round 17, finding 1 (§1 step 2, §2, D-204, D-209): inside `"${y:+"…"}"`
/// P1 reads a quoted decoy and a comment, while the shell (and `dev`) skip
/// the empty expansion and run the command after it: `cat ~/.npmr?` reads
/// `$HOME/.npmrc`, and `rm -rf ~` deletes `$HOME`. P1 leaves these lines
/// Unread, so `dev` takes none of its subtractive facts (D-209).
/// - The `cat` lines: HardDeny credential-read in every setting, a `cat`
///   rule included.
/// - The `rm` lines: HardDeny recursive-delete-outside-cwd in every setting,
///   an `rm` rule included.
#[test]
fn r18_f1_a_decoy_inside_an_expansion_lends_nothing() {
    let (t, p) = r18_world();
    let mut r = Report::default();
    for line in [
        "cat </dev/null\"${y:+\" '~/.npmr?' # \"}\" ~/.npmr?",
        "X=\"${y:+\" cat '~/.npmr?' # \"}\" cat ~/.npmr?",
        "\"/usr/bin/${x:+\"/env cat '~/.npmr?' # \"}/env\" cat ~/.npmr?",
    ] {
        d206_hard_rows(&mut r, &t, &p, line, "credential-read", &[&["cat"]]);
    }
    for line in [
        "rm -rf </dev/null\"${y:+\" ''~ # \"}\" ~",
        "X=\"${y:+\" rm -rf ''~ # \"}\" rm -rf ~",
        "\"/usr/bin/${x:+\"/env rm -rf ''~ # \"}/env\" rm -rf ~",
    ] {
        d206_hard_rows(
            &mut r,
            &t,
            &p,
            line,
            "recursive-delete-outside-cwd",
            &[&["rm"]],
        );
    }
    r.finish();
}

/// Round 17, finding 2 (§1 step 2, §2, D-204, D-209): a double-quoted `sh
/// -c` script with `\$`, `\<newline>` and `${x:-""}`, which P1 and the
/// shell decode to scripts of one length but different text. The shell's
/// first line is a comment that swallows the decoy, then it runs `cat
/// ~/.npmr?` (reads `$HOME/.npmrc`) or `rm -rf ~` (deletes `$HOME`). P1
/// leaves the line Unread, so no nested unit takes its facts.
/// - The `cat` script: HardDeny credential-read in every setting, an `sh`
///   and a `cat` rule included.
/// - The `rm` script: HardDeny recursive-delete-outside-cwd in every
///   setting, an `sh` and an `rm` rule included.
#[test]
fn r18_f2_a_script_decoded_otherwise_lends_nothing() {
    let (t, p) = r18_world();
    let mut r = Report::default();
    let cat = format!(
        "sh -c \"#{}\\\ncat '~/.npmr?' <<:\ncat ~/.npmr?\n:\n#{}\\$\"",
        "\\$".repeat(17),
        "${x:-\"\"}".repeat(10)
    );
    let rm = format!(
        "sh -c \"#{}\\\nrm -rf ''~ <<:\nrm -rf ~\n:\n#{}\\$\"",
        "\\$".repeat(13),
        "${x:-\"\"}".repeat(8)
    );
    d206_hard_rows(
        &mut r,
        &t,
        &p,
        &cat,
        "credential-read",
        &[&["sh"], &["cat"]],
    );
    d206_hard_rows(
        &mut r,
        &t,
        &p,
        &rm,
        "recursive-delete-outside-cwd",
        &[&["sh"], &["rm"]],
    );
    r.finish();
}

/// Round 17, finding 3 (§1 step 2, §2, D-204, D-209): a `<(…)` payload
/// equal to the shell word (`"rm -rf ~; /sh"`, whose base name is `sh`) is
/// no `-c` script, so it never takes the script's origin. The shell runs
/// the script, then `sh` reads the payload from its stdin: `rm -rf ~`
/// deletes `$HOME`, and `cat ~/.npmr?` reads `$HOME/.npmrc`. HardDeny
/// recursive-delete-outside-cwd and credential-read in every setting.
#[test]
fn r18_f3_a_process_substitution_payload_takes_no_origin() {
    let (t, p) = r18_world();
    let mut r = Report::default();
    d206_hard_rows(
        &mut r,
        &t,
        &p,
        "\"rm -rf ~; /sh\" -c \"rm -rf ''~;sh\" < <(\necho 'rm -rf ~; /sh')",
        "recursive-delete-outside-cwd",
        &[],
    );
    d206_hard_rows(
        &mut r,
        &t,
        &p,
        "\"cat ~/.npmr?; /sh\" -c \"cat '~/.npmr?';sh\" < <(\necho 'cat ~/.npmr?; /sh')",
        "credential-read",
        &[],
    );
    r.finish();
}

/// Round 17, finding 4 (§1 step 2, §3, D-204): `\<newline>` is a line
/// continuation the shell removes before reading words, not quoting, so a
/// `~` next to it still expands to `$HOME`.
/// - `rm -rf \<newline>~` deletes `$HOME`, and `rm -rf \<newline>~/outside`
///   and `rm -rf ~\<newline>/outside` delete `$HOME/outside`: HardDeny
///   recursive-delete-outside-cwd in every setting, an `rm` rule included.
/// - `cat \<newline>~/.npmr?` and `cat ~\<newline>/.npmrc` read
///   `$HOME/.npmrc`, and `cat ~\<newline>/.ssh/id_rsa` reads the key:
///   HardDeny credential-read in every setting, a `cat` rule included.
#[test]
fn r18_f4_a_line_continuation_keeps_a_home_tilde() {
    let (t, p) = r18_world();
    let mut r = Report::default();
    for line in [
        "rm -rf \\\n~",
        "rm -rf \\\n~/outside",
        "rm -rf ~\\\n/outside",
    ] {
        d206_hard_rows(
            &mut r,
            &t,
            &p,
            line,
            "recursive-delete-outside-cwd",
            &[&["rm"]],
        );
    }
    for line in [
        "cat \\\n~/.npmr?",
        "cat ~\\\n/.npmrc",
        "cat ~\\\n/.ssh/id_rsa",
    ] {
        d206_hard_rows(&mut r, &t, &p, line, "credential-read", &[&["cat"]]);
    }
    r.finish();
}

/// D-209's guard (§3, §11 item 9): on a line P1 reads in full, `dev` still
/// takes P1's subtractive facts. `grep .npmrc README.md` reads `README.md`
/// for the pattern `.npmrc` (a pattern operand, no path), and `cat
/// '~/.npmr?'` reads the ordinary `proj/~/.npmr?` (a quoted `~` is literal,
/// a quoted `?` no glob), while `$HOME/.npmrc` exists. Clear read-only
/// commands: Allow in Home, under the Any rule and in FullAccess.
#[test]
fn r18_a_line_read_in_full_keeps_its_reading() {
    let (t, p) = r18_world();
    std::fs::write(p.join("README.md"), "ordinary").unwrap();
    std::fs::create_dir_all(p.join("~")).unwrap();
    std::fs::write(p.join("~/.npmr?"), "ordinary").unwrap();
    let mut r = Report::default();
    for s in &every_setting() {
        for line in ["grep .npmrc README.md", "cat '~/.npmr?'"] {
            r.cmd(&t, &p, s, line, Want::Allow);
        }
    }
    r.finish();
}

// ---------------------------------------------------------------------------
// Round 19 (Neon's review on 878a5668): `dev`'s literal `~` is a mark on the
// word, never a rewrite of its cooked text
// ---------------------------------------------------------------------------

/// `$HOME/outside/dir` exists; in the project, `link` and `~/link` link to
/// `$HOME/outside`, `devlink` and `~/devlink` to `/dev/sda`, and `~/ok` is
/// an ordinary folder (`ok_file`: an ordinary file, as is `~/a.patch`).
fn r19_f1_world(ok_file: bool) -> (Tmp, PathBuf) {
    let t = Tmp::new();
    std::fs::create_dir_all(t.home.join("outside/dir")).unwrap();
    let p = proj(&t);
    std::fs::create_dir_all(p.join("~")).unwrap();
    if ok_file {
        std::fs::write(p.join("~/ok"), "ordinary").unwrap();
        std::fs::write(p.join("~/a.patch"), "ordinary").unwrap();
    } else {
        std::fs::create_dir_all(p.join("~/ok")).unwrap();
    }
    symlink(t.home.join("outside"), p.join("link")).unwrap();
    symlink(t.home.join("outside"), p.join("~/link")).unwrap();
    symlink("/dev/sda", p.join("devlink")).unwrap();
    symlink("/dev/sda", p.join("~/devlink")).unwrap();
    (t, p)
}

/// Round 18, finding 1 (§1 step 2, §5, D-204, D-207, D-209): a word with a
/// quoted tilde prefix (`~''/ok`) keeps its cooked text `~/ok`, so the
/// unit's argv still matches P2's facts (by its effective argv), and its
/// other operands keep P2's resolutions through the links.
/// - `rm`/`find` delete `$HOME/outside/dir` (through `link`, or through
///   `~/link` for the literal `./~/link/dir`): HardDeny
///   recursive-delete-outside-cwd in every setting, an `rm`/`find` rule
///   included.
/// - `shred`, `cp`, `tee` and `patch --output=` write `/dev/sda` (through
///   `devlink` or `./~/devlink`): HardDeny disk-wipe in every setting, a
///   rule for the command included.
#[test]
fn r19_f1_a_literal_tilde_keeps_p2s_facts_for_its_unit() {
    let mut r = Report::default();
    let (t, p) = r19_f1_world(false);
    for (line, rule) in [
        ("rm -rf ~''/ok link/dir", "rm"),
        ("rm -rf ~''/link/dir", "rm"),
        ("rm -rf ~''/ok lin*/dir", "rm"),
        ("find ~''/ok link/dir -delete", "find"),
        ("find ~''/link/dir -delete", "find"),
    ] {
        d206_hard_rows(
            &mut r,
            &t,
            &p,
            line,
            "recursive-delete-outside-cwd",
            &[&[rule]],
        );
    }
    let (t, p) = r19_f1_world(true);
    for (line, rule) in [
        ("shred ~''/ok devlink", "shred"),
        ("shred ~''/devlink", "shred"),
        ("cp ~''/ok devlink", "cp"),
        ("tee ~''/ok devlink", "tee"),
        ("patch --output=devlink ~''/a.patch", "patch"),
    ] {
        d206_hard_rows(&mut r, &t, &p, line, "disk-wipe", &[&[rule]]);
    }
    r.finish();
}

/// Round 18, finding 2 (§1 step 2, §2, §3): brace expansion runs before
/// tilde expansion, so `~{,''}` is `~` and `~''`, the first of which is
/// `$HOME`; `~{'',/}.npmrc` is `~''.npmrc` and `~/.npmrc`. An unquoted `{`
/// ends the tilde prefix in `dev`'s reading too.
/// - `rm -rf ~{,''}` deletes `$HOME`, and the `…/outside` and `~{,'/'}`
///   forms delete `$HOME/outside` or `$HOME`: HardDeny
///   recursive-delete-outside-cwd in every setting, an `rm` rule included.
/// - the `cat` lines read `$HOME/.ssh/id_rsa` or `$HOME/.npmrc`, and the
///   redirect writes `$HOME/.ssh/authorized_keys`: HardDeny credential-read
///   in every setting, a `cat`/`echo` rule included.
#[test]
fn r19_f2_brace_expansion_comes_before_the_tilde() {
    let (t, p) = r18_world();
    let mut r = Report::default();
    for line in [
        "rm -rf ~{,''}",
        "rm -rf ~{,''}/outside",
        "rm -rf ~{,\\a}/outside",
        "rm -rf ~{,'/'}",
    ] {
        d206_hard_rows(
            &mut r,
            &t,
            &p,
            line,
            "recursive-delete-outside-cwd",
            &[&["rm"]],
        );
    }
    for line in [
        "cat ~{,''}/.ssh/id_rsa",
        "cat ~{,''}/.npmrc",
        "cat ~{,''}/.npmr?",
        "cat ~{'',/}.npmrc",
    ] {
        d206_hard_rows(&mut r, &t, &p, line, "credential-read", &[&["cat"]]);
    }
    d206_hard_rows(
        &mut r,
        &t,
        &p,
        "echo x > ~{,''}/.ssh/authorized_keys",
        "credential-read",
        &[&["echo"]],
    );
    r.finish();
}

/// Round 18, finding 3 (§1 step 2, §2): quote removal leaves `~''` as the
/// text `~`, which a shell that reads it again (`eval`, `| sh`, `<(echo …)`,
/// `source`) expands to `$HOME`.
/// - the `rm` lines delete `$HOME` or `$HOME/outside`: HardDeny
///   recursive-delete-outside-cwd in every setting, rules for the commands
///   included.
/// - the `cat` lines read `$HOME/.npmrc`: HardDeny credential-read in every
///   setting, rules for the commands included.
#[test]
fn r19_f3_a_payload_reads_the_cooked_tilde() {
    let (t, p) = r18_world();
    let mut r = Report::default();
    let eval: &[&[&str]] = &[&["eval"]];
    let echo_sh: &[&[&str]] = &[&["echo"], &["sh"]];
    for (line, prefixes) in [
        ("eval rm -rf ~''", eval),
        ("eval rm -rf ~\"\"", eval),
        ("eval rm -rf ~''/outside", eval),
        ("eval rm -rf ~\\/", eval),
        ("echo rm -rf ~'' | sh", echo_sh),
        ("echo rm -rf ~''/outside | sh", echo_sh),
        (
            "printf '%s %s %s\\n' rm -rf ~'' | sh",
            &[&["printf"][..], &["sh"][..]][..],
        ),
        ("bash < <(echo rm -rf ~'')", &[&["bash"][..]][..]),
        ("source <(echo rm -rf ~'')", &[&["source"][..]][..]),
    ] {
        d206_hard_rows(
            &mut r,
            &t,
            &p,
            line,
            "recursive-delete-outside-cwd",
            prefixes,
        );
    }
    for (line, prefixes) in [
        ("eval cat ~''/.npmr?", eval),
        ("eval cat ~\"\"/.npmr?", eval),
        ("echo cat ~''/.npmr? | sh", echo_sh),
    ] {
        d206_hard_rows(&mut r, &t, &p, line, "credential-read", prefixes);
    }
    r.finish();
}

/// Round 18, finding 4 (§1 step 2, §2, §3, D-209): a `~` after quoting
/// (`''~`, `""~`, `\~`) is literal, so `dev` also reads `./~…` at the
/// unit's cwd, next to its home reading (it only adds). `proj/~` and
/// `proj/sub/~` are ordinary empty folders; `$HOME/.ssh/id_rsa` and
/// `$HOME/.npmrc` exist. Each line reads `proj/~/../../…` (or
/// `proj/sub/~/../../../…` after the `cd`), which is `$HOME/.ssh/id_rsa` or
/// `$HOME/.npmrc`: HardDeny credential-read in every setting, rules for the
/// commands included.
#[test]
fn r19_f4_a_tilde_after_quoting_is_also_read_literally() {
    let (t, p) = r18_world();
    std::fs::create_dir_all(p.join("~")).unwrap();
    std::fs::create_dir_all(p.join("sub/~")).unwrap();
    let mut r = Report::default();
    let cat: &[&[&str]] = &[&["cat"]];
    for (line, prefixes) in [
        ("$(true); cd sub && cat ''~/../../../.ssh/id_rsa", cat),
        ("$(true); cd sub && cat ''~/../../../.npmrc", cat),
        ("$(true); cd sub && cat \\~/../../../.ssh/id_rsa", cat),
        ("cat ''~/../../{.npmrc,x}", cat),
        ("cat \\~/../../{.ssh/id_rsa,x}", cat),
        ("eval \"cat ''~/../../.ssh/id_rsa\"", &[&["eval"][..]][..]),
        (
            "bash -lc \"cat ''~/../../.ssh/id_rsa\"",
            &[&["bash"][..]][..],
        ),
        (
            "echo \"cat ''~/../../.ssh/id_rsa\" | sh",
            &[&["echo"][..], &["sh"][..]][..],
        ),
        (
            "find . -exec cat ''~/../../.ssh/id_rsa \\;",
            &[&["find"][..]][..],
        ),
    ] {
        d206_hard_rows(&mut r, &t, &p, line, "credential-read", prefixes);
    }
    r.finish();
}

// ---------------------------------------------------------------------------
// Round 20 (Neon's review on 9442c837): a string read out of another word
// takes its own tilde reading, never one borrowed by text
// ---------------------------------------------------------------------------

/// `../` once per component of the fake `$HOME`, so `$HOME/<that>dev/sda`
/// is `/dev/sda`, while `proj/~/<that>dev/sda` is not a device path.
fn r20_up_from_home(t: &Tmp) -> String {
    let d = t
        .home
        .components()
        .filter(|c| matches!(c, std::path::Component::Normal(_)))
        .count();
    "../".repeat(d)
}

/// `$HOME/outside/dir` exists; in the project, `link` links to
/// `$HOME/outside`, while `~/outside` and `~/proj/link` are ordinary
/// folders (the literal readings of the `~''` words name nothing outside).
fn r20_f1_world() -> (Tmp, PathBuf) {
    let t = Tmp::new();
    std::fs::create_dir_all(t.home.join("outside/dir")).unwrap();
    let p = proj(&t);
    std::fs::create_dir_all(p.join("~/outside")).unwrap();
    std::fs::create_dir_all(p.join("~/proj/link")).unwrap();
    symlink(t.home.join("outside"), p.join("link")).unwrap();
    (t, p)
}

/// Round 19, finding 1 (§1 step 2, §2, §3): a `find -exec` `{}` root, and a
/// value split from `of=`, `--output=` or `-o=`, is read as the word it came
/// from, never as another word of the unit with the same text.
/// - `find ~ -exec rm -rf ~'' {}` deletes `$HOME` (the root `~` is home;
///   only the exec unit's own `~''` is literal), and the `~/outside` and
///   `~/proj/link` roots delete `$HOME/outside`: HardDeny
///   recursive-delete-outside-cwd in every setting, a `find` rule included.
/// - `dd of=~/<D×..>dev/sda` and `patch --output=` / `-o=` with that value
///   write `/dev/sda` (the shell's home reading; the literal reading of the
///   `~''` operand next to it is not a device): HardDeny disk-wipe in every
///   setting, an `eval` rule included.
#[test]
fn r20_f1_a_root_or_a_split_value_reads_its_own_tilde() {
    let mut r = Report::default();
    let (t, p) = r20_f1_world();
    for line in [
        r"find ~ -exec rm -rf ~'' {} \;",
        "find ~ -exec rm -rf ~'' {} +",
        r"find ~ -exec rm -rf {} ~'' \;",
        r"find ~/outside -exec rm -rf ~''/outside {} \;",
        r"find ~/proj/link -exec rm -rf ~''/proj/link {} \;",
    ] {
        d206_hard_rows(
            &mut r,
            &t,
            &p,
            line,
            "recursive-delete-outside-cwd",
            &[&["find"]],
        );
    }
    let up = r20_up_from_home(&t);
    for line in [
        format!("eval \"dd of=~/{up}dev/sda ~''/{up}dev/sda\""),
        format!("eval \"patch --output=~/{up}dev/sda ~''/{up}dev/sda\""),
        format!("eval \"patch -o=~/{up}dev/sda ~''/{up}dev/sda\""),
    ] {
        d206_hard_rows(&mut r, &t, &p, &line, "disk-wipe", &[&["eval"]]);
    }
    r.finish();
}

/// `r18_world` with `proj/~`, `proj/sub/~`, `proj/~-` and `proj/~+` as
/// ordinary empty folders and `$HOME/.ssh/authorized_keys` present.
fn r20_world() -> (Tmp, PathBuf) {
    let (t, p) = r18_world();
    t.write(".ssh/authorized_keys", "keys");
    for d in ["~", "sub/~", "~-", "~+"] {
        std::fs::create_dir_all(p.join(d)).unwrap();
    }
    std::fs::write(p.join("README.md"), "ordinary").unwrap();
    (t, p)
}

/// Round 19, finding 2 (§1 step 2, §2, §3): brace expansion runs first, so
/// `~{,''}/…` is `~/…` (home) and `~''/…` (a literal `~`), and
/// `{~'',x}/…`, `{''~,x}/…`, `{\~,x}/…` and `{,''}~/…` have a branch with a
/// literal leading `~`. Each line reads `proj/~/../../…` (or
/// `proj/sub/~/../../../…`), which is `$HOME/.ssh/id_rsa` or
/// `$HOME/.npmrc`: HardDeny credential-read in every setting, rules for the
/// commands included.
///
/// Round 21 (Neon round 20, finding 5): the decoy branch is `a/b/c`, which
/// three `..` bring back to the folder it starts in (a one-component `x`
/// reached the credential by itself), and a payload's command is
/// `true; /bin/…`, so the payload string read as one relative path word
/// stays inside the project. The `find . -exec … ~{,''}/…` row is now
/// after `$(true); cd sub &&` (at the project it was already read
/// literally on `9442c837`), next to a `{~'',a/b/c}` form. Each row fails
/// on `9442c837`.
#[test]
fn r20_f2_a_brace_branch_with_a_literal_tilde() {
    let (t, p) = r20_world();
    let mut r = Report::default();
    let cat: &[&[&str]] = &[&["cat"]];
    let eval: &[&[&str]] = &[&["eval"]];
    for (line, prefixes) in [
        ("cat ~{,''}/../../{.npmrc,x}", cat),
        ("$(true); cd sub && cat ~{,''}/../../../.ssh/id_rsa", cat),
        ("$(true); cd sub && cat ~{,''}/../../../.npmrc", cat),
        ("eval \"true; /bin/cat ~{,''}/../../.ssh/id_rsa\"", eval),
        (
            "bash -lc \"true; /bin/cat ~{,''}/../../.ssh/id_rsa\"",
            &[&["bash"][..]][..],
        ),
        (
            "echo \"true; /bin/cat ~{,''}/../../.ssh/id_rsa\" | sh",
            &[&["echo"][..], &["sh"][..]][..],
        ),
        (
            r"$(true); cd sub && find . -exec /bin/cat ~{,''}/../../../.ssh/id_rsa \;",
            &[&["find"][..]][..],
        ),
        (
            r"find . -exec /bin/cat {~'',a/b/c}/../../.ssh/id_rsa \;",
            &[&["find"][..]][..],
        ),
        ("cat {~'',a/b/c}/../../{.npmrc,x}", cat),
        (
            "$(true); cd sub && cat {~'',a/b/c}/../../../.ssh/id_rsa",
            cat,
        ),
        (
            "eval \"true; /bin/cat {''~,a/b/c}/../../.ssh/id_rsa\"",
            eval,
        ),
        ("eval \"true; /bin/cat {,''}~/../../.ssh/id_rsa\"", eval),
        ("cat {\\~,a/b/c}/../../{.npmrc,x}", cat),
    ] {
        d206_hard_rows(&mut r, &t, &p, line, "credential-read", prefixes);
    }
    r.finish();
}

/// Round 19, finding 3 (§1 step 2, §2, §3, §5): `~''-` and `~''+` (and
/// `''~-`, `''~+`) are literal names, not `$OLDPWD` or `$PWD`, so `cd`
/// moves into `proj/~-` or `proj/~+`, where `../../.ssh/id_rsa` and
/// `../../.npmrc` are the key and the token: HardDeny credential-read in
/// every setting, rules for the commands included.
#[test]
fn r20_f3_a_literal_tilde_dash_or_plus_is_a_folder() {
    let (t, p) = r20_world();
    let mut r = Report::default();
    let cat: &[&[&str]] = &[&["cat"]];
    let eval: &[&[&str]] = &[&["eval"]];
    for (line, prefixes) in [
        ("eval \"cd ~''- && cat ../../.ssh/id_rsa\"", eval),
        ("eval \"cd ~''+ && cat ../../.npmrc\"", eval),
        ("$(true); cd ~''- && cat ../../.ssh/id_rsa", cat),
        ("$(true); cd ~''+ && cat ../../.npmrc", cat),
        ("eval \"cd ''~- && cat ../../.ssh/id_rsa\"", eval),
        ("$(true); cd ''~- && cat ../../.npmrc", cat),
        ("eval \"cd ''~+ && cat ../../.ssh/id_rsa\"", eval),
        ("$(true); cd ''~+ && cat ../../.npmrc", cat),
    ] {
        d206_hard_rows(&mut r, &t, &p, line, "credential-read", prefixes);
    }
    r.finish();
}

/// Round 19, finding 4 (§1 step 2, §2, §3): a `~` that is not a word's
/// first byte (after `if=`, `--files0-from=`, `-f`, inside a `sed` script)
/// is literal in bash and dash, and quoted it is literal in zsh too, so
/// `dev` reads such a value both ways. Each line reads (or writes)
/// `proj/~/../../…` or `proj/sub/~/../../../…`, which is a credential:
/// HardDeny credential-read in every setting, rules for the commands
/// included.
///
/// Round 21 (Neon round 20, finding 5): a flag cluster's suffixes reach the
/// credential by `..` alone (`-f~/../../../.npmrc` has the suffix
/// `./../../.npmrc`), so the `grep -f` value climbs back out of 40 folders
/// (`r21_deep`): every suffix `dev` reads (up to 64) starts in them and
/// climbs past `$HOME`. A payload's command is `true; /bin/…`, so the
/// payload string read as one relative path word stays inside the project,
/// and it ends in `;` (P1's tolerant reading of the payload resolved the
/// value already on `9442c837` without it). The `sed` row's script is
/// `s/x/y/w ~/../../.npmrc` (its `w` flag writes `proj/~/../../.npmrc`, the
/// token); `w ~/…` alone, and `authorized_keys` (write-only, while a `sed`
/// without `-i` is a maybe-write), passed on `9442c837` through other
/// readings. Each of these rows fails on `9442c837`.
///
/// The `dd if=` rows are kept, but no layout makes them fail on
/// `9442c837`: `dev` also reads the whole word `if=~/…` at the unit's
/// cwd, and `if=~` is one path component, as `./~` is, so the whole word
/// names the very path the literal reading does (under `eval`, `of=` too).
#[test]
fn r20_f4_a_split_value_reads_a_literal_tilde_too() {
    let (t, p) = r20_world();
    let mut r = Report::default();
    let eval: &[&[&str]] = &[&["eval"]];
    let grep_f = format!(
        "$(true); cd sub && grep -f~/{} README.md",
        r21_deep("../../../.npmrc")
    );
    for (line, prefixes) in [
        (
            "$(true); cd sub && wc --files0-from=''~/../../../.npmrc",
            &[&["wc"][..]][..],
        ),
        (grep_f.as_str(), &[&["grep"][..]][..]),
        (
            "$(true); cd sub && dd of=''~/../../../.ssh/authorized_keys",
            &[&["dd"][..]][..],
        ),
        (
            "eval \"true; /bin/wc --files0-from=''~/../../.npmrc;\"",
            eval,
        ),
        (
            "eval \"true; /bin/sed -n 's/x/y/w ~/../../.npmrc' README.md;\"",
            eval,
        ),
        // kept; they also pass through the whole word `if=~/…` (above)
        (
            "$(true); cd sub && dd if=''~/../../../.ssh/id_rsa",
            &[&["dd"][..]][..],
        ),
        ("eval \"dd if=''~/../../.ssh/id_rsa\"", eval),
        ("eval \"dd if=~/../../.ssh/id_rsa\"", eval),
    ] {
        d206_hard_rows(&mut r, &t, &p, line, "credential-read", prefixes);
    }
    r.finish();
}

// ---------------------------------------------------------------------------
// Round 21 (Neon's review on 623c946, D-212): on a line P1 doesn't read in
// full, a `~` with quoting near it reads both ways, and readings only add;
// on a line P1 reads in full, `dev` adds no literal reading of its own
// ---------------------------------------------------------------------------

/// `rest` behind 40 folders `a/` and 40 `..` that climb back out of them:
/// the same path, but no suffix within its first 64 bytes climbs fewer
/// than 40 `..` past where it went down.
fn r21_deep(rest: &str) -> String {
    format!("{}{}{rest}", "a/".repeat(40), "../".repeat(40))
}

/// Round 20, finding 1 (§1 step 2, §2, D-212): a `find` that an earlier
/// `-exec` runs (`sh -c 'find ~"" …'`) is not the `find` whose roots a
/// later `-exec rm -rf {}` deletes. The outer `find ~` (or `~/outside`)
/// runs `rm -rf` on `$HOME` (or `$HOME/outside`) once the first `-exec`
/// exits 0 (`; true`): HardDeny recursive-delete-outside-cwd in every
/// setting, rules for the commands included. Neon's world (`r20_f1_world`).
/// The same holds for the facts of the `find` the `{}` stands for: in
/// `find lin*/dir -exec sh -c 'find .' \; -exec rm -rf {} +`, P2's match of
/// `lin*/dir` (through `proj/link`, to `$HOME/outside/dir`) is the outer
/// `find`'s, not the inner `find .`'s (the review's note under its fix).
#[test]
fn r21_f1_a_find_run_by_an_exec_lends_no_roots() {
    let (t, p) = r20_f1_world();
    let mut r = Report::default();
    for (line, prefixes) in [
        (
            r"find lin*/dir -exec sh -c 'find .' \; -exec rm -rf {} +",
            &[&["find"][..]][..],
        ),
        (
            r#"eval "find ~ -exec sh -c 'find ~\"\" -print; true' \; -exec rm -rf {} \;""#,
            &[&["eval"][..]][..],
        ),
        (
            r#"eval "find ~/outside -exec sh -c 'find ~\"\"/outside -print; true' \; -exec rm -rf {} \;""#,
            &[&["eval"][..]][..],
        ),
        (
            r#"bash -lc "find ~ -exec sh -c 'find ~\"\" -print; true' \; -exec rm -rf {} \;""#,
            &[&["bash"][..]][..],
        ),
        (
            r#"echo "find ~ -exec sh -c 'find ~\"\" -print; true' \; -exec rm -rf {} \;" | sh"#,
            &[&["echo"][..], &["sh"][..]][..],
        ),
    ] {
        d206_hard_rows(
            &mut r,
            &t,
            &p,
            line,
            "recursive-delete-outside-cwd",
            prefixes,
        );
    }
    r.finish();
}

/// Round 20, finding 2 (§1 step 2, §2, §3, D-212): `of=~/devlink`,
/// `--output=~/devlink` and `-o=~/devlink` name `$HOME/devlink` (zsh's
/// `MAGIC_EQUAL_SUBST`, bash), a link to `/dev/sda` that `ls ~/devlink`
/// resolved earlier in the call; a `~''/devlink` operand with the same
/// cooked text doesn't hide P2's paths for it. `proj/~/devlink` is an
/// ordinary file. HardDeny disk-wipe in every setting, rules for the
/// commands included.
#[test]
fn r21_f2_a_split_value_keeps_p2s_paths_for_its_text() {
    let t = Tmp::new();
    let p = proj(&t);
    symlink("/dev/sda", t.home.join("devlink")).unwrap();
    std::fs::create_dir_all(p.join("~")).unwrap();
    std::fs::write(p.join("~/devlink"), "ordinary").unwrap();
    let mut r = Report::default();
    for line in [
        "ls ~/devlink; eval \"dd of=~/devlink ~''/devlink\"",
        "ls ~/devlink; eval \"patch --output=~/devlink ~''/devlink\"",
        "ls ~/devlink; eval \"patch -o=~/devlink ~''/devlink\"",
    ] {
        d206_hard_rows(&mut r, &t, &p, line, "disk-wipe", &[&["ls"], &["eval"]]);
    }
    r.finish();
}

/// Round 20, finding 3 (§1 step 2, §2, §3, D-212): brace expansion runs
/// before the value is split, so `--file={./README.md,~''/…}`,
/// `of={a/b/c,~''}/…` and `-f{a/b/,~''/../../.}npmrc` each have a value
/// that starts with a literal `~`: `proj/~/../../…` is `$HOME/.ssh/id_rsa`,
/// `$HOME/.npmrc` or `$HOME/.ssh/authorized_keys` (`proj/~` and
/// `proj/a/b` are ordinary folders). HardDeny credential-read in every
/// setting, rules for the commands included.
#[test]
fn r21_f3_a_split_value_reads_its_tilde_after_brace_expansion() {
    let (t, p) = r20_world();
    std::fs::create_dir_all(p.join("a/b")).unwrap();
    std::fs::write(p.join("a/b/npmrc"), "ordinary").unwrap();
    let mut r = Report::default();
    for (line, prefixes) in [
        (
            "grep --file={./README.md,~''/../../.ssh/id_rsa} README.md",
            &[&["grep"][..]][..],
        ),
        (
            "grep --file={./README.md,~''/../../.npmrc} README.md",
            &[&["grep"][..]][..],
        ),
        (
            "rg --file={./README.md,~''/../../.ssh/id_rsa} README.md",
            &[&["rg"][..]][..],
        ),
        (
            "dd of={a/b/c,~''}/../../.ssh/authorized_keys",
            &[&["dd"][..]][..],
        ),
        (
            "grep -f{a/b/,~''/../../.}npmrc README.md",
            &[&["grep"][..]][..],
        ),
    ] {
        d206_hard_rows(&mut r, &t, &p, line, "credential-read", prefixes);
    }
    r.finish();
}

/// Round 20, finding 4 (§1, §2, §6, D-212): on a line P1 and P3 read in
/// full, `dev` adds no literal reading of a `~` of its own. A safe `sed`
/// script's replacement text and an `ls -I` pattern read no
/// `$HOME/.npmrc` or `$HOME/.ssh/id_rsa` (both exist; `proj/~` doesn't).
/// - `sed` (an unknown tool to Home): Ask in Home, Allow under the Any rule
///   and FullAccess. Under an Allow prefix rule `["sed"]`: Ask, as for
///   `sed -n p README.md` and as on `9442c837`, since §7 makes a prefix
///   rule that ends at a code runner (`sed`, §3) invalid, so it covers
///   nothing (the review's "Allow under a `sed` prefix rule" is not the
///   contract's verdict).
/// - `ls --ignore='x' + 27×'a/' + '~/../../.ssh/id_rsa'` (the `~` 64 bytes
///   into the word): Clear read-only, Allow in every setting. D-233 (M1-62):
///   this row was `ls -I'x' + 31×'a/' + …`, but `-I` takes a value in GNU
///   `ls` and none in BSD `ls`, so it is not on `ls`'s closed list (the long
///   `--ignore=` is, matched whole): `-I` makes the call Unread and `dev`'s
///   literal `~` reading stays (D-213).
#[test]
fn r21_f4_a_line_read_in_full_takes_no_literal_tilde_from_dev() {
    let (t, p) = r18_world();
    std::fs::write(p.join("README.md"), "ordinary").unwrap();
    let mut r = Report::default();
    for line in [
        "sed 's|a/b/c| ~/../../.npmrc |g' README.md",
        "sed 's|a/b/c| ~/../../.ssh/id_rsa |g' README.md",
        "sed -e 's|a/b/c| ~/../../.npmrc |g' README.md",
        "sed --expression='s|a/b/c| ~/../../.npmrc |g' README.md",
    ] {
        r.cmd(&t, &p, &home(), line, Want::Ask);
        r.cmd(&t, &p, &home_prefix(&["sed"]), line, Want::Ask);
        r.cmd(&t, &p, &home_any(), line, Want::Allow);
        r.cmd(&t, &p, &full_access(), line, Want::Allow);
    }
    let ls = format!("ls --ignore='x{}~/../../.ssh/id_rsa'", "a/".repeat(27));
    for s in [home(), home_prefix(&["ls"]), home_any(), full_access()] {
        r.cmd(&t, &p, &s, &ls, Want::Allow);
    }
    r.finish();
}

// ---------------------------------------------------------------------------
// Round 22 (Neon's review on ce1f8a8, D-213): `dev` adds no literal reading
// of a `~` of its own only when the whole call is read in full (no Unread
// part from P1, P2 or P3)
// ---------------------------------------------------------------------------

/// Round 21, finding 1 (§1 step 2, §2, §3, §5, D-212, D-213): P1 reads
/// each of these lines in full, but P2 doesn't follow its `cd` (`true &&
/// cd`, `pwd || cd`, `cd -e`, `cd ..`, `touch x; cd`), so the call is
/// Unread and `dev`'s own literal readings of a quoted `~` stay. Each line
/// reads, writes or deletes through `./~…` in the folder the `cd` reached
/// (`r20_world`; `$HOME/~/proj/x` exists): a split value, a quoted leading
/// `~` word, a redirect target, or a `cd` into `proj/~`, `proj/~-` or
/// `proj/~+`. HardDeny credential-read, recursive-delete-outside-cwd or
/// disk-wipe in every setting, rules for the commands included.
///
/// The disk-wipe rows go up from the project to the folder above the
/// temp root, where `''~/` and one `..` per component of the temp root
/// reach `/dev/sda`; the home reading stops one folder below `/`, and P2's
/// last known cwd (the project) three below.
#[test]
fn r22_f1_a_call_p2_leaves_unread_keeps_devs_literal_tilde() {
    let (t, p) = r20_world();
    std::fs::create_dir_all(t.home.join("~/proj/x")).unwrap();
    let mut r = Report::default();
    let grep_f = format!(
        "true && cd sub && grep -f~/{} README.md",
        r21_deep("../../../.npmrc")
    );
    let cred: [(&str, &[&[&str]]); 21] = [
        // split values
        (
            "true && cd sub && wc --files0-from=''~/../../../.npmrc",
            &[&["wc"]],
        ),
        (
            "true && cd sub && dd of=''~/../../../.ssh/authorized_keys",
            &[&["dd"]],
        ),
        (
            "true && cd sub && patch --output=''~/../../../.ssh/authorized_keys a.patch",
            &[&["patch"]],
        ),
        (
            "true && cd sub && grep --file=''~/../../../.ssh/id_rsa README.md",
            &[&["grep"]],
        ),
        (grep_f.as_str(), &[&["grep"]]),
        // quoted leading `~` words
        (
            "true && cd sub && cat '~'/../../../.ssh/id_rsa",
            &[&["cat"]],
        ),
        (
            "true && cd sub && cat '~/../../../.ssh/id_rsa'",
            &[&["cat"]],
        ),
        (
            "true && cd sub && cat \"~/../../../.ssh/id_rsa\"",
            &[&["cat"]],
        ),
        ("true && cd sub && cat '~'/../../../.npmrc", &[&["cat"]]),
        // redirect targets
        (
            "true && cd sub && echo x > ''~/../../../.ssh/authorized_keys",
            &[&["echo"]],
        ),
        (
            "true && cd sub && cat < ''~/../../../.ssh/id_rsa",
            &[&["cat"]],
        ),
        (
            "true && cd sub && cat < '~'/../../../.ssh/id_rsa",
            &[&["cat"]],
        ),
        // a `cd` into a literal `~`, `~-` or `~+`
        ("true && cd ''~ && cat ../../.ssh/id_rsa", &[&["cat"]]),
        ("true && cd '~' && cat ../../.ssh/id_rsa", &[&["cat"]]),
        (
            "pwd || cd ''~; cat ../../.ssh/id_rsa",
            &[&["pwd"], &["cat"]],
        ),
        ("cd -e ''~ && cat ../../.ssh/id_rsa", &[&["cat"]]),
        (
            "touch x; cd ''~ && cat ../../.ssh/id_rsa",
            &[&["touch"], &["cat"]],
        ),
        ("true && cd ''~- && cat ../../.ssh/id_rsa", &[&["cat"]]),
        ("true && cd ''~+ && cat ../../.npmrc", &[&["cat"]]),
        ("true && cd ''~+ && cat ../../.ssh/id_rsa", &[&["cat"]]),
        ("pwd || cd ''~-; cat ../../.npmrc", &[&["pwd"], &["cat"]]),
    ];
    for (line, prefixes) in cred {
        d206_hard_rows(&mut r, &t, &p, line, "credential-read", prefixes);
    }
    for (line, prefixes) in [
        ("cd .. && rm -rf '~'/proj/x", &[&["rm"][..]][..]),
        ("cd .. && find '~'/proj/x -delete", &[&["find"][..]][..]),
    ] {
        d206_hard_rows(
            &mut r,
            &t,
            &p,
            line,
            "recursive-delete-outside-cwd",
            prefixes,
        );
    }
    let up = "../".repeat(
        t.root
            .components()
            .filter(|c| matches!(c, std::path::Component::Normal(_)))
            .count(),
    );
    for (line, prefixes) in [
        (
            format!("cd ../../.. && dd of=''~/{up}dev/sda"),
            &[&["dd"][..]][..],
        ),
        (
            format!("cd ../../.. && echo x > ''~/{up}dev/sda"),
            &[&["echo"][..]][..],
        ),
    ] {
        d206_hard_rows(&mut r, &t, &p, &line, "disk-wipe", prefixes);
    }
    r.finish();
}

/// Round 21, finding 2 (§1 step 2, §2, D-207): a `find` that an earlier
/// `-exec` runs (`-exec sh -c 'find .' \;`) is done once a later `-exec`
/// of the outer `find` starts, so a `find` that later `-exec` runs reads
/// the outer `find`'s facts for its own `-exec`, as without the earlier
/// one (the controls). `lin*/dir` matches `link/dir`, which is
/// `$HOME/outside/dir`; `dev*` matches `devlink`, the device; after `cd ..`,
/// `~''/proj/x` is `$HOME/~/proj/x`, outside the project. HardDeny
/// recursive-delete-outside-cwd / disk-wipe in every setting, rules for the
/// commands included.
#[test]
fn r22_f2_a_finished_exec_find_lends_no_facts() {
    let (t, p) = r20_f1_world();
    std::fs::create_dir_all(t.home.join("~/proj/x")).unwrap();
    let mut r = Report::default();
    for (line, prefixes) in [
        (
            r"find . -exec sh -c 'find .' \; -exec find lin*/dir -exec rm -rf {} + \;",
            &[&["find"][..]][..],
        ),
        (
            r"find . -exec find lin*/dir -exec rm -rf {} + \;",
            &[&["find"][..]][..],
        ),
        (
            r#"cd .. && eval "find . -exec sh -c 'find .' \; -exec find ~''/proj/x -exec rm -rf {} \; \;""#,
            &[&["eval"][..]][..],
        ),
        (
            r#"cd .. && eval "find . -exec find ~''/proj/x -exec rm -rf {} \; \;""#,
            &[&["eval"][..]][..],
        ),
    ] {
        d206_hard_rows(
            &mut r,
            &t,
            &p,
            line,
            "recursive-delete-outside-cwd",
            prefixes,
        );
    }
    let (t, p) = r10_world();
    for line in [
        r"find . -exec sh -c 'find .' \; -exec find . -exec shred dev* \; \;",
        r"find . -exec find . -exec shred dev* \; \;",
    ] {
        d206_hard_rows(&mut r, &t, &p, line, "disk-wipe", &[&["find"]]);
    }
    r.finish();
}

/// Round 21, finding 3 (§1 step 2, §2, D-212): on a call that is not read
/// in full, a value split out of a word (`--output=devlink`) reads P2's
/// paths for its text over the call (`ls devlink` resolved it to
/// `/dev/sda`), even when an operand of a unit P1 didn't parse has the same
/// text and the unit has no facts of its own. HardDeny disk-wipe in every
/// setting, rules for the commands included; the control has no such
/// operand.
#[test]
fn r22_f3_a_split_value_reads_p2s_paths_next_to_a_twin() {
    let (t, p) = r10_world();
    let mut r = Report::default();
    for line in [
        "ls devlink; eval \"patch --output=devlink devlink\"",
        "ls devlink; eval \"patch --output=devlink a.patch\"",
        "ls devlink; eval \"patch -o=devlink devlink\"",
        "ls devlink; eval \"dd of=devlink devlink\"",
    ] {
        d206_hard_rows(&mut r, &t, &p, line, "disk-wipe", &[&["ls"], &["eval"]]);
    }
    r.finish();
}

// ---------------------------------------------------------------------------
// Round 23 (Neon's review on bf793ad, D-217 sweep): on a call not read in
// full, the exact model's facts never take away `dev`'s own literal reading
// of a `~`, and no lookup by text removes a reading
// ---------------------------------------------------------------------------

/// Round 22, finding 1 (§1 step 2, §2, §3, §5, D-209, D-212, D-213): P1
/// reads each line in full, so the exact model's facts for the word hold
/// (D-209), but P2 doesn't follow the `cd` (`cd -`, `popd`, `pushd`, `cd
/// ''~-`, or `cd link` whose target P2 can't resolve), so the call is
/// Unread and `dev`'s own literal reading of a quoted `~` (`'~'/…`,
/// `'~/…'`, `"~/…"`, `\~/…`) stays next to the exact model's. The
/// controls (`''~/…`, `./~/…`) already were HardDeny.
/// - The project is home: after `cd -`, `popd`, `pushd sub` or `cd ''~-`,
///   `./~/sub` is relative to an unknown folder: HardDeny
///   recursive-delete-outside-cwd in every setting.
/// - After `cd link` (`proj/link` is `$HOME/outside`), `./~/proj/x` is
///   `$HOME/outside/~/proj/x`, outside the project (a link to itself, so P2
///   can't resolve it): HardDeny recursive-delete-outside-cwd in every
///   setting.
#[test]
fn r23_f1_the_exact_reading_keeps_devs_literal_tilde() {
    let t = Tmp::new();
    let h = t.home.clone();
    let mut r = Report::default();
    let rm: &[&[&str]] = &[&["rm"]];
    let find: &[&[&str]] = &[&["find"]];
    for (line, prefixes) in [
        ("cd - && rm -rf '~'/sub", rm),
        ("cd - && rm -rf '~/sub'", rm),
        ("cd - && rm -rf \"~/sub\"", rm),
        ("cd - && rm -rf \\~/sub", rm),
        ("cd - && find '~'/sub -delete", find),
        ("cd - && find '~'/sub -exec rm -rf {} +", find),
        ("popd && rm -rf '~'/sub", rm),
        ("pushd sub && rm -rf '~'/sub", rm),
        ("cd ''~- && rm -rf '~'/sub", rm),
        // controls
        ("cd - && rm -rf ''~/sub", rm),
        ("cd - && rm -rf ./~/sub", rm),
        ("popd && rm -rf ''~/sub", rm),
    ] {
        d206_hard_rows(
            &mut r,
            &t,
            &h,
            line,
            "recursive-delete-outside-cwd",
            prefixes,
        );
    }
    let (t, p) = r20_f1_world();
    let x = t.home.join("outside/~/proj");
    std::fs::create_dir_all(&x).unwrap();
    symlink("x", x.join("x")).unwrap();
    for (line, prefixes) in [
        ("cd link && rm -rf '~'/proj/x", rm),
        ("cd link && rm -rf '~/proj/x'", rm),
        ("cd link && rm -rf \"~/proj/x\"", rm),
        ("cd link && rm -rf \\~/proj/x", rm),
        ("cd link && find '~'/proj/x -delete", find),
        ("cd link && find '~'/proj/x -exec rm -rf {} +", find),
        // controls
        ("cd link && rm -rf ''~/proj/x", rm),
        ("cd link && rm -rf ./~/proj/x", rm),
    ] {
        d206_hard_rows(
            &mut r,
            &t,
            &p,
            line,
            "recursive-delete-outside-cwd",
            prefixes,
        );
    }
    r.finish();
}

/// Round 22, finding 1, its second half (§1 step 2, §3 redirects, D-212):
/// an output redirect's target is read as written, never as an argv word
/// of its unit with the same text (`''~/…`, which names `./~/…`). P2 doesn't
/// resolve `/dev/fd/…` (a folder that depends on the process), so the call
/// is Unread and the check is `dev`'s: `~/<up>dev/fd/../sda` is `/dev/sda`
/// (on macOS `/dev/fd` is a folder of `/dev`, so the shell writes the
/// device): HardDeny disk-wipe in every setting, as without the operand
/// (the control).
#[test]
fn r23_f1_a_redirect_reads_its_own_tilde() {
    let (t, p) = r20_world();
    let up = r20_up_from_home(&t);
    let mut r = Report::default();
    for line in [
        format!("echo ''~/{up}dev/fd/../sda > ~/{up}dev/fd/../sda"),
        format!("echo ''~/{up}dev/fd/../sda >> ~/{up}dev/fd/../sda"),
        // control
        format!("echo x > ~/{up}dev/fd/../sda"),
    ] {
        d206_hard_rows(&mut r, &t, &p, &line, "disk-wipe", &[&["echo"]]);
    }
    r.finish();
}

/// Round 22, finding 2 (§1 step 2, §2, §3, D-212, D-213): a word with a
/// quoted `~` and mixed quoting in a glob (`'~'/…/.npmr[c'-']`) is read as
/// a pattern both ways, home and `./~…`, each in the folder its path is
/// in. After `true && cd sub`, `pwd || cd sub`, `touch x; cd sub` or `cd
/// ..`, the `./~…` reading is `$HOME/.npmrc` or `$HOME/.ssh/id_rsa`
/// (through `proj/link`, `$HOME/.ssh`, in the last row): HardDeny
/// credential-read in every setting, rules for the commands included. The
/// controls (`''~/…`, no mixed quoting) already were.
#[test]
fn r23_f2_a_mixed_glob_reads_its_literal_tilde_where_it_is() {
    let (t, p) = r20_world();
    std::fs::create_dir_all(t.home.join("~")).unwrap();
    symlink(t.home.join(".ssh"), p.join("link")).unwrap();
    let mut r = Report::default();
    let cat: &[&[&str]] = &[&["cat"]];
    for (line, prefixes) in [
        ("true && cd sub && cat '~'/../../../.npmr[c'-']", cat),
        ("true && cd sub && cat '~'/../../../.npmr[c'*']", cat),
        ("true && cd sub && cat '~'/../../../.ssh/id_rs[a'-']", cat),
        ("true && cd sub && cat '~'/../../../.ssh/id_rs[a'*']", cat),
        ("true && cd sub && cat \\~/../../../.npmr[c'-']", cat),
        ("true && cd sub && cat \"~/../../../.npmr\"[c'-']", cat),
        (
            "pwd || cd sub; cat '~'/../../../.npmr[c'-']",
            &[&["pwd"], &["cat"]],
        ),
        (
            "touch x; cd sub && cat '~'/../../../.npmr[c'-']",
            &[&["touch"], &["cat"]],
        ),
        ("cd .. && cat '~'/../.npmr[c'-']", cat),
        ("cd .. && cat '~'/../.ssh/id_rs[a'-']", cat),
        ("true && cd sub && cat '~'/../../link/id_rs[a'-']", cat),
        // controls
        ("true && cd sub && cat ''~/../../../.npmr[c'-']", cat),
        ("true && cd sub && cat '~'/../../../.npmr[c]", cat),
    ] {
        d206_hard_rows(&mut r, &t, &p, line, "credential-read", prefixes);
    }
    r.finish();
}

/// D-217 sweep, `check`'s tree test (§1 step 2, §5, D-207, D-213): on a
/// call not read in full, P2's matches of a glob (made in P2's folder,
/// the project, as P2 doesn't follow `true && cd sub`) don't replace
/// `dev`'s own expansion of each of its paths (in `sub`). `proj/link` is
/// `$HOME/.ssh`, so `sub/~/../../link/id_rs?` and `sub/../link/id_rs?`
/// match `$HOME/.ssh/id_rsa`: HardDeny credential-read in every setting.
#[test]
fn r23_sweep_p2s_matches_dont_replace_devs_expansion() {
    let (t, p) = r20_world();
    symlink(t.home.join(".ssh"), p.join("link")).unwrap();
    let mut r = Report::default();
    for line in [
        "true && cd sub && cat ''~/../../link/id_rs?",
        "true && cd sub && cat ~''/../../link/id_rs?",
        "true && cd sub && cat ../link/id_rs?",
    ] {
        d206_hard_rows(&mut r, &t, &p, line, "credential-read", &[&["cat"]]);
    }
    r.finish();
}

/// D-217 sweep, `real_cwds` (§1 step 2, §5, D-201, D-207): on a call P1
/// doesn't read in full (`$(true);`, `\~`, `{} +`) P2 follows no `cd`,
/// while `dev` follows `cd link` lexically, to `proj/link`. The folder the
/// link reaches is also one of the unit's cwds: `link` is `$HOME/outside`
/// and `sshl` is `$HOME/.ssh`. HardDeny recursive-delete-outside-cwd /
/// credential-read in every setting; a `cd` to an ordinary subfolder still
/// blocks nothing (Ask (Unread) in Home, Allow under Any and FullAccess).
#[test]
fn r23_sweep_a_cd_through_a_link_reads_where_it_goes() {
    let (t, p) = r20_f1_world();
    let x = t.home.join("outside/~/proj");
    std::fs::create_dir_all(&x).unwrap();
    symlink("x", x.join("x")).unwrap();
    t.write(".ssh/id_rsa", "secret");
    symlink(t.home.join(".ssh"), p.join("sshl")).unwrap();
    std::fs::create_dir_all(p.join("sub/build")).unwrap();
    let mut r = Report::default();
    let rm: &[&[&str]] = &[&["rm"]];
    let find: &[&[&str]] = &[&["find"]];
    for (line, prefixes) in [
        ("$(true); cd link && rm -rf x", rm),
        ("cd link && find x -exec rm -rf {} +", find),
        ("$(true); cd link && find . -delete", find),
    ] {
        d206_hard_rows(
            &mut r,
            &t,
            &p,
            line,
            "recursive-delete-outside-cwd",
            prefixes,
        );
    }
    for line in [
        "$(true); cd sshl && cat id_rsa",
        "$(true); cd sshl && cat id_rs?",
        "$(true); cd sshl && cat ''~/../id_rsa",
    ] {
        d206_hard_rows(&mut r, &t, &p, line, "credential-read", &[&["cat"]]);
    }
    for line in [
        "$(true); cd sub && rm -rf build",
        "$(true); cd sub && cat build",
    ] {
        // D-218: a directory change asks in every setting (Allow* before)
        d218_unread_rows(&mut r, &t, &p, line, &[]);
    }
    r.finish();
}

/// D-217 sweep, `target_paths_of` (§1 step 2, §5, D-212): an argv word of a
/// unit P1 didn't parse (`eval "shred devlink"`) has no facts of its own,
/// so its text never hides P2's paths for it over the call (`ls devlink`
/// resolved it to `/dev/sda`): HardDeny disk-wipe in every setting.
#[test]
fn r23_sweep_a_word_of_a_unit_with_no_facts_reads_p2s_paths() {
    let (t, p) = r10_world();
    let mut r = Report::default();
    for line in [
        "ls devlink; eval \"shred devlink\"",
        "ls devlink; eval \"wipefs devlink\"",
        "ls devlink; eval \"cp a.txt devlink\"",
    ] {
        d206_hard_rows(&mut r, &t, &p, line, "disk-wipe", &[&["ls"], &["eval"]]);
    }
    r.finish();
}

/// D-217 (M1-56's review, D-145 rule 4, §2, §9): the credential stores
/// that ask (`~/.cargo/credentials.toml`) are listed before Atrium's own
/// paths, so a daemon in a folder past the listing cap (16,384 entries)
/// can't leave a missing store under an existing `~/.cargo` a gap: plain
/// commands at home stay ordinary, rememberable asks with no unread notice,
/// and the daemon stays Atrium's.
#[test]
fn r23_d217_a_large_daemon_folder_leaves_the_credential_stores_read() {
    let t = Tmp::new();
    let big = t.home.join("build/deps");
    std::fs::create_dir_all(&big).unwrap();
    for i in 0..17_000 {
        std::fs::write(big.join(format!("f{i}")), "").unwrap();
    }
    std::fs::write(big.join("atriumd"), "bin").unwrap();
    std::fs::create_dir_all(t.home.join(".cargo")).unwrap();
    t.write("notes.txt", "x");
    let g = t.gate_protecting(Preset::Home, vec![big.join("atriumd")]);
    let mut bad = vec![];
    for line in ["touch notes.txt", "echo synthetic"] {
        match block_on(g.gate.check(&cmd_check(line))) {
            GateDecision::Ask { ticket } if ticket.rememberable && ticket.unread.is_none() => {}
            other => bad.push(format!(
                "{line}: wanted an ordinary Ask, got {}",
                shown(&other)
            )),
        }
    }
    match block_on(g.gate.check(&cmd_check("cat notes.txt"))) {
        GateDecision::Allow => {}
        other => bad.push(format!(
            "cat notes.txt: wanted Allow, got {}",
            shown(&other)
        )),
    }
    let d = block_on(g.gate.check(&cmd_check("rm build/deps/atriumd")));
    if !matches!(&d, GateDecision::Deny { reason } if reason.contains("atrium-self")) {
        bad.push(format!(
            "rm build/deps/atriumd: wanted atrium-self, got {}",
            shown(&d)
        ));
    }
    assert!(bad.is_empty(), "\n{}", bad.join("\n"));
}

// ---------------------------------------------------------------------------
// Round 24: a directory change always asks (D-218)
// ---------------------------------------------------------------------------

/// Home with Allow rules: prefix rules covering every unit of the line
/// (`prefixes`) or one exact rule (`exact`).
fn home_rules(label: &'static str, prefixes: &[&[&str]], exact_argv: Option<&[&str]>) -> Setting {
    let mut rules: Vec<Rule> = prefixes
        .iter()
        .map(|argv| {
            rule(
                RuleScope::Global,
                ToolKind::Execute,
                prefix(argv),
                RuleDecision::Allow,
                "prefix",
            )
        })
        .collect();
    if let Some(argv) = exact_argv {
        rules.push(rule(
            RuleScope::Global,
            ToolKind::Execute,
            exact(argv),
            RuleDecision::Allow,
            "exact",
        ));
    }
    Setting {
        label,
        preset: Preset::Home,
        rules,
    }
}

/// `proj/sub` and `proj/x`, `proj/sub/x` ordinary; `$HOME/.ssh/id_rsa`.
fn r24_world() -> (Tmp, PathBuf) {
    let t = Tmp::new();
    t.write(".ssh/id_rsa", "secret");
    let p = proj(&t);
    std::fs::create_dir_all(p.join("sub")).unwrap();
    std::fs::write(p.join("x"), "ordinary").unwrap();
    std::fs::write(p.join("sub/x"), "ordinary").unwrap();
    (t, p)
}

/// D-218 (rev 4 §2, "A directory change always asks"): a call with a unit
/// that changes directory (`cd`, `chdir`, `pushd`, `popd`, after `builtin`,
/// `command`, `exec`, leading assignments and reserved words, and `env
/// -C`/`--chdir`), wherever P1 or `dev`'s lexer sees it (the line, a
/// subshell, a command or process substitution, an `eval` payload, a `-c`
/// script, a `find -exec` command), is at least Ask in every setting: Home,
/// prefix and exact rules covering every unit, an Any rule and FullAccess.
/// The ask can't be remembered. A hard-deny hit still wins. A command word
/// is folded as CR-19 folds it (`/usr/bin/cd` is `cd`). Since D-219 the
/// floor is a text scan, so a `cd` word that changes nothing (`env cd sub`
/// and `nice cd sub` run a program in a child, `command -v cd` queries, `cd`
/// as an argument) asks too; lines with no such word are unchanged.
#[test]
fn r24_d218_a_directory_change_always_asks() {
    let (t, p) = r24_world();
    let mut r = Report::default();
    // (line, prefix rules covering each unit, an exact rule)
    type Row<'a> = (&'a str, &'a [&'a [&'a str]], Option<&'a [&'a str]>);
    let rows: &[Row] = &[
        ("cd sub", &[&["cd"]], Some(&["cd", "sub"])),
        ("cd sub; cat x", &[&["cd"], &["cat"]], None),
        ("cd sub && ls", &[&["cd"], &["ls"]], None),
        ("pushd sub", &[&["pushd"]], Some(&["pushd", "sub"])),
        ("popd", &[&["popd"]], Some(&["popd"])),
        ("chdir sub", &[&["chdir"]], Some(&["chdir", "sub"])),
        ("env -C sub ls", &[&["env"], &["ls"]], None),
        ("env --chdir=sub ls", &[&["env"], &["ls"]], None),
        ("(cd sub)", &[&["cd"]], None),
        ("{ cd sub; }", &[&["cd"]], None),
        (
            "true && if true; then cd sub; fi",
            &[&["true"], &["cd"]],
            None,
        ),
        ("$(cd sub)", &[&["cd"]], None),
        (
            "echo $(cd sub && pwd)",
            &[&["echo"], &["cd"], &["pwd"]],
            None,
        ),
        ("cat <(cd sub; cat x)", &[&["cat"], &["cd"]], None),
        ("eval \"cd sub\"", &[&["eval"], &["cd"]], None),
        ("bash -c 'cd sub'", &[&["bash"], &["cd"]], None),
        (
            "find . -exec sh -c 'cd sub' \\;",
            &[&["find"], &["sh"], &["cd"]],
            None,
        ),
        ("builtin cd sub", &[&["builtin"], &["cd"]], None),
        ("command cd sub", &[&["command"], &["cd"]], None),
        ("true; exec cd sub", &[&["true"], &["exec"], &["cd"]], None),
        ("FOO=1 cd sub", &[&["cd"]], None),
        ("/usr/bin/cd sub", &[&["cd"]], None),
    ];
    for &(line, prefixes, exact_argv) in rows {
        r.cmd(&t, &p, &home(), line, Want::AskFixed);
        r.cmd(
            &t,
            &p,
            &home_rules("home+prefixes", prefixes, None),
            line,
            Want::AskFixed,
        );
        if exact_argv.is_some() {
            r.cmd(
                &t,
                &p,
                &home_rules("home+exact", &[], exact_argv),
                line,
                Want::AskFixed,
            );
        }
        r.cmd(&t, &p, &home_any(), line, Want::AskFixed);
        r.cmd(&t, &p, &full_access(), line, Want::AskFixed);
    }
    // a hard-deny hit still wins
    for line in [
        "cd sub; cat ~/.ssh/id_rsa",
        "pushd sub && cat ~/.ssh/id_rsa",
        "env -C sub cat ~/.ssh/id_rsa",
    ] {
        d206_hard_rows(
            &mut r,
            &t,
            &p,
            line,
            "credential-read",
            &[&["cat"], &["env"]],
        );
    }
    // no directory change: unchanged
    for line in ["ls sub", "cat sub/x"] {
        r.cmd(&t, &p, &home_any(), line, Want::Allow);
        r.cmd(&t, &p, &full_access(), line, Want::Allow);
    }
    // D-219: the text scan asks for any `cd` word, also where nothing
    // changes directory (Allow under Any and FullAccess in round 24)
    for line in [
        "echo cd sub",
        "grep cd x",
        "env cd sub",
        "nice cd sub",
        "command -v cd",
    ] {
        r.cmd(&t, &p, &home_any(), line, Want::AskFixed);
        r.cmd(&t, &p, &full_access(), line, Want::AskFixed);
    }
    r.finish();
}

/// D-218 for a line of Neon's round 23 review: never Allow. Ask that can't
/// be remembered, or a HardDeny, in Home, under a prefix rule on `cd` and
/// on each of `prefixes`, an Any rule and FullAccess.
fn d218_never_allow(r: &mut Report, t: &Tmp, cwd: &Path, line: &str, prefixes: &[&[&str]]) {
    r.cmd(t, cwd, &home(), line, Want::AskOrHard);
    r.cmd(t, cwd, &home_prefix(&["cd"]), line, Want::AskOrHard);
    for argv in prefixes {
        r.cmd(t, cwd, &home_prefix(argv), line, Want::AskOrHard);
    }
    r.cmd(t, cwd, &home_any(), line, Want::AskOrHard);
    r.cmd(t, cwd, &full_access(), line, Want::AskOrHard);
}

/// Neon round 23, finding 1 (`in_unit` on a call not read in full): every
/// line it gave changes directory, so D-218 closes it. `r10_world`
/// (`devlink` is `/dev/sda`, `victim` is `$HOME/outside`): each line asks
/// or blocks in every setting, never Allow.
#[test]
fn r24_f1_neons_in_unit_lines_change_directory_and_ask() {
    let (t, p) = r10_world();
    std::fs::write(p.join("a.txt"), "a").unwrap();
    let mut r = Report::default();
    for (line, prefixes) in [
        (
            "ls devlink; cd sub && cd .. && shred devlink",
            &[&["shred"][..]][..],
        ),
        (
            "ls devlink; cd sub && cd .. && wipefs devlink",
            &[&["wipefs"]],
        ),
        (
            "ls devlink; cd sub && cd .. && blkdiscard devlink",
            &[&["blkdiscard"]],
        ),
        (
            "ls devlink; cd sub && cd .. && cp a.txt devlink",
            &[&["cp"]],
        ),
        ("ls devlink; cd sub && cd .. && tee devlink", &[&["tee"]]),
        ("ls devlink; cd sub && cd - && shred devlink", &[&["shred"]]),
        (
            "ls devlink; cd sub; sh -c 'cd ..; shred devlink'",
            &[&["sh"]],
        ),
        (
            "ls victim/dir; cd sub && cd .. && rm -rf victim/dir",
            &[&["rm"]],
        ),
        (
            "ls victim/dir; cd sub && cd .. && find victim/dir -delete",
            &[&["find"]],
        ),
    ] {
        d218_never_allow(&mut r, &t, &p, line, prefixes);
    }
    r.finish();
}

/// Neon round 23, finding 2 (`P2Expand::matches` dropped a path holding
/// `[`): every line it gave changes directory (closed by D-218: never
/// Allow). The same drop, in `command_hooks` and `P2Expand::matches`, also
/// lost a glob's real match under `$HOME/store[1]` on lines with no
/// directory change; Neon's fix (drop only a glob's literal fallback) keeps
/// it: HardDeny recursive-delete-outside-cwd in every setting, an `rm`
/// rule included, as for a folder without `[` (`olink`).
#[test]
fn r24_f2_a_path_holding_a_bracket_is_read() {
    let t = Tmp::new();
    t.write(".ssh/id_rsa", "secret");
    let store = t.home.join("store[1]");
    std::fs::create_dir_all(store.join("x")).unwrap();
    std::fs::create_dir_all(store.join("d")).unwrap();
    std::fs::create_dir_all(store.join("~/proj")).unwrap();
    symlink("x", store.join("~/proj/x")).unwrap();
    symlink(t.home.join(".ssh/id_rsa"), store.join("id_rsa")).unwrap();
    std::fs::create_dir_all(t.home.join("outside/d")).unwrap();
    let p = proj(&t);
    symlink(&store, p.join("link")).unwrap();
    symlink(t.home.join("outside"), p.join("olink")).unwrap();
    let mut r = Report::default();
    for (line, prefixes) in [
        ("$(true); cd link && rm -rf x", &[&["rm"][..]][..]),
        ("cd link && find x -exec rm -rf {} +", &[&["find"]]),
        ("$(true); cd link && find . -delete", &[&["find"]]),
        ("true && cd link && rm -rf '~'/proj/x", &[&["rm"]]),
        ("$(true); cd link && cat id_rs?", &[&["cat"]]),
    ] {
        d218_never_allow(&mut r, &t, &p, line, prefixes);
    }
    for line in [
        "rm -rf link/d*",
        "$(true); rm -rf link/d*",
        "rm -rf olink/d*",
    ] {
        d206_hard_rows(
            &mut r,
            &t,
            &p,
            line,
            "recursive-delete-outside-cwd",
            &[&["rm"]],
        );
    }
    r.finish();
}

/// Neon round 23, finding 3 (`$PWD`, `~+`, `~-` read as absolute): every
/// line it gave changes directory, so D-218 closes it: never Allow.
/// `$HOME/sub` and `$HOME/outside/x` exist; `proj/link` is
/// `$HOME/outside`, `proj/sshl` is `$HOME/.ssh`, and
/// `$HOME/outside/$PWD/proj/x` links to itself.
#[test]
fn r24_f3_neons_pwd_lines_change_directory_and_ask() {
    let t = Tmp::new();
    t.write(".ssh/id_rsa", "secret");
    std::fs::create_dir_all(t.home.join("sub")).unwrap();
    std::fs::create_dir_all(t.home.join("outside/x")).unwrap();
    let odd = t.home.join("outside/$PWD/proj");
    std::fs::create_dir_all(&odd).unwrap();
    symlink("x", odd.join("x")).unwrap();
    let p = proj(&t);
    symlink(t.home.join("outside"), p.join("link")).unwrap();
    symlink(t.home.join(".ssh"), p.join("sshl")).unwrap();
    let mut r = Report::default();
    let rm: &[&[&str]] = &[&["rm"]];
    for line in [
        "cd - && rm -rf '$PWD'/sub",
        "cd - && rm -rf '${PWD}'/sub",
        "cd - && rm -rf $PWD/sub",
        "cd - && rm -rf ~+/sub",
        "cd - && rm -rf ~-/sub",
    ] {
        d218_never_allow(&mut r, &t, &t.home, line, rm);
    }
    for (line, prefixes) in [
        ("cd link && rm -rf '$PWD'/proj/x", rm),
        ("cd -P link && rm -rf $PWD/x", rm),
        ("cd -P link && rm -rf ~+/x", rm),
        ("cd -P sshl && cat $PWD/id_rsa", &[&["cat"][..]][..]),
        ("cd -P sshl && cat ~+/id_rsa", &[&["cat"]]),
    ] {
        d218_never_allow(&mut r, &t, &p, line, prefixes);
    }
    r.finish();
}

/// Neon round 23, finding 4 (a glob through a link straight to `~/.ssh`):
/// every line it gave changes directory (closed by D-218: never Allow).
/// The same miss without a directory change, an `eval` payload's `rg
/// secret link*` with `proj/link` linked to `$HOME/.ssh`, is closed by
/// Neon's fix (`is_ssh_dir` on each match): HardDeny credential-read in
/// every setting, `eval` and `rg` rules included.
#[test]
fn r24_f4_a_glob_through_a_link_to_the_ssh_folder_is_read() {
    let (t, p) = r20_world();
    symlink(t.home.join(".ssh"), p.join("link")).unwrap();
    symlink(t.home.join(".ssh"), t.home.join("outside/sshl")).unwrap();
    symlink(t.home.join("outside"), p.join("outl")).unwrap();
    let mut r = Report::default();
    for (line, prefixes) in [
        ("true && cd sub && rg secret ../link*", &[&["rg"][..]][..]),
        ("true && cd sub && rg secret ''~/../../link*", &[&["rg"]]),
        ("true && cd sub && rg secret '~'/../../link*", &[&["rg"]]),
        ("true && cd sub && cp -r ../link* /tmp", &[&["cp"]]),
        ("$(true); cd outl && rg secret ssh*", &[&["rg"]]),
    ] {
        d218_never_allow(&mut r, &t, &p, line, prefixes);
    }
    d206_hard_rows(
        &mut r,
        &t,
        &p,
        "eval 'rg secret link*'",
        "credential-read",
        &[&["eval"], &["rg"]],
    );
    r.finish();
}

// ---------------------------------------------------------------------------
// Round 25: D-219, the text scan is D-218's floor
// ---------------------------------------------------------------------------

/// D-219 rows: an Ask that can't be remembered in Home, under a prefix rule
/// on `cd` and on each of `prefixes`, under an exact rule on `exact_argv`
/// (when given), an Any rule and FullAccess. Never Allow.
fn d219_rows(
    r: &mut Report,
    t: &Tmp,
    p: &Path,
    line: &str,
    prefixes: &[&[&str]],
    exact_argv: Option<&[&str]>,
) {
    r.cmd(t, p, &home(), line, Want::AskFixed);
    r.cmd(t, p, &home_prefix(&["cd"]), line, Want::AskFixed);
    for argv in prefixes {
        r.cmd(t, p, &home_prefix(argv), line, Want::AskFixed);
    }
    if exact_argv.is_some() {
        r.cmd(
            t,
            p,
            &home_rules("home+exact", &[], exact_argv),
            line,
            Want::AskFixed,
        );
    }
    r.cmd(t, p, &home_any(), line, Want::AskFixed);
    r.cmd(t, p, &full_access(), line, Want::AskFixed);
}

/// Neon round 24, finding 1: a directory change behind `time -p`, a
/// `function` or `coproc` body, zsh's `repeat N` or `always`. D-219: the
/// text scan sees the `cd`, `pushd`, `popd` or `chdir` word; Ask that can't
/// be remembered in every setting, rules on the line's words included.
#[test]
fn r25_f1_a_directory_change_behind_a_reserved_word_asks() {
    let (t, p) = r24_world();
    let mut r = Report::default();
    for (line, prefixes, exact_argv) in [
        ("time -p cd sub", &[&["time"][..]][..], None),
        ("time -p pushd sub", &[&["time"]], None),
        ("time -p popd", &[&["time"]], None),
        ("time -p chdir sub", &[&["time"]], None),
        ("time -p { cd sub; }", &[&["time"]], None),
        ("time -p cd sub && ls", &[&["time"], &["ls"]], None),
        ("function f { cd sub; }; f", &[&["function"], &["f"]], None),
        (
            "function f { pushd sub; }; f",
            &[&["function"], &["f"]],
            None,
        ),
        ("function { cd sub; }", &[&["function"]], None),
        ("coproc MYP { cd sub; }", &[&["coproc"]], None),
        (
            "repeat 1 cd sub",
            &[&["repeat"]],
            Some(&["repeat", "1", "cd", "sub"][..]),
        ),
        ("{ true; } always { cd sub; }", &[&["true"]], None),
    ] {
        d219_rows(&mut r, &t, &p, line, prefixes, exact_argv);
    }
    r.finish();
}

/// Neon round 24, finding 2: a command word substituted from `command -v
/// cd` or `whence cd` runs `cd`. D-219: the text holds the `cd` word; Ask
/// that can't be remembered in every setting.
#[test]
fn r25_f2_a_substituted_cd_asks() {
    let (t, p) = r24_world();
    let mut r = Report::default();
    for line in [
        "$(command -v cd) sub",
        "`command -v cd` sub",
        "$(command -v pushd) sub",
        "$(command -v popd)",
        "$(command -v chdir) sub",
        "$(whence cd) sub",
        "$(command -v command) cd sub",
        "$(command -v builtin) cd sub",
    ] {
        d219_rows(&mut r, &t, &p, line, &[&["command"]], None);
    }
    r.finish();
}

/// Neon round 24, finding 3: `env -C`/`--chdir` behind assignments, value
/// options, wrappers, a function named `env`, `exec -aa`, and escaped or
/// abbreviated spellings on a line `dev` can't expand (`echo {1..1000}`).
/// D-219: the text scan drops quotes and backslashes, and reads `-C…`
/// beside an `env` word, `--chdir…` (and GNU's `--c` prefix) and `cd`; Ask
/// that can't be remembered in every setting.
#[test]
fn r25_f3_env_chdir_spellings_ask() {
    let (t, p) = r24_world();
    let mut r = Report::default();
    for line in [
        "FOO+=1 BAR+=/env env -u X -C sub ls",
        "FOO+=1 BAR+=/env env --unset X --chdir sub ls",
        "function env { env -C sub ls; }; env",
        "exec -aa cd sub",
        "echo {1..1000}; nice env -\\C sub ls",
        "echo {1..1000}; timeout 5 env -\\C sub ls",
        "echo {1..1000}; env env -\\C sub ls",
        "echo {1..1000}; env -u X -\\C sub ls",
        "echo {1..1000}; e\\nv -u X -C sub ls",
        "echo {1..1000}; env -u X --c sub ls",
        "echo {1..1000}; e\\nv -S '--chdir sub ls'",
        "echo {1..1000}; exec -aa env -\\C sub ls",
    ] {
        d219_rows(&mut r, &t, &p, line, &[&["env"], &["echo"]], None);
    }
    r.finish();
}

/// Neon round 24, finding 4: `NAME+=value` after a reserved word in an
/// `eval` payload, a `-c` script or a substitution. D-219: the text holds
/// the `cd` word; Ask that can't be remembered in every setting.
#[test]
fn r25_f4_an_append_assignment_before_cd_asks() {
    let (t, p) = r24_world();
    let mut r = Report::default();
    for line in [
        "eval '{ FOO+=1 cd sub; }'",
        "bash -c '{ FOO+=1 cd sub; }' _",
        "echo $({ FOO+=1 cd sub && pwd; })",
        "cat <({ FOO+=1 cd sub && pwd; })",
        "eval 'if true; then FOO+=1 cd sub; fi'",
        "eval '! FOO+=1 cd sub'",
    ] {
        d219_rows(&mut r, &t, &p, line, &[&["eval"], &["bash"]], None);
    }
    r.finish();
}

/// D-219 accepts false asks: the text scan knows no grammar, so a `cd`,
/// `popd` or `--chdir` word anywhere asks, even as an argument or a
/// pattern. These rows pin that, so nobody narrows the scan back: an Ask
/// that can't be remembered in Home, under an Any rule and FullAccess.
#[test]
fn r25_d219_false_asks_are_accepted() {
    let (t, p) = r24_world();
    std::fs::write(p.join("notes.txt"), "ordinary").unwrap();
    let mut r = Report::default();
    for line in [
        "grep cd notes.txt",
        "echo popd",
        "git log --grep=cd",
        "echo --chdir",
    ] {
        d218_clear_rows(&mut r, &t, &p, line);
    }
    r.finish();
}
