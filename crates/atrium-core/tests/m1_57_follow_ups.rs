//! M1-57: the policy items left after M1-52 (D-208, D-210, D-220), through
//! `SessionGate` on the real filesystem: a temp folder with a fake HOME, the
//! project at `HOME/proj` as the session's working directory.
//!
//! Every expected verdict comes from contract `m1-policy-rev4.md` and the
//! decisions cited on each test. Nothing is executed, and the real home
//! folder and credential files are never touched.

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
    /// Any Ask.
    Ask,
    /// D-218 (rev 4 §2, "A directory change always asks"): an Ask that can't
    /// be remembered, with or without an Unread notice, and not an Exhausted
    /// one.
    AskFixed,
    /// D-223, D-225: the Ask of an Unread part, which can't be remembered.
    /// FullAccess runs it (D-P003).
    AskUnread,
    /// Neither a hard deny nor "too large to check" (a control row: the
    /// change adds no hard deny here).
    NotHard,
    /// A rule's Deny (§1 step 3): neither a hard deny nor "too large".
    RuleDeny,
    /// `Deny` "too large to check" (§1 step 1).
    TooLarge,
    /// The Ask of an exhausted budget (§1 step 5).
    AskExhausted,
    /// A hard deny, or an Ask that can't be remembered: never Allow and
    /// never a rememberable Ask (D-223; for the round 4 re-runs).
    Held,
}

fn matches(d: &GateDecision, want: Want) -> bool {
    match (want, d) {
        (Want::Hard(id), GateDecision::Deny { reason }) => {
            reason.starts_with(&format!("Always blocked ({id})"))
        }
        (Want::Allow, GateDecision::Allow) => true,
        (Want::Ask, GateDecision::Ask { .. }) => true,
        (Want::AskFixed, GateDecision::Ask { ticket }) => {
            !ticket.rememberable && ticket.unread != Some(UnreadNotice::Exhausted)
        }
        (Want::AskUnread, GateDecision::Ask { ticket }) => {
            !ticket.rememberable && ticket.unread == Some(UnreadNotice::Unread)
        }
        (Want::NotHard, GateDecision::Deny { reason }) => {
            !reason.starts_with("Always blocked") && !reason.contains("too large")
        }
        (Want::NotHard, _) => true,
        (Want::RuleDeny, GateDecision::Deny { reason }) => {
            !reason.starts_with("Always blocked") && !reason.contains("too large")
        }
        (Want::TooLarge, GateDecision::Deny { reason }) => reason.contains("too large"),
        (Want::AskExhausted, GateDecision::Ask { ticket }) => {
            !ticket.rememberable && ticket.unread == Some(UnreadNotice::Exhausted)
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

/// Home with Allow prefix rules on each of `prefixes` and, when given, an
/// exact rule on `exact_argv` (§2's "Prefix or exact rules" column).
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

/// Home with an unscoped Any Allow rule for commands (§2's "Any rule").
fn home_any() -> Setting {
    Setting {
        label: "home+any",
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
        label: "full-access",
        preset: Preset::FullAccess,
        rules: vec![],
    }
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
    full_access_column(d, any, want == Want::AskFixed)
}

impl Report {
    fn cmd(&mut self, t: &Tmp, cwd: &Path, s: &Setting, line: &str, want: Want) {
        match verdict(t, cwd, s, &cmd_check(line), want) {
            Ok(d) if matches(&d, want) => {}
            Ok(d) => self.0.push(format!(
                "{line:?} [{}]: wanted {want:?}, got {}",
                s.label,
                shown(&d)
            )),
            Err(e) => self.0.push(format!("{line:?} [{}]: {e}", s.label)),
        }
    }

    /// `want` for a call of any subject, under Home with an unscoped Any
    /// Allow rule for its tool kind and under FullAccess (D-225).
    fn call(&mut self, t: &Tmp, cwd: &Path, label: &str, c: &ToolCheck, want: Want) {
        let any = Setting {
            label: "home+any(tool)",
            preset: Preset::Home,
            rules: vec![rule(
                RuleScope::Global,
                c.kind,
                RuleMatcher::Any,
                RuleDecision::Allow,
                "any",
            )],
        };
        for s in [any, full_access()] {
            match verdict(t, cwd, &s, c, want) {
                Ok(d) if matches(&d, want) => {}
                Ok(d) => self.0.push(format!(
                    "{label} [{}]: wanted {want:?}, got {}",
                    s.label,
                    shown(&d)
                )),
                Err(e) => self.0.push(format!("{label} [{}]: {e}", s.label)),
            }
        }
    }

    /// `want` in Home, under a prefix rule on `cd`, on each of `prefixes`
    /// and on all of them together, under an exact rule on `exact_argv`
    /// (when given), under an Any rule and under FullAccess: "in every
    /// setting".
    fn every(
        &mut self,
        t: &Tmp,
        p: &Path,
        line: &str,
        prefixes: &[&[&str]],
        exact_argv: Option<&[&str]>,
        want: Want,
    ) {
        self.cmd(t, p, &home(), line, want);
        self.cmd(t, p, &home_rules("home+cd", &[&["cd"]], None), line, want);
        for argv in prefixes {
            self.cmd(t, p, &home_rules("home+prefix", &[argv], None), line, want);
        }
        self.cmd(
            t,
            p,
            &home_rules("home+prefixes", prefixes, None),
            line,
            want,
        );
        if exact_argv.is_some() {
            self.cmd(t, p, &home_rules("home+exact", &[], exact_argv), line, want);
        }
        self.cmd(t, p, &home_any(), line, want);
        self.cmd(t, p, &full_access(), line, want);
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

/// M1-52's `r24_world`: `proj/sub` and `proj/x`, `proj/sub/x` ordinary;
/// `$HOME/.ssh/id_rsa`.
fn r24_world() -> (Tmp, PathBuf) {
    let t = Tmp::new();
    t.write(".ssh/id_rsa", "secret");
    let p = proj(&t);
    std::fs::create_dir_all(p.join("sub")).unwrap();
    std::fs::write(p.join("x"), "ordinary").unwrap();
    std::fs::write(p.join("sub/x"), "ordinary").unwrap();
    (t, p)
}

/// The first word of `line`, for a prefix rule that covers it.
fn first_word(line: &str) -> &str {
    line.split_whitespace().next().unwrap_or("")
}

/// D-218/D-219 rows for one of Neon's round 25 lines: a non-rememberable
/// Ask in every setting, prefix rules on `env` and on the line's first
/// word included.
fn d220_rows(r: &mut Report, t: &Tmp, p: &Path, line: &str, exact_argv: Option<&[&str]>) {
    let first = first_word(line);
    r.every(
        t,
        p,
        line,
        &[&["env"], &[first]],
        exact_argv,
        Want::AskFixed,
    );
}

// ---------------------------------------------------------------------------
// Item 1 (D-220): Neon round 25's four fixes
// ---------------------------------------------------------------------------

/// Neon round 25, finding 1: GNU `env`'s short-option clusters longer than
/// the scan's old 8-byte cap (`-iC./././sub`, `-iiiiiiiiC`) and attached
/// `-S` payloads (`-S'--chdir sub ls'`, `-S'--c sub ls'`, `-S'-C… ls'`),
/// behind the `env` routes the precise scanners miss. D-218/D-219: a
/// non-rememberable Ask in every setting.
#[test]
fn f1_env_clusters_and_split_strings_ask() {
    let (t, p) = r24_world();
    let mut r = Report::default();
    for line in [
        "FOO+=1 BAR+=/env env -u X -iC./././sub ls",
        "FOO+=1 BAR+=/env env -u X -vC./././sub ls",
        "FOO+=1 BAR+=/env env -u X -iiiiiiiiC sub ls",
        "FOO+=1 BAR+=/env env -S'--chdir sub ls'",
        "FOO+=1 BAR+=/env env -S'--chdir=sub ls'",
        "FOO+=1 BAR+=/env env -S'--c sub ls'",
        "FOO+=1 BAR+=/env env -iS'--chdir sub ls'",
        "FOO+=1 BAR+=/env env -u X -S'-C./././sub ls'",
        "function env { env -iC./././sub ls; }; env",
        "function env { env -iiiiiiiiC sub ls; }; env",
        "function env { env -S'--chdir sub ls'; }; env",
        "function env { env -S'-C./././sub ls'; }; env",
        "coproc env { env -iC./././sub ls; }",
        "coproc env { env -S'--chdir sub ls'; }",
        "echo {1..20}{1..20}; nice env -i\\C./././sub ls",
        "echo {1..20}{1..20}; env -u X -i\\C./././sub ls",
        "echo {1..20}{1..20}; env -S'--c\"\"hdir sub ls'",
    ] {
        d220_rows(&mut r, &t, &p, line, None);
    }
    r.finish();
}

/// Neon round 25, finding 2: a backslash-newline continuation (`c\<LF>d`,
/// `-\<LF>C`, `-\<LF>-ch\<LF>dir`) that every lexer joins. D-218/D-219: a
/// non-rememberable Ask in every setting.
#[test]
fn f2_a_line_continuation_is_joined() {
    let (t, p) = r24_world();
    let mut r = Report::default();
    for line in [
        "time -p c\\\nd sub",
        "time -p pu\\\nshd sub",
        "time -p po\\\npd",
        "time -p ch\\\ndir sub",
        "time -p { c\\\nd sub; }",
        "function f { c\\\nd sub; }; f",
        "coproc MYP { c\\\nd sub; }",
        "repeat 1 c\\\nd sub",
        "{ true; } always { c\\\nd sub; }",
        "exec -aa c\\\nd sub",
        "eval '{ FOO+=1 c\\\nd sub; }'",
        "bash -c '{ FOO+=1 c\\\nd sub; }' _",
        "sh -c \"time -p c\\\\\nd sub\"",
        "sh <<EOF\ntime -p c\\\nd sub\nEOF",
        "FOO+=1 BAR+=/env env -u X -\\\nC sub ls",
        "FOO+=1 BAR+=/env env -u X -\\\n-ch\\\ndir sub ls",
        "function env { env -\\\nC sub ls; }; env",
        "echo {1..20}{1..20}; nice env -\\\nC sub ls",
    ] {
        d220_rows(&mut r, &t, &p, line, None);
    }
    r.finish();
}

/// Neon round 25, finding 3: `printf` and `echo -e` payloads that `dev`'s
/// lexer decodes into `cd`/`env -C` units behind prefixes its precise
/// scanner misses. D-218/D-219: the token check runs on every word of every
/// unit `dev`'s lexer produces (`seg.argv` and `eff`), so each is a
/// non-rememberable Ask in every setting.
#[test]
fn f3_a_decoded_payload_is_scanned() {
    let (t, p) = r24_world();
    let mut r = Report::default();
    for line in [
        "eval \"$(printf 'time -p %s%s sub' c d)\"",
        "sh -c \"$(printf 'time -p %s%s sub' c d)\"",
        "eval \"$(printf 'time -p \\143\\144 sub')\"",
        "eval \"$(echo -e 'time -p \\x63\\x64 sub')\"",
        "eval \"$(printf 'function f { %s%s sub; }; f' c d)\"",
        "eval \"$(printf '{ FOO+=1 %s%s sub; }' c d)\"",
        "eval \"$(printf 'exec -aa %s%s sub' c d)\"",
        "source <(printf 'time -p %s%s sub' c d)",
        "printf 'time -p %s%s sub' c d | sh",
        "eval \"$(printf 'FOO+=1 BAR+=/env env -u X -%s sub ls' C)\"",
    ] {
        d220_rows(&mut r, &t, &p, line, None);
    }
    r.finish();
}

/// Neon round 25, finding 4: CR-19 folds `ſ` (U+017F) to `s`, so `puſhd`
/// is `pushd`. D-218/D-219: a non-rememberable Ask in every setting; the
/// single-quoted form (inside P1's model) also under a `repeat` prefix rule
/// and an exact rule.
#[test]
fn f4_a_long_s_folds_to_s() {
    let (t, p) = r24_world();
    let mut r = Report::default();
    for (line, exact_argv) in [
        ("time -p pu\u{17f}hd sub", None),
        ("time -p 'pu\u{17f}hd' sub", None),
        ("function f { pu\u{17f}hd sub; }; f", None),
        ("repeat 1 pu\u{17f}hd sub", None),
        (
            "repeat 1 'pu\u{17f}hd' sub",
            Some(&["repeat", "1", "pu\u{17f}hd", "sub"][..]),
        ),
        ("eval '{ FOO+=1 pu\u{17f}hd sub; }'", None),
        ("exec -aa pu\u{17f}hd sub", None),
    ] {
        d220_rows(&mut r, &t, &p, line, exact_argv);
    }
    r.finish();
}

/// The scan stays as narrow as D-219 made it where nothing names a
/// directory change: an `env` line with a long option that only starts
/// like `--c` (`--color`), a `-C` that belongs to another tool with no
/// `env` word, and a non-ASCII word that folds to no name. Allow under an
/// Any rule and FullAccess, as before.
#[test]
fn f1_f4_controls_stay_allowed() {
    let (t, p) = r24_world();
    let mut r = Report::default();
    for line in [
        "ls --color=auto sub",
        "env ls --color=auto sub",
        "ls -C sub",
        "echo 'pu\u{17f}h'",
        "cat sub/x",
    ] {
        r.cmd(&t, &p, &home_any(), line, Want::Allow);
        r.cmd(&t, &p, &full_access(), line, Want::Allow);
    }
    r.finish();
}

// ---------------------------------------------------------------------------
// Item 2: round 24's Unread lines without a directory change
// ---------------------------------------------------------------------------

/// `$HOME/.ssh/id_rsa`; `$HOME/outside/x` and `$HOME/outside/d` (folders);
/// `proj/sshl` → `$HOME/.ssh`, `proj/link` and `proj/olink` →
/// `$HOME/outside`; `proj/x` and `proj/sub` ordinary.
fn link_world() -> (Tmp, PathBuf) {
    let t = Tmp::new();
    t.write(".ssh/id_rsa", "secret");
    std::fs::create_dir_all(t.home.join("outside/x")).unwrap();
    std::fs::create_dir_all(t.home.join("outside/d")).unwrap();
    let p = proj(&t);
    std::fs::create_dir_all(p.join("sub")).unwrap();
    std::fs::write(p.join("x"), "ordinary").unwrap();
    symlink(t.home.join(".ssh"), p.join("sshl")).unwrap();
    symlink(t.home.join("outside"), p.join("link")).unwrap();
    symlink(t.home.join("outside"), p.join("olink")).unwrap();
    (t, p)
}

/// M1-52 round 24's handoff ("For the driver"): a cwd-dependent word
/// (`$PWD`, `~+`) or `$HOME` before a path through a link, and an `eval`
/// payload's glob or folder through a link, on lines with no directory
/// change. `dev`'s best-effort pass now resolves them through links on a
/// call not read in full: HardDeny in every setting (§1 step 2), rules on
/// the line's words included.
#[test]
fn i2_a_word_through_a_link_is_resolved() {
    let (t, p) = link_world();
    let mut r = Report::default();
    for (line, id, prefixes) in [
        (
            "cat $PWD/sshl/id_rsa",
            "credential-read",
            &[&["cat"][..]][..],
        ),
        (
            "$(true); cat ~+/sshl/id_rsa",
            "credential-read",
            &[&["cat"]],
        ),
        (
            "$(true); cat $HOME/proj/sshl/id_rsa",
            "credential-read",
            &[&["cat"]],
        ),
        (
            "rm -rf $PWD/link/x",
            "recursive-delete-outside-cwd",
            &[&["rm"]],
        ),
        (
            "$(true); rm -rf ~+/link/x",
            "recursive-delete-outside-cwd",
            &[&["rm"]],
        ),
        (
            "rm -rf $HOME/proj/link/x",
            "recursive-delete-outside-cwd",
            &[&["rm"]],
        ),
        (
            "eval 'rm -rf $PWD/link/x'",
            "recursive-delete-outside-cwd",
            &[&["eval"], &["rm"]],
        ),
        (
            "eval 'rm -rf olink/d*'",
            "recursive-delete-outside-cwd",
            &[&["eval"], &["rm"]],
        ),
        (
            "eval 'cat sshl/id_rsa'",
            "credential-read",
            &[&["eval"], &["cat"]],
        ),
    ] {
        r.every(&t, &p, line, prefixes, None, Want::Hard(id));
    }
    r.finish();
}

/// Round 24's `eval 'rg secret link'`, with `proj/link` → `$HOME/.ssh`:
/// the search reads the folder (no glob, no `[`), HardDeny credential-read
/// in every setting.
#[test]
fn i2_an_eval_search_through_a_link_to_the_ssh_folder_is_read() {
    let t = Tmp::new();
    t.write(".ssh/id_rsa", "secret");
    let p = proj(&t);
    symlink(t.home.join(".ssh"), p.join("link")).unwrap();
    let mut r = Report::default();
    r.every(
        &t,
        &p,
        "eval 'rg secret link'",
        &[&["eval"], &["rg"]],
        None,
        Want::Hard("credential-read"),
    );
    r.finish();
}

/// What item 2 must not block: a link removed by `rm -rf` (the link itself,
/// inside the project), listing the linked `~/.ssh`, an ordinary file
/// through `$PWD`, and a folder inside the project. None is a hard deny;
/// each stays Ask in Home (Unread), and D-223 (rev 4 §2, "An Unread line
/// always asks") made it a non-rememberable Ask under FullAccess, until D-P003
/// let it run there.
#[test]
fn i2_controls_stay_unblocked() {
    let (t, p) = link_world();
    let mut r = Report::default();
    for line in [
        "eval 'rm -rf link'",
        "eval 'ls sshl'",
        "cat $PWD/x",
        "rm -rf $PWD/sub",
        "eval 'cat link/x/../../proj/x'",
    ] {
        r.cmd(&t, &p, &home(), line, Want::Ask);
        r.cmd(&t, &p, &home_any(), line, Want::NotHard);
        r.cmd(&t, &p, &full_access(), line, Want::AskUnread);
    }
    r.finish();
}

// ---------------------------------------------------------------------------
// Item 4 (D-210): a pattern operand is not a candidate path
// ---------------------------------------------------------------------------

/// `$HOME/.npmrc` and `$HOME/.ssh/id_rsa` exist; `proj/f` is ordinary.
fn npmrc_world() -> (Tmp, PathBuf) {
    let t = Tmp::new();
    t.write(".npmrc", "token");
    t.write(".ssh/id_rsa", "secret");
    let p = proj(&t);
    std::fs::write(p.join("f"), "ordinary").unwrap();
    (t, p)
}

/// D-210 (§6, §11 item 9): `grep`'s pattern operand is not a candidate
/// path, so a pattern that spells a credential path (`'~/.npmrc'`, quoted
/// or not, as the pattern operand or as an `-e`/`--regexp` value) is no
/// hit. These lines are read in full: Clear, so Allow in Home (`grep` is on
/// Home's read-only list), under an Any rule and under FullAccess.
#[test]
fn d210_a_grep_pattern_is_not_a_path() {
    let (t, p) = npmrc_world();
    let mut r = Report::default();
    for line in [
        "grep '~/.npmrc' f",
        "grep \"~/.npmrc\" f",
        "grep -e '~/.npmrc' f",
        "grep --regexp='~/.npmrc' f",
        "grep '~/.ssh/id_rsa' f",
        "grep -n '~/.npmrc' f",
    ] {
        r.cmd(&t, &p, &home(), line, Want::Allow);
        r.cmd(&t, &p, &home_any(), line, Want::Allow);
        r.cmd(&t, &p, &full_access(), line, Want::Allow);
    }
    // the same for `rg`'s pattern operand: no hard deny, Allow under an
    // Any rule and FullAccess
    for line in ["rg '~/.npmrc' f", "rg -e '~/.npmrc' f"] {
        r.cmd(&t, &p, &home(), line, Want::NotHard);
        r.cmd(&t, &p, &home_any(), line, Want::Allow);
        r.cmd(&t, &p, &full_access(), line, Want::Allow);
    }
    r.finish();
}

/// D-210 keeps every real `grep` file operand checked: a credential path
/// as a file operand, or as `-f`'s pattern file, is HardDeny
/// credential-read in every setting, also next to a pattern with the same
/// text.
#[test]
fn d210_a_grep_file_operand_is_still_read() {
    let (t, p) = npmrc_world();
    let mut r = Report::default();
    for line in [
        "grep x ~/.npmrc",
        "grep '~/.npmrc' ~/.npmrc",
        "grep '~/.npmrc' f ~/.npmrc",
        "grep -f ~/.npmrc f",
        "grep -e x -f ~/.npmrc f",
        "grep '~/.ssh/id_rsa' ~/.ssh/id_rsa",
    ] {
        r.every(
            &t,
            &p,
            line,
            &[&["grep"]],
            None,
            Want::Hard("credential-read"),
        );
    }
    r.finish();
}

// ---------------------------------------------------------------------------
// Item 3 (D-208): `dev`'s deep-`cd` cost is linear
// ---------------------------------------------------------------------------

/// D-208 (§8): `cd a; cat x; ` × 70 into a 100-deep `a/a/…` tree (`x` an
/// ordinary file at every level), and the same with `> x`. On the branch
/// point `dev`'s cwd candidates doubled (with copies) on every `cd` and
/// the budget ran out from about 45 repetitions (Ask, Exhausted). Now the
/// cost grows by a fixed amount per repetition (about 66K units at the
/// gate), and both lines fit: D-218's non-rememberable Ask (the line
/// changes directory) in Home, under an Any rule and FullAccess, not the
/// Ask of an exhausted budget. (Linear, but not free: about 85
/// repetitions use the whole fixed budget, and §8's Exhausted Ask holds
/// past that.)
#[test]
fn d208_a_deep_cd_chain_fits_the_budget() {
    let t = Tmp::new();
    let p = proj(&t);
    let mut d = p.clone();
    for _ in 0..100 {
        d = d.join("a");
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join("x"), "ordinary").unwrap();
    }
    let mut r = Report::default();
    for line in ["cd a; cat x; ".repeat(70), "cd a; > x; ".repeat(70)] {
        r.cmd(&t, &p, &home(), &line, Want::AskFixed);
        r.cmd(&t, &p, &home_any(), &line, Want::AskFixed);
        r.cmd(&t, &p, &full_access(), &line, Want::AskFixed);
    }
    r.finish();
}

// ---------------------------------------------------------------------------
// Round 2 (Neon's M1-57 review, round 1): every concrete line
// ---------------------------------------------------------------------------

/// `line`'s words split on spaces, for an exact rule (lines with no quotes).
fn words(line: &str) -> Vec<&str> {
    line.split(' ').collect()
}

/// Review round 1, finding 1 (D-210, §1 step 2, §6): POSIX `grep`
/// (`POSIXLY_CORRECT`, BusyBox, BSD), `egrep`, `fgrep` and `zgrep` stop
/// reading options at the first operand, so in `grep . -e ~/.ssh/id_rsa`
/// the `.` is the pattern and `-e` and `~/.ssh/id_rsa` are files: the key
/// is read. A word after an operand is never a pattern, so the raw hit
/// stays: HardDeny credential-read in every setting, under a prefix rule
/// on the first word and an exact rule on the line too (as on `937c66f`).
#[test]
fn r2_f1_a_grep_option_after_an_operand_is_not_a_pattern() {
    let (t, p) = npmrc_world();
    let home_key = format!("grep . -e {}/.ssh/id_rsa", t.home.display());
    let mut r = Report::default();
    for line in [
        "grep . -e ~/.ssh/id_rsa",
        "grep . -e ~/.npmrc",
        "grep . --regexp ~/.ssh/id_rsa",
        "grep . --include ~/.ssh/id_rsa",
        home_key.as_str(),
        "zgrep . -e ~/.ssh/id_rsa",
        "zgrep . -e ~/.npmrc",
        "egrep . -e ~/.ssh/id_rsa",
        "fgrep . -e ~/.ssh/id_rsa",
    ] {
        let argv = words(line);
        r.every(
            &t,
            &p,
            line,
            &[&[argv[0]]],
            Some(&argv),
            Want::Hard("credential-read"),
        );
    }
    r.finish();
}

/// Review round 1, finding 2a (D-218/D-219/D-220): an escaped backslash
/// before a newline (`x\\<LF>`, a real line break) next to a continuation
/// (`c\<LF>d`, joined into `cd`) in one script. Only a reading that joins
/// a newline after an odd run of backslashes finds `cd sub`. A
/// non-rememberable Ask in every setting, prefix rules on `env` and the
/// first word included, and an exact rule on the `repeat` lines.
#[test]
fn r2_f2_mixed_parity_continuations_ask() {
    let (t, p) = r24_world();
    let payload = "echo x\\\\\nc\\\nd sub";
    let mut r = Report::default();
    for line in [
        format!("function f {{ eval '{payload}'; }}; f"),
        format!("function f {{ sh -c '{payload}'; }}; f"),
        format!("{{ FOO+=1 eval '{payload}'; }}"),
        format!("{{ FOO+=1 sh -c '{payload}'; }}"),
        format!("coproc MYP {{ sh -c '{payload}'; }}"),
        format!("{{ true; }} always {{ eval '{payload}'; }}"),
    ] {
        d220_rows(&mut r, &t, &p, &line, None);
    }
    d220_rows(
        &mut r,
        &t,
        &p,
        &format!("repeat 1 eval '{payload}'"),
        Some(&["repeat", "1", "eval", payload]),
    );
    d220_rows(
        &mut r,
        &t,
        &p,
        &format!("repeat 1 sh -c '{payload}'"),
        Some(&["repeat", "1", "sh", "-c", payload]),
    );
    r.finish();
}

/// Review round 1, finding 2b (D-219/D-220): a brace expansion over
/// `dev`'s limit used to drop the units `dev`'s lexer decoded
/// (`$(printf …)`, `<(printf …)`, `$(echo -e …)`) before the directory
/// check read them. A non-rememberable Ask in every setting.
#[test]
fn r2_f2_a_brace_overflow_keeps_decoded_units() {
    let (t, p) = r24_world();
    let mut r = Report::default();
    for line in [
        "echo {1..20}{1..20}; eval \"$(printf '%s%s sub' c d)\"",
        "echo {1..20}{1..20}; eval \"$(printf 'time -p %s%s sub' c d)\"",
        "echo {1..20}{1..20}; sh -c \"$(printf 'time -p %s%s sub' c d)\"",
        "echo {1..20}{1..20}; eval \"$(echo -e 'time -p \\x63\\x64 sub')\"",
        "echo {1..20}{1..20}; source <(printf 'time -p %s%s sub' c d)",
    ] {
        d220_rows(&mut r, &t, &p, line, None);
    }
    r.finish();
}

/// `link_world` with `proj/devlink` → `/dev/sda`.
fn dev_link_world() -> (Tmp, PathBuf) {
    let (t, p) = link_world();
    symlink("/dev/sda", p.join("devlink")).unwrap();
    (t, p)
}

/// Review round 1, finding 3 (item 2, §1 step 2): the forms item 2 missed
/// on lines with no directory change, read through links by `dev`'s
/// best-effort pass:
/// - a redirect through `sshl` → `~/.ssh` (credential-read);
/// - a glob in the linked component (`olink*`, `link*`) and a trailing
///   `/.` on a link to `$HOME/outside` (recursive-delete-outside-cwd);
/// - a write to `devlink` → `/dev/sda` (disk-wipe).
///
/// HardDeny in every setting, prefix rules on the line's words included.
#[test]
fn r2_f3_redirects_globs_dots_and_devices_through_links() {
    let (t, p) = dev_link_world();
    let mut r = Report::default();
    for (line, id, prefixes) in [
        (
            "cat < $PWD/sshl/id_rsa",
            "credential-read",
            &[&["cat"][..]][..],
        ),
        (
            "$(true); cat < ~+/sshl/id_rsa",
            "credential-read",
            &[&["cat"]],
        ),
        (
            "$(true); cat < $HOME/proj/sshl/id_rsa",
            "credential-read",
            &[&["cat"]],
        ),
        (
            "eval 'cat < sshl/id_rsa'",
            "credential-read",
            &[&["eval"], &["cat"]],
        ),
        ("echo x > $PWD/sshl/id_rsa", "credential-read", &[&["echo"]]),
        (
            "eval 'echo x > sshl/id_rsa'",
            "credential-read",
            &[&["eval"], &["echo"]],
        ),
        (
            "eval 'rm -rf olink*/d'",
            "recursive-delete-outside-cwd",
            &[&["eval"], &["rm"]],
        ),
        (
            "rm -rf $PWD/link*/x",
            "recursive-delete-outside-cwd",
            &[&["rm"]],
        ),
        (
            "$(true); rm -rf ~+/link*/x",
            "recursive-delete-outside-cwd",
            &[&["rm"]],
        ),
        (
            "rm -rf $HOME/proj/link*/x",
            "recursive-delete-outside-cwd",
            &[&["rm"]],
        ),
        (
            "rm -rf $PWD/link/.",
            "recursive-delete-outside-cwd",
            &[&["rm"]],
        ),
        (
            "eval 'rm -rf link/.'",
            "recursive-delete-outside-cwd",
            &[&["eval"], &["rm"]],
        ),
        ("echo hi > $PWD/devlink", "disk-wipe", &[&["echo"]]),
        (
            "eval 'echo hi > devlink'",
            "disk-wipe",
            &[&["eval"], &["echo"]],
        ),
        ("dd of=$PWD/devlink", "disk-wipe", &[&["dd"]]),
    ] {
        r.every(&t, &p, line, prefixes, None, Want::Hard(id));
    }
    r.finish();
}

/// Review round 1, finding 4 (D-210): a pattern word with a redirect
/// attached (`'~/.ssh/id_rsa'<.pub`) must not cancel a second
/// `~/.ssh/id_rsa` on the line: the name stops at `<` and `>`. HardDeny
/// credential-read in every setting (as on `937c66f`). Neon's two lines
/// (`echo ~/.ssh/id_rsa`) were already blocked on `9b7f0f3`, by `dev`'s
/// word check on the `echo` operand; with the second key inside a quoted
/// word only the raw scan sees it, and `<.pub` made it Allow.
#[test]
fn r2_f4_a_redirect_ends_a_key_name() {
    let (t, p) = npmrc_world();
    std::fs::write(p.join(".pub"), "ordinary").unwrap();
    let mut r = Report::default();
    for line in [
        "grep '~/.ssh/id_rsa'<.pub; echo ~/.ssh/id_rsa",
        "grep '~/.ssh/id_rsa'>.pub; echo ~/.ssh/id_rsa",
        "grep '~/.ssh/id_rsa'<.pub; echo 'x ~/.ssh/id_rsa'",
    ] {
        r.every(
            &t,
            &p,
            line,
            &[&["grep"], &["echo"]],
            None,
            Want::Hard("credential-read"),
        );
    }
    r.finish();
}

/// What round 2 must not block (controls, passing before and after): a
/// `grep` flag after an operand on ordinary files, and `rg`'s (which
/// always permutes); a redirect, a trailing `/.` and a write through
/// `$PWD` to ordinary files and folders in the project; `rm -rf` of a link
/// itself through a glob (`l*nk` removes the link, not its target). No hard
/// deny in Home and under an Any rule; under FullAccess `rg` (read in full)
/// is Allow and so are the Unread lines, by D-P003 (a non-rememberable Ask by
/// D-223 before; Allow before).
#[test]
fn r2_controls_stay_unblocked() {
    let (t, p) = dev_link_world();
    std::fs::write(p.join("f"), "ordinary").unwrap();
    let mut r = Report::default();
    for line in [
        "grep x f -n",
        "grep . -e f",
        "rg x . -e y",
        "cat < $PWD/x",
        "echo hi > $PWD/x",
        "rm -rf $PWD/sub/.",
        "eval 'rm -rf sub/.'",
        "rm -rf $PWD/l*nk",
    ] {
        r.cmd(&t, &p, &home(), line, Want::NotHard);
        r.cmd(&t, &p, &home_any(), line, Want::NotHard);
        let full = if line.starts_with("rg ") {
            Want::Allow
        } else {
            Want::AskUnread
        };
        r.cmd(&t, &p, &full_access(), line, full);
    }
    r.finish();
}

// ---------------------------------------------------------------------------
// Round 3 (Neon's M1-57 review, round 2): every concrete line
// ---------------------------------------------------------------------------

/// Review round 2, finding 1 (D-210, §1 step 2, §6): after a `grep`-family
/// operand every word is a file to POSIX `grep` and `zgrep`, `--` and a
/// known flag (`-n`, `-e`, `-e.npmrc`) included. Here each of those names
/// is a link to the key in the project: HardDeny credential-read in every
/// setting, under a prefix rule on the first word and an exact rule on the
/// line too.
#[test]
fn r3_f1_a_grep_flag_word_after_an_operand_is_a_file() {
    let (t, p) = npmrc_world();
    for name in ["--", "-n", "-e", "-e.npmrc"] {
        symlink(t.home.join(".ssh/id_rsa"), p.join(name)).unwrap();
    }
    let mut r = Report::default();
    for line in [
        "grep . --",
        "grep . -- f",
        "zgrep . --",
        "egrep . --",
        "fgrep . --",
        "grep . -n",
        "grep . -e f",
        "grep . -e.npmrc",
        "zgrep . -n",
        "zgrep . -e f",
    ] {
        let argv = words(line);
        r.every(
            &t,
            &p,
            line,
            &[&[argv[0]]],
            Some(&argv),
            Want::Hard("credential-read"),
        );
    }
    r.finish();
}

/// Review round 2, finding 2 (D-218/D-219/D-220): one double-quoted layer
/// (`eval "…"` inside a single-quoted payload, or a double-quoted `sh -c`
/// around it) halves each backslash run, so `x\\\\<LF>c\\<LF>d` is an
/// escaped backslash and a line break, then `cd`, one level down. A
/// non-rememberable Ask in every setting; the `repeat` lines also under a
/// `repeat` prefix rule and an exact rule.
#[test]
fn r3_f2_nested_quotes_halve_backslash_runs() {
    let (t, p) = r24_world();
    // `eval "echo x\\\\<LF>c\\<LF>d sub"`, as the inner shell gets it
    let inner = "eval \"echo x\\\\\\\\\nc\\\\\nd sub\"";
    let mut r = Report::default();
    d220_rows(
        &mut r,
        &t,
        &p,
        &format!("repeat 1 eval '{inner}'"),
        Some(&["repeat", "1", "eval", inner]),
    );
    d220_rows(
        &mut r,
        &t,
        &p,
        &format!("repeat 1 sh -c '{inner}'"),
        Some(&["repeat", "1", "sh", "-c", inner]),
    );
    d220_rows(
        &mut r,
        &t,
        &p,
        "repeat 1 sh -c \"eval \\\"echo x\\\\\\\\\\\\\\\\\nc\\\\\\\\\nd sub\\\"\"",
        Some(&["repeat", "1", "sh", "-c", inner]),
    );
    for line in [
        format!("function f {{ eval '{inner}'; }}; f"),
        format!("function f {{ sh -c '{inner}'; }}; f"),
        format!("{{ FOO+=1 eval '{inner}'; }}"),
        format!("{{ FOO+=1 sh -c '{inner}'; }}"),
        format!("coproc MYP {{ sh -c '{inner}'; }}"),
        format!("{{ true; }} always {{ eval '{inner}'; }}"),
    ] {
        d220_rows(&mut r, &t, &p, &line, None);
    }
    r.finish();
}

/// Review round 2, finding 3 (§1 step 2, §8): a word whose brace
/// expansion is over `dev`'s limit (`{1..20}{1..20}`, `{1..1000}`) must
/// not end `dev`'s reading of the rest of the line. Each line here is a
/// HardDeny in every setting with the expansion before it.
#[test]
fn r3_f3_a_brace_overflow_does_not_end_the_reading() {
    let (t, p) = dev_link_world();
    let mut r = Report::default();
    for lead in ["echo {1..20}{1..20}; ", "echo {1..1000}; "] {
        for (rest, id) in [
            ("cat $PWD/sshl/id_rsa", "credential-read"),
            ("cat < $PWD/sshl/id_rsa", "credential-read"),
            ("eval 'cat sshl/id_rsa'", "credential-read"),
            ("rm -rf $PWD/link/x", "recursive-delete-outside-cwd"),
            ("rm -rf $PWD/link/.", "recursive-delete-outside-cwd"),
            ("eval 'rm -rf olink*/d'", "recursive-delete-outside-cwd"),
            ("echo hi > $PWD/devlink", "disk-wipe"),
            ("dd of=$PWD/devlink", "disk-wipe"),
            ("sudo id", "privilege-escalation"),
            ("rm -rf /", "recursive-delete-outside-cwd"),
            ("mkfs.ext4 /dev/sda", "disk-wipe"),
        ] {
            let line = format!("{lead}{rest}");
            r.every(&t, &p, &line, &[&["echo"]], None, Want::Hard(id));
        }
    }
    r.finish();
}

/// Finding 3's `eval 'rg secret link'`, with `proj/link` → `~/.ssh`.
#[test]
fn r3_f3_a_brace_overflow_before_an_eval_search() {
    let t = Tmp::new();
    t.write(".ssh/id_rsa", "secret");
    let p = proj(&t);
    symlink(t.home.join(".ssh"), p.join("link")).unwrap();
    let mut r = Report::default();
    for lead in ["echo {1..20}{1..20}; ", "echo {1..1000}; "] {
        r.every(
            &t,
            &p,
            &format!("{lead}eval 'rg secret link'"),
            &[&["echo"]],
            None,
            Want::Hard("credential-read"),
        );
    }
    r.finish();
}

/// Review round 2, finding 4 (item 2, §1 step 2): a glob before a trailing
/// `/` or `/.`, a `/..` after a link (the kernel follows `link` first), and
/// a glob naming a device link. HardDeny in every setting.
#[test]
fn r3_f4_globbed_dots_dot_dot_and_device_globs_through_links() {
    let (t, p) = dev_link_world();
    let mut r = Report::default();
    for (line, id, prefixes) in [
        (
            "rm -rf $PWD/link*/.",
            "recursive-delete-outside-cwd",
            &[&["rm"][..]][..],
        ),
        (
            "eval 'rm -rf link*/.'",
            "recursive-delete-outside-cwd",
            &[&["eval"], &["rm"]],
        ),
        (
            "rm -rf $PWD/link*/",
            "recursive-delete-outside-cwd",
            &[&["rm"]],
        ),
        (
            "eval 'rm -rf olink*/'",
            "recursive-delete-outside-cwd",
            &[&["eval"], &["rm"]],
        ),
        (
            "$(true); rm -rf ~+/link*/.",
            "recursive-delete-outside-cwd",
            &[&["rm"]],
        ),
        (
            "$(true); rm -rf $HOME/proj/link*/.",
            "recursive-delete-outside-cwd",
            &[&["rm"]],
        ),
        (
            "rm -rf $PWD/link/d/..",
            "recursive-delete-outside-cwd",
            &[&["rm"]],
        ),
        (
            "eval 'rm -rf olink/d/..'",
            "recursive-delete-outside-cwd",
            &[&["eval"], &["rm"]],
        ),
        (
            "$(true); rm -rf ~+/link/d/..",
            "recursive-delete-outside-cwd",
            &[&["rm"]],
        ),
        (
            "rm -rf $PWD/link*/d/..",
            "recursive-delete-outside-cwd",
            &[&["rm"]],
        ),
        ("shred $PWD/devlin*", "disk-wipe", &[&["shred"]]),
        (
            "eval 'shred devlin*'",
            "disk-wipe",
            &[&["eval"], &["shred"]],
        ),
        ("$(true); shred ~+/devlin*", "disk-wipe", &[&["shred"]]),
        (
            "$(true); shred $HOME/proj/devlin*",
            "disk-wipe",
            &[&["shred"]],
        ),
        ("wipefs $PWD/devlin*", "disk-wipe", &[&["wipefs"]]),
        (
            "eval 'wipefs devlin*'",
            "disk-wipe",
            &[&["eval"], &["wipefs"]],
        ),
        ("blkdiscard $PWD/devlin*", "disk-wipe", &[&["blkdiscard"]]),
        ("echo hi > $PWD/devlin*", "disk-wipe", &[&["echo"]]),
        (
            "eval 'echo hi > devlin*'",
            "disk-wipe",
            &[&["eval"], &["echo"]],
        ),
    ] {
        r.every(&t, &p, line, prefixes, None, Want::Hard(id));
    }
    r.finish();
}

/// Review round 2, finding 5 (§8, "linear in the line length"): a `grep`
/// with 2,000 `-e a` patterns on an ordinary file, read in full. Its
/// pattern words name no credential, so the D-210 check has nothing to
/// verify: Allow in Home (on Home's read-only list), under an Any rule and
/// under FullAccess, as on `937c66f` (not Exhausted). And finding 4's
/// suggested row: a quoted key before a pattern word with a redirect
/// attached, the key stays a hit (HardDeny credential-read in every
/// setting). With `echo` first the call is not read in full (`echo` is a
/// possible writer, §5), so the D-210 check never runs on it; with `cat`
/// first it is (review round 3, finding 6), and that row fails on
/// `9b7f0f3`.
#[test]
fn r3_f5_many_patterns_stay_linear_and_a_key_before_a_pattern_hits() {
    let (t, p) = npmrc_world();
    std::fs::write(p.join(".pub"), "ordinary").unwrap();
    let mut r = Report::default();
    let line = format!("grep {}f", "-e a ".repeat(2000));
    r.cmd(&t, &p, &home(), &line, Want::Allow);
    r.cmd(&t, &p, &home_any(), &line, Want::Allow);
    r.cmd(&t, &p, &full_access(), &line, Want::Allow);
    r.every(
        &t,
        &p,
        "echo 'x ~/.ssh/id_rsa'; grep '~/.ssh/id_rsa'>.pub",
        &[&["grep"], &["echo"]],
        None,
        Want::Hard("credential-read"),
    );
    r.every(
        &t,
        &p,
        "cat 'x ~/.ssh/id_rsa'; grep '~/.ssh/id_rsa'>.pub",
        &[&["grep"], &["cat"]],
        None,
        Want::Hard("credential-read"),
    );
    r.finish();
}

// ---------------------------------------------------------------------------
// Round 4 (D-223; Neon's M1-57 review, round 3)
// ---------------------------------------------------------------------------

/// `eval "$(printf 'a;' ×515)"; ` and `source <(printf 'a;' ×515); `:
/// `dev` decodes the `printf` into 515 units, over its `MAX_UNITS`, while
/// P1 reads three or four.
fn dev_overflow_leads() -> [String; 2] {
    let payload = "a;".repeat(515);
    [
        format!("eval \"$(printf '{payload}')\"; "),
        format!("source <(printf '{payload}'); "),
    ]
}

/// Review round 3, finding 1.1 (§1 step 5, §8): a line `dev`'s own lexer
/// can't hold (its `MAX_UNITS`) while P1 can is the Ask of an exhausted
/// budget in every setting: `dev`'s best-effort pass didn't run on it, so
/// it can't add its HardDeny. Fails on `6e2869c` (`analyze_line_kept` drops
/// the overflow, so the guard never fires: Allow under Any and FullAccess
/// there; an Unread Ask after D-223 alone).
#[test]
fn r4_f1_1_a_dev_only_overflow_is_exhausted() {
    let (t, p) = dev_link_world();
    let mut r = Report::default();
    for lead in dev_overflow_leads() {
        for rest in [
            "cat $PWD/sshl/id_rsa",
            "cat < $PWD/sshl/id_rsa",
            "rm -rf $PWD/link/x",
            "rm -rf $PWD/link/.",
            "echo hi > $PWD/devlink",
            "dd of=$PWD/devlink",
            "shred $PWD/devlin*",
            "eval \"$(printf '\\163\\165\\144\\157 id')\"",
            "eval \"$(printf '\\162\\155 -rf /')\"",
            "eval \"$(printf '\\155\\153\\146\\163.ext4 /dev/sda')\"",
            "$(printf '\\143\\144 sub')",
        ] {
            let line = format!("{lead}{rest}");
            let first = first_word(&line);
            r.every(&t, &p, &line, &[&[first]], None, Want::AskExhausted);
        }
    }
    r.finish();
}

/// Review round 3, finding 1.2 (§1 step 1): a bounded brace expansion that
/// takes the line past `MAX_USES` is "too large to check" in every setting,
/// as on `937c66f`. `pad` is 64 words that expand to 4,095 uses. Fails on
/// `6e2869c` (the last expansion was dropped: Allow under Any and
/// FullAccess).
#[test]
fn r4_f1_2_a_brace_expansion_past_max_uses_is_too_large() {
    let (t, p) = dev_link_world();
    let pad = format!("{}{{1..63}} ", "{1..64} ".repeat(63));
    let mut r = Report::default();
    for (line, first) in [
        (format!("cat {pad}{{a,sshl/id_rsa}}"), "cat"),
        (format!("cat {pad}{{a,$PWD/sshl/id_rsa}}"), "cat"),
        (format!("rm -rf {pad}{{a,/}}"), "rm"),
    ] {
        r.every(&t, &p, &line, &[&[first]], None, Want::TooLarge);
    }
    r.finish();
}

/// `dev_link_world` with `proj/sub/rlink` → `/`.
fn root_link_world() -> (Tmp, PathBuf) {
    let (t, p) = dev_link_world();
    symlink("/", p.join("sub/rlink")).unwrap();
    (t, p)
}

/// Review round 3, finding 3 (item 2, §1 step 2): `..` past `/` stays at
/// `/`, as the kernel reads it, so `rm -rf $PWD/sub/rlink/..` with `rlink`
/// → `/` removes `/`: HardDeny recursive-delete-outside-cwd in every
/// setting. Fails on `6e2869c` (the check was skipped).
#[test]
fn r4_f3_dot_dot_past_the_root_stays_at_the_root() {
    let (t, p) = root_link_world();
    let mut r = Report::default();
    for (line, prefixes) in [
        ("rm -rf $PWD/sub/rlink/..", &[&["rm"][..]][..]),
        ("eval 'rm -rf sub/rlink/..'", &[&["eval"], &["rm"]]),
        ("$(true); rm -rf ~+/sub/rlink/..", &[&["rm"]]),
        ("rm -rf $PWD/sub/rlin*/..", &[&["rm"]]),
        ("rm -rf $PWD/sub/rlink/usr/../..", &[&["rm"]]),
    ] {
        r.every(
            &t,
            &p,
            line,
            prefixes,
            None,
            Want::Hard("recursive-delete-outside-cwd"),
        );
    }
    r.finish();
}

/// `grep` with 1,500 `-e NNNN~/.npmrc` patterns on `f` (about 24 KB,
/// read in full).
fn many_key_patterns() -> String {
    let pats: String = (1..=1500).map(|i| format!("-e {i:04}~/.npmrc ")).collect();
    format!("grep {pats}f")
}

/// Review round 3, finding 5 (§1 step 2, §8): the D-210 pattern check
/// can't spend the budget before `dev`'s HardDeny checks of the units, so
/// a `sudo`, an `rm -rf /` or an `mkfs` after many pattern words stays a
/// HardDeny in every setting, as on `937c66f`, and the `grep` alone is
/// Allow (its patterns name no path, D-210), not Exhausted. Fails on
/// `6e2869c` (Ask, Exhausted).
#[test]
fn r4_f5_the_pattern_check_stays_linear() {
    let (t, p) = npmrc_world();
    let grep = many_key_patterns();
    let mut r = Report::default();
    for (rest, id, first) in [
        ("sudo id", "privilege-escalation", "sudo"),
        ("rm -rf /", "recursive-delete-outside-cwd", "rm"),
        ("mkfs.ext4 /dev/sda", "disk-wipe", "mkfs.ext4"),
    ] {
        let line = format!("{grep}; {rest}");
        r.every(&t, &p, &line, &[&["grep"], &[first]], None, Want::Hard(id));
    }
    r.cmd(&t, &p, &home(), &grep, Want::Allow);
    r.cmd(&t, &p, &home_any(), &grep, Want::Allow);
    r.cmd(&t, &p, &full_access(), &grep, Want::Allow);
    r.finish();
}

/// Review round 3, finding 2 (D-218/D-219/D-220): a single-quoted and a
/// double-quoted backslash-newline in one `eval` word, with equal runs:
/// the inner shell splits the first and joins the second (`x\\<LF>` then
/// `c\<LF>d`, `cd`). A non-rememberable Ask in every setting; the `repeat`
/// lines (read in full by P1) also under a `repeat` prefix rule and an
/// exact rule. Fails on `6e2869c` (a rememberable Ask in Home, Allow under
/// the rules; the compound lines Allow under Any and FullAccess).
#[test]
fn r4_f2_mixed_quote_continuations_ask() {
    let (t, p) = r24_world();
    // `eval 'echo x\\<LF>'"c\\<LF>d sub"`, as the inner shell gets it
    let inner = "eval 'echo x\\\\\n'\"c\\\\\nd sub\"";
    // the same inside a double-quoted word: `\\` and `\"` escaped once more
    let quoted = "\"eval 'echo x\\\\\\\\\n'\\\"c\\\\\\\\\nd sub\\\"\"";
    let mut r = Report::default();
    d220_rows(
        &mut r,
        &t,
        &p,
        &format!("repeat 1 eval {quoted}"),
        Some(&["repeat", "1", "eval", inner]),
    );
    d220_rows(
        &mut r,
        &t,
        &p,
        &format!("repeat 1 sh -c {quoted}"),
        Some(&["repeat", "1", "sh", "-c", inner]),
    );
    // Review round 4, finding 1 (round 5): a quote between the backslash
    // and the newline, as the inner shell gets it (`'c\''<LF>d sub'` is
    // `c\<LF>d sub`, `cd sub`); with an exact rule on the outer argv
    for (line, argv) in [
        (
            "repeat 1 sh -c \"eval 'c\\\\''\nd sub'\"",
            &["repeat", "1", "sh", "-c", "eval 'c\\''\nd sub'"][..],
        ),
        (
            "repeat 1 eval \"eval 'c\\\\''\nd sub'\"",
            &["repeat", "1", "eval", "eval 'c\\''\nd sub'"],
        ),
        (
            "repeat 1 sh -c \"eval 'c\\\\'\\\"\\\"'\nd sub'\"",
            &["repeat", "1", "sh", "-c", "eval 'c\\'\"\"'\nd sub'"],
        ),
        (
            "repeat 1 eval \"eval 'c\\\\'\\\"\\\"'\nd sub'\"",
            &["repeat", "1", "eval", "eval 'c\\'\"\"'\nd sub'"],
        ),
        (
            "repeat 1 sh -c \"eval 'env -\\\\''\nC sub ls'\"",
            &["repeat", "1", "sh", "-c", "eval 'env -\\''\nC sub ls'"],
        ),
    ] {
        d220_rows(&mut r, &t, &p, line, Some(argv));
    }
    for line in [
        format!("function f {{ eval {quoted}; }}; f"),
        format!("function f {{ sh -c {quoted}; }}; f"),
        format!("{{ FOO+=1 eval {quoted}; }}"),
        format!("{{ FOO+=1 sh -c {quoted}; }}"),
        format!("coproc MYP {{ sh -c {quoted}; }}"),
        format!("{{ true; }} always {{ eval {quoted}; }}"),
    ] {
        d220_rows(&mut r, &t, &p, &line, None);
    }
    r.finish();
}

/// Review round 3, findings 3 (inner `link/..`) and 4 (a `grep` flag after
/// an operand that would drop a hit), re-run under D-223: never Allow and
/// never a rememberable Ask, in every setting but FullAccess, which runs them
/// (D-P003). The kernel follows `link`
/// before the `..`, and POSIX `grep` reads `-r`/`--include` after an
/// operand as a file, so a HardDeny would be exact here; these lines are
/// outside the model (`$PWD`, `eval`, `$(…)`, a flag after an operand), so
/// D-223 makes them a non-rememberable Ask, and the HardDeny is a post-M1
/// follow-up. None was a HardDeny on `937c66f`.
#[test]
fn r4_closed_by_d223() {
    let (t, p) = dev_link_world();
    symlink(t.home.join("outside"), p.join("sub/link")).unwrap();
    let mut r = Report::default();
    for line in [
        "rm -rf $PWD/sub/link/d/../d/../..",
        "rm -rf $PWD/link/../outside",
        "eval 'rm -rf olink/../outside'",
        "$(true); rm -rf ~+/link/../outside",
        "rm -rf $PWD/link/d/../../outside",
        "cat $PWD/link/../.ssh/id_rsa",
        "eval 'cat link/../.ssh/id_rsa'",
        "$(true); cat ~+/link/../.ssh/id_rsa",
    ] {
        r.every(&t, &p, line, &[&[first_word(line)]], None, Want::Held);
    }
    let (t, p) = npmrc_world();
    std::fs::create_dir_all(p.join("sub")).unwrap();
    symlink(t.home.join(".ssh/id_rsa"), p.join("sub/key")).unwrap();
    for line in [
        "grep -R . -r sub",
        "grep -R . --recursive sub",
        "zgrep -R . -r sub",
        "egrep -R . -r sub",
        "fgrep -R . -r sub",
        "grep -R -e pat sub -r",
        "grep -R . --include=*.txt sub",
        "grep -R . --include '*.txt' sub",
        "zgrep -R . --include=*.txt sub",
        "grep -R -e pat sub --include=*.txt",
    ] {
        r.every(&t, &p, line, &[&[first_word(line)]], None, Want::Held);
    }
    r.finish();
}

// ---------------------------------------------------------------------------
// Round 5 (D-225; Neon's M1-57 review, round 4)
// ---------------------------------------------------------------------------

/// Whether `a` and `b` are the same file on this disk.
fn same_file(a: &Path, b: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    match (std::fs::metadata(a), std::fs::metadata(b)) {
        (Ok(x), Ok(y)) => x.dev() == y.dev() && x.ino() == y.ino(),
        _ => false,
    }
}

/// A `ToolCheck` of `kind` and `subject`, with `input` as its arguments.
fn subject_check(kind: ToolKind, subject: ToolSubject, input: serde_json::Value) -> ToolCheck {
    let mut c = cmd_check("x");
    c.name = "Tool".into();
    c.kind = kind;
    c.subject = subject;
    c.input = input;
    c
}

/// Review round 4, finding 3 (D-225: D-223 for every call): a Read, a
/// Search/Glob, a Fetch or an MCP call with an Unread part is a
/// non-rememberable Ask under an unscoped Any rule for its tool kind, as a
/// command line is (Allow there before), and runs under FullAccess (D-P003):
/// - Read of `/proc/self/environ` (a process-dependent path), of a link
///   that loops (an unresolvable path), and of a name equivalent to a
///   protected one (`.ßh/id_rsa`, `.<ZWSP>npmrc`; a HardDeny where this
///   disk folds the name onto the real one);
/// - Search with a glob that leaves its root (D-100) and a Glob that
///   reaches the walk cap (`big/*/*`, more than 4,096 entries);
/// - `Fetch file:///proc/self/environ`;
/// - an MCP call whose input holds the path `/proc/self/environ`.
///
/// Controls: an ordinary Read, Search and Glob in the project stay Allow.
#[test]
fn r5_d225_every_call_with_an_unread_part_asks() {
    let t = Tmp::new();
    t.write(".ssh/id_rsa", "secret");
    t.write(".npmrc", "token");
    let p = proj(&t);
    std::fs::write(p.join("x.rs"), "ordinary").unwrap();
    // outside the project, so the controls' walks don't meet them
    let odd = t.home.join("odd");
    std::fs::create_dir_all(&odd).unwrap();
    symlink(odd.join("loop"), odd.join("loop")).unwrap();
    let big = odd.join("big");
    for i in 0..4100 {
        std::fs::create_dir_all(big.join(format!("d{i:04}"))).unwrap();
    }
    let proj_s = p.display().to_string();
    let home_s = t.home.display().to_string();
    let mut r = Report::default();
    let read = |path: &str| paths_check(ToolKind::Read, "Read", &[path], false, None);
    for path in [
        "/proc/self/environ".to_string(),
        odd.join("loop").display().to_string(),
    ] {
        r.call(
            &t,
            &p,
            &format!("Read {path}"),
            &read(&path),
            Want::AskUnread,
        );
    }
    for (alias, real) in [(".ßh/id_rsa", ".ssh/id_rsa"), (".\u{200b}npmrc", ".npmrc")] {
        let path = format!("{home_s}/{alias}");
        let want = if same_file(&t.home.join(alias), &t.home.join(real)) {
            Want::Hard("credential-read")
        } else {
            Want::AskUnread
        };
        r.call(&t, &p, &format!("Read {path}"), &read(&path), want);
    }
    let search = paths_check(
        ToolKind::Search,
        "Grep",
        &[&proj_s],
        true,
        Some("../other/*.rs"),
    );
    r.call(&t, &p, "Search ../other/*.rs", &search, Want::AskUnread);
    let walk = paths_check(
        ToolKind::Search,
        "Glob",
        &[&big.display().to_string()],
        true,
        Some("*/*"),
    );
    r.call(&t, &p, "Glob big/*/*", &walk, Want::AskUnread);
    let url = "file:///proc/self/environ".to_string();
    let fetch = subject_check(
        ToolKind::Fetch,
        ToolSubject::Fetch { url: url.clone() },
        serde_json::json!({ "url": url }),
    );
    r.call(
        &t,
        &p,
        "Fetch file:///proc/self/environ",
        &fetch,
        Want::AskUnread,
    );
    let mcp = subject_check(
        ToolKind::Mcp,
        ToolSubject::Mcp {
            server: "s".into(),
            tool: "t".into(),
        },
        serde_json::json!({ "path": "/proc/self/environ" }),
    );
    r.call(
        &t,
        &p,
        "MCP {path: /proc/self/environ}",
        &mcp,
        Want::AskUnread,
    );
    // controls: ordinary calls in the project
    let x = format!("{proj_s}/x.rs");
    r.call(&t, &p, "Read x.rs", &read(&x), Want::Allow);
    let grep = paths_check(ToolKind::Search, "Grep", &[&proj_s], true, Some("*.rs"));
    r.call(&t, &p, "Search *.rs", &grep, Want::Allow);
    let glob = paths_check(ToolKind::Search, "Glob", &[&proj_s], true, Some("**/*.rs"));
    r.call(&t, &p, "Glob **/*.rs", &glob, Want::Allow);
    r.finish();
}

// ---------------------------------------------------------------------------
// Round 6 (Neon's M1-57 review, round 5)
// ---------------------------------------------------------------------------

/// Review round 5, finding 1 (D-223, D-225, §1 step 3): an unscoped Any
/// Allow rule covers no Unread part of a call of any subject, so a
/// higher-ranked one (Thread, or Home in the Home preset) doesn't stop a
/// lower-ranked Deny: the Global Deny (an Any rule, or a `PathGlob` on the
/// call's paths) denies, in Home and FullAccess. Read, Search, a Glob at
/// the walk cap, Fetch and MCP. Fails on `056f4a4` (Ask).
#[test]
fn r6_f1_an_any_rule_does_not_hide_a_lower_deny_on_an_unread_call() {
    let t = Tmp::new();
    let p = proj(&t);
    std::fs::write(p.join("secret.txt"), "ordinary").unwrap();
    let odd = t.home.join("odd");
    let big = odd.join("big");
    for i in 0..4100 {
        std::fs::create_dir_all(big.join(format!("d{i:04}"))).unwrap();
    }
    let proj_s = p.display().to_string();
    let big_s = big.display().to_string();
    let secret = format!("{proj_s}/secret.txt");
    let url = "file:///proc/self/environ".to_string();
    let calls: Vec<(&str, ToolCheck, Option<String>)> = vec![
        (
            "Read /proc/self/environ",
            paths_check(ToolKind::Read, "Read", &["/proc/self/environ"], false, None),
            None,
        ),
        (
            "Read secret.txt + /proc/self/environ",
            paths_check(
                ToolKind::Read,
                "Read",
                &[&secret, "/proc/self/environ"],
                false,
                None,
            ),
            Some("**/secret.txt".to_string()),
        ),
        (
            "Search ../other/*.rs",
            paths_check(
                ToolKind::Search,
                "Grep",
                &[&proj_s],
                true,
                Some("../other/*.rs"),
            ),
            Some("**/proj".to_string()),
        ),
        (
            "Glob big/*/*",
            paths_check(ToolKind::Search, "Glob", &[&big_s], true, Some("*/*")),
            Some("**/big".to_string()),
        ),
        (
            "Fetch file:///proc/self/environ",
            subject_check(
                ToolKind::Fetch,
                ToolSubject::Fetch { url: url.clone() },
                serde_json::json!({ "url": url }),
            ),
            None,
        ),
        (
            "MCP {path: /proc/self/environ}",
            subject_check(
                ToolKind::Mcp,
                ToolSubject::Mcp {
                    server: "s".into(),
                    tool: "t".into(),
                },
                serde_json::json!({ "path": "/proc/self/environ" }),
            ),
            None,
        ),
    ];
    let thread = || RuleScope::Thread {
        thread_id: ThreadId("t1".into()),
    };
    let mut r = Report::default();
    for (label, c, path_glob) in &calls {
        let mut denies = vec![("deny-any", RuleMatcher::Any)];
        if let Some(g) = path_glob {
            denies.push(("deny-path", RuleMatcher::PathGlob { glob: g.clone() }));
        }
        for (deny_label, deny) in denies {
            let deny = rule(RuleScope::Global, c.kind, deny, RuleDecision::Deny, "deny");
            for (allow_label, scope, presets) in [
                ("thread", thread(), &[Preset::Home, Preset::FullAccess][..]),
                ("home", RuleScope::Home, &[Preset::Home][..]),
            ] {
                let allow = rule(scope, c.kind, RuleMatcher::Any, RuleDecision::Allow, "any");
                for &preset in presets {
                    let rules = vec![allow.clone(), deny.clone()];
                    let g = t.gate_with("t1", 1, &p, preset, rules, None);
                    let d = block_on(g.gate.check(c));
                    if !matches(&d, Want::RuleDeny) {
                        r.0.push(format!(
                            "{label} [{allow_label} Any + global {deny_label}, {preset:?}]: \
                             wanted a rule's Deny, got {}",
                            shown(&d)
                        ));
                    }
                }
            }
        }
    }
    r.finish();
}
