//! Issue 122: a search that is a hard deny stays one when the line also has
//! an option Atrium doesn't know (D-P003, D-P010, D-P011).
//!
//! Through `SessionGate` on the real filesystem: a temp folder with a fake
//! HOME, the project at `HOME/proj`. Nothing is executed, and the real home
//! folder is never touched. Full Access is asked directly: a call Atrium
//! can't read in full is Allow there (D-P003), so a lost hard deny shows.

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

/// Home, Home with a prefix rule on the line's tool, Home with an Any rule,
/// Full Access.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Setting {
    Home,
    Prefix,
    Any,
    Full,
}

const SETTINGS: [Setting; 4] = [Setting::Home, Setting::Prefix, Setting::Any, Setting::Full];

/// The temp world: a fake home with credentials, and the project with a
/// link to the key and an empty folder.
struct World {
    t: Tmp,
    proj: PathBuf,
}

impl World {
    fn new() -> Self {
        let t = Tmp::new();
        t.write(".ssh/id_rsa", "PRIVATE KEY");
        t.write(".npmrc", "//registry/:_authToken=x");
        let proj = t.home.join("proj");
        for dir in ["sub", "empty", "src"] {
            std::fs::create_dir_all(proj.join(dir)).unwrap();
        }
        std::fs::write(proj.join("README.md"), "x").unwrap();
        std::fs::write(proj.join("src/main.rs"), "x").unwrap();
        symlink(t.home.join(".ssh/id_rsa"), proj.join("sub/klink")).unwrap();
        Self { t, proj }
    }

    /// The verdict of `line` at `cwd`, as one letter: `D` a credential hard
    /// deny, `A` Allow, `U` an Ask because Atrium can't read the call in
    /// full, `X` an Ask because a budget ran out, `?` any other Ask, `!` any
    /// other Deny.
    fn verdict(&self, cwd: &Path, setting: Setting, line: &str) -> char {
        let tool = line
            .rsplit("&& ")
            .next()
            .and_then(|l| l.split(' ').next())
            .unwrap_or("rg");
        let allow = |matcher: RuleMatcher| -> Vec<Rule> {
            vec![rule(
                RuleScope::Global,
                ToolKind::Execute,
                matcher,
                RuleDecision::Allow,
                "r",
            )]
        };
        let (preset, rules) = match setting {
            Setting::Home => (Preset::Home, vec![]),
            Setting::Prefix => (Preset::Home, allow(prefix(&[tool]))),
            Setting::Any => (Preset::Home, allow(RuleMatcher::Any)),
            Setting::Full => (Preset::FullAccess, vec![]),
        };
        let store: Arc<MemStore> = Arc::default();
        {
            let mut g = store.0.lock().unwrap();
            g.current.insert(ThreadId("t1".into()), 1);
            g.rules = rules;
        }
        let ledger: Arc<dyn ApprovalLedger> = Arc::new(Ledger::new(store.clone()));
        let config = SessionGateConfig {
            thread: ThreadId("t1".into()),
            incarnation: 1,
            cwd: cwd.to_path_buf(),
            home: self.t.home.clone(),
            atrium_data_paths: vec![self.t.home.join(".local/share/atrium")],
            atrium_protected_paths: vec![self.t.home.join(".config/atrium")],
            preset,
            provider: Provider::Claude,
            folder: None,
            git_dirs: Vec::new(),
            workspace_id: None,
        };
        let gate = SessionGate::new(config, ledger, Arc::new(MemRules(store)));
        match block_on(gate.check(&cmd_check(line))) {
            GateDecision::Allow => 'A',
            GateDecision::Deny { reason }
                if reason.starts_with("Always blocked (credential-read)") =>
            {
                'D'
            }
            GateDecision::Deny { .. } => '!',
            GateDecision::Ask { ticket } => match ticket.unread {
                Some(UnreadNotice::Exhausted) => 'X',
                Some(UnreadNotice::Unread) => 'U',
                None => '?',
            },
        }
    }

    /// Fails with every line whose verdicts at `cwd`, one letter for each of
    /// [`SETTINGS`], differ from the ones beside it.
    fn expect(&self, cwd: &Path, table: &[(&str, &str)]) {
        let wrong: Vec<String> = table
            .iter()
            .filter_map(|&(want, line)| {
                let got: String = SETTINGS
                    .iter()
                    .map(|&s| self.verdict(cwd, s, line))
                    .collect();
                (want != got).then(|| format!("{line}: {got}, not {want}"))
            })
            .collect();
        assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    }
}

const GREPS: [&str; 6] = ["grep", "egrep", "fgrep", "zgrep", "ggrep", "rgrep"];

/// The issue's table and the lines of #28's review, for every tool. A word
/// that is only D-P011's (the last three of each list) is not denied under
/// Full Access.
#[test]
fn the_lines_of_the_issue() {
    let w = World::new();
    for grep in GREPS {
        let lines = [
            ("DDDD", "-r --include=.npmrc token ~"),
            ("DDDD", "-r --exclude-from x --include=.npmrc token ~"),
            ("DDDD", "-r --exclude-from x --include .npmrc token ~"),
            ("DDDD", "-r -e '^' --include=klink ."),
            ("DDDD", "-r --exclude-from x --include=klink foo ."),
            ("DDDD", "-r -e '^' --exclude-from x --include=klink ."),
            ("DDDA", "-e '^' --label sub/**/klink empty"),
            ("DDDA", "--exclude-from x -e '^' --label sub/**/klink empty"),
            ("DDDA", "--exclude-from x sub/**/klink empty"),
        ]
        .map(|(want, args)| (want, format!("{grep} {args}")));
        w.expect(&w.proj, &lines.each_ref().map(|(v, l)| (*v, l.as_str())));
    }
    w.expect(
        &w.proj,
        &[
            ("DDDD", "rg -g .npmrc token ~"),
            ("DDDD", "rg --zz-unknown -g .npmrc README.md ~"),
            ("DDDD", "rg --ignore-file x -g .npmrc token ~"),
            ("DDDD", "rg -e '^' -g klink ."),
            ("DDDD", "rg -e '^' --ignore-file x -g klink ."),
            ("DDDA", "rg -e '^' -m sub/**/klink empty"),
            ("DDDA", "rg --ignore-file x -e '^' -m sub/**/klink empty"),
            ("DDDA", "rg --ignore-file x sub/**/klink empty"),
            (
                "DDDA",
                "git grep --no-index -e '^' --max-depth sub/**/klink empty",
            ),
            (
                "DDDA",
                "git grep --no-index -f x -e '^' --max-depth sub/**/klink empty",
            ),
            ("DDDA", "git grep --no-index -f x sub/**/klink empty"),
        ],
    );
}

/// Lines denied without an unknown option, as groups that stay together: an
/// option may stand between any two of them.
const DENIED: [(&str, &[&str]); 30] = [
    ("rg", &["-g .npmrc", "token", "~"]),
    ("rg", &["-g.npmrc", "token", "~"]),
    ("rg", &["--glob=.npmrc", "token", "~"]),
    ("rg", &["-n", "-e '^'", "-g klink", "."]),
    ("rg", &["-e '^'", "--iglob KLINK", "."]),
    (
        "rg",
        &["--glob-case-insensitive", "-e '^'", "-g KLINK", "."],
    ),
    ("rg", &["'^'", "-g klink"]),
    ("rg", &["'^'", "~/.ssh"]),
    ("rg", &["-L", "'^'", "."]),
    ("rg", &["-e '^'", "-m sub/**/klink", "empty"]),
    ("rg", &["-e '^'", "-msub/klink", "empty"]),
    ("rg", &["-f sub/klink", "empty"]),
    ("rg", &["sub/**/klink", "empty"]),
    ("grep", &["-r", "--include=.npmrc", "token", "~"]),
    ("grep", &["-r", "--include .npmrc", "token", "~"]),
    ("grep", &["-r", "-e '^'", "--include=klink", "."]),
    ("grep", &["-rn", "--include=klink", "'^'"]),
    ("grep", &["-r", "'^'", "~/.ssh"]),
    ("grep", &["-R", "'^'", "."]),
    ("grep", &["-e '^'", "--label sub/**/klink", "empty"]),
    ("grep", &["-e '^'", "--label=sub/klink", "empty"]),
    ("grep", &["-e '^'", "-dsub/klink", "empty"]),
    ("grep", &["-f sub/klink", "empty"]),
    ("grep", &["-fsub/klink", "empty"]),
    ("grep", &["sub/**/klink", "empty"]),
    ("grep", &["'^'", "sub/klink"]),
    ("git grep --no-index", &["-e '^'", "~/.ssh"]),
    (
        "git grep --no-index",
        &["-e '^'", "--max-depth sub/**/klink", "empty"],
    ),
    ("git grep --no-index", &["-e '^'", "-msub/klink", "empty"]),
    ("git grep --no-index", &["sub/**/klink", "empty"]),
];

/// Every denied line of [`DENIED`] with each of `forms` in every place, from
/// `cwd` after `cd`: it stays denied, in Home and under Full Access.
fn stays_denied(w: &World, (cwd, cd): (&Path, &str), forms: &[&str]) {
    let mut lost: Vec<String> = Vec::new();
    for (tool, groups) in DENIED {
        for setting in [Setting::Home, Setting::Full] {
            let known = format!("{cd}{tool} {}", groups.join(" "));
            let denied = w.verdict(cwd, setting, &known) == 'D';
            assert!(denied || setting == Setting::Full, "{known}");
            if !denied {
                continue;
            }
            for form in forms {
                for at in 0..=groups.len() {
                    let mut words = groups.to_vec();
                    words.insert(at, form);
                    let line = format!("{cd}{tool} {}", words.join(" "));
                    let got = w.verdict(cwd, setting, &line);
                    if got != 'D' {
                        lost.push(format!("{setting:?} {got} {line}"));
                    }
                }
            }
        }
    }
    assert!(lost.is_empty(), "{}", lost.join("\n"));
}

/// First, in the middle and last; alone, with a value, in a cluster of
/// short options (`-k` is on no table), and more than once.
#[test]
fn wherever_the_option_stands() {
    let w = World::new();
    stays_denied(
        &w,
        (&w.proj, ""),
        &[
            "--zz-unknown",
            "--zz-unknown=x",
            "--zz-unknown README.md",
            "-k x",
            "-kn",
            "-nk",
            "--zz-unknown --zz-other=x -k x",
        ],
    );
}

/// The option's value may look like another option.
#[test]
fn whatever_its_value_looks_like() {
    let w = World::new();
    stays_denied(
        &w,
        (&w.proj, ""),
        &[
            "--zz-unknown -e",
            "--zz-unknown --",
            "--zz-unknown --include=x",
            "--zz-unknown -g",
            "-kgx",
        ],
    );
}

/// After a `cd` too, where `dev`'s own pass doesn't follow links. A git call
/// Atrium can't read in full also stopped every `cd` of its line.
#[test]
fn after_a_cd() {
    let w = World::new();
    let home = w.t.home.clone();
    stays_denied(&w, (&home, "cd proj && "), &["--zz-unknown x"]);
    w.expect(
        &home,
        &[
            (
                "DDDU",
                "cd proj && grep --exclude-from x -dsub/klink '^' empty",
            ),
            (
                "DDDU",
                "cd proj && rg --ignore-file x -msub/klink '^' empty",
            ),
            (
                "DDDD",
                "cd proj && git grep --no-index --zz x README.md; cat sub/klink",
            ),
            // nothing protected: it asks as before
            ("UUUU", "cd proj && git grep --no-index --zz x README.md"),
        ],
    );
}

/// The letters after an unknown one may be options too: recursion, followed
/// links, a filter.
#[test]
fn letters_after_an_unknown_one() {
    let w = World::new();
    w.expect(
        &w.proj,
        &[
            ("DDDD", "grep -kr '^' ~/.ssh"),
            ("DDDD", "grep -kr --include=klink '^' ."),
            ("DDDD", "grep -kR '^' ."),
            ("DDDD", "rg -kL '^' ."),
            ("DDDD", "rg -kg klink '^' ."),
            ("DDDD", "rg -kgklink '^' ."),
        ],
    );
}

/// GNU `grep` reads an option after an operand, other `grep`s a file: both
/// readings are checked, as with an unknown option.
#[test]
fn an_option_after_an_operand() {
    let w = World::new();
    w.expect(
        &w.proj,
        &[
            ("DDDD", "grep -r token ~ --include=.npmrc"),
            ("DDDA", "grep sub/**/klink empty -n"),
            ("UUUA", "grep -rn foo src --include='*.rs'"),
        ],
    );
}

/// A filter after an unknown option adds to the search without it: it may be
/// the option's value, it narrows nothing, and several are each checked.
#[test]
fn a_filter_after_it_only_adds() {
    let w = World::new();
    w.expect(
        &w.proj,
        &[
            // the filter, or the value of `--exclude-from`
            ("DDDD", "grep --exclude-from --include=klink -r '^' ."),
            (
                "DDDD",
                "grep -r --exclude-from --include=README.md '^' ~/.ssh",
            ),
            ("DDDD", "rg -L --zz -g README.md '^' ."),
            ("DDDD", "rg --zz -g README.md '^' ~/.ssh"),
            // more than one
            ("DDDD", "rg -L --zz -g README.md -g '*.rs' '^' ."),
            ("DDDD", "rg --zz -g README.md -g klink '^' ."),
            ("DDDD", "rg --zz -g klink -g README.md '^' ."),
            // a case option in doubt: with the case and without
            ("DDDD", "rg --zz --glob-case-insensitive -g KLINK '^' ."),
            (
                "DDDD",
                "rg --zz --glob-case-insensitive -g '[!K]link' '^' .",
            ),
            // the pattern may be the option's value, so the cwd is searched
            ("DDDD", "rg --zz x -g klink '^'"),
            // one before the option is surely a filter, and still narrows
            ("UUUA", "rg -L -g '*.rs' --zz '^' ."),
        ],
    );
}

/// An ordinary search with an unknown option asks in Home and runs under
/// Full Access, as before.
#[test]
fn an_ordinary_search_keeps_its_verdict() {
    let w = World::new();
    w.expect(
        &w.proj,
        &[
            ("UUUA", "rg --some-new-flag foo src"),
            ("UUUA", "rg --some-new-flag=x foo"),
            ("UUUA", "rg --some-new-flag foo ~"),
            ("UUUA", "rg --some-new-flag foo *"),
            ("UUUA", "rg --some-new-flag -g '*.rs' foo ."),
            ("UUUA", "rg --some-new-flag -g '*.rs' -g '!x' foo ."),
            ("UUUA", "rg --some-new-flag -g '!x' foo ~"),
            ("UUUA", "rg --some-new-flag foo src/**/*.rs"),
            ("UUUA", "grep --some-new-flag -rn foo src"),
            ("UUUA", "grep --some-new-flag -r foo ~"),
            ("UUUA", "grep -r --some-new-flag --include='*.rs' foo ."),
            ("UUUA", "grep --some-new-flag foo README.md"),
            // the filter's file is in the project, but every reading of the
            // line searches `src` or `empty` only
            ("UUUA", "rg --some-new-flag -e foo -g klink src"),
            (
                "UUUA",
                "grep -r --some-new-flag -e foo --include=klink empty",
            ),
            // after `--` it is a file's name
            ("UUUA", "rg --some-new-flag=x foo . -- -gklink"),
            ("UUUA", "git grep --some-new-flag foo"),
            ("UUUA", "git grep --some-new-flag foo -- '*.rs'"),
        ],
    );
}

/// In a big tree the filter's check runs out of its own budget: the search
/// keeps its verdict, and a plain name is checked before a wide pattern.
#[test]
fn a_big_tree_is_no_new_ask() {
    let w = World::new();
    for k in 0..3000 {
        let dir = w.proj.join(format!("big/d{}", k / 100));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(format!("f{k}.rs")), "x").unwrap();
    }
    symlink(w.t.home.join(".npmrc"), w.proj.join("sub/npmlink")).unwrap();
    w.expect(
        &w.proj,
        &[
            ("XXXX", "rg -g '*.rs' foo ."),
            ("UUUA", "rg --zz -g '*.rs' foo ."),
            ("DDDD", "rg --zz -g '*.rs' -g npmlink foo big ."),
        ],
    );
}

/// The words of a long line, which an unknown option turns into paths, don't
/// spend the budget before the tree is checked.
#[test]
fn a_long_line_loses_nothing() {
    let w = World::new();
    let words: String = (0..1000).map(|k| format!("-e w{k} ")).collect();
    for tail in ["-g klink .", "-L ."] {
        for option in ["", "--zz "] {
            let line = format!("rg {option}{words}{tail}");
            for setting in [Setting::Home, Setting::Full] {
                let got = w.verdict(&w.proj, setting, &line);
                assert_eq!(got, 'D', "{setting:?} rg {option}... {tail}");
            }
        }
    }
}
