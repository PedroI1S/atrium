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

use atrium_agents::{GateDecision, ToolGate};
use atrium_protocol::agent::{ToolKind, UnreadNotice};
use atrium_protocol::policy::{Preset, Rule, RuleDecision, RuleMatcher, RuleScope};
use common_adversarial::{Tmp, block_on, cmd_check, exact, prefix, rule};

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
    /// Neither a hard deny nor "too large to check" (a control row: the
    /// change adds no hard deny here).
    NotHard,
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
        (Want::NotHard, GateDecision::Deny { reason }) => {
            !reason.starts_with("Always blocked") && !reason.contains("too large")
        }
        (Want::NotHard, _) => true,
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

impl Report {
    fn cmd(&mut self, t: &Tmp, cwd: &Path, s: &Setting, line: &str, want: Want) {
        let g = t.gate_with("t1", 1, cwd, s.preset, s.rules.clone(), None);
        let d = block_on(g.gate.check(&cmd_check(line)));
        if !matches(&d, want) {
            self.0.push(format!(
                "{line:?} [{}]: wanted {want:?}, got {}",
                s.label,
                shown(&d)
            ));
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
/// each stays Ask in Home (Unread) and Allow under FullAccess.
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
        r.cmd(&t, &p, &full_access(), line, Want::Allow);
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
