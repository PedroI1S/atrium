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

/// How long the fake home's path is. A lookup costs its path's length, so the
/// long lines run out at other lengths with another build folder. Up to about
/// 70 bytes, that folder's path makes no difference.
const HOME_LEN: usize = 100;

impl World {
    fn new() -> Self {
        let mut t = Tmp::new();
        let name = HOME_LEN.saturating_sub(t.root.as_os_str().len() + 1);
        t.home = t.root.join("h".repeat(name.max(1)));
        for dir in [".local/share/atrium", ".config/atrium"] {
            std::fs::create_dir_all(t.home.join(dir)).unwrap();
        }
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
        self.judge(cwd, (preset, rules), line)
    }

    /// The same letter for a preset and rules of the test's own.
    fn judge(&self, cwd: &Path, (preset, rules): (Preset, Vec<Rule>), line: &str) -> char {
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
            // `src` is a tree once `-e` gives the pattern, even later
            ("UUUA", "rg src -e pat --some-new-flag -g klink"),
            ("UUUA", "grep -r src -e pat --some-new-flag --include=klink"),
            // no reading takes the glob for the pattern or a value
            ("UUUA", "rg --some-new-flag=x foo sub/**/*"),
            ("UUUA", "rg --some-new-flag -n foo sub/**/*"),
            ("UUUA", "rg --some-new-flag -e pat sub/**/*"),
            // here one does: `foo` is the option's value, the glob the pattern
            ("DDDA", "rg --some-new-flag foo -- sub/**/*"),
        ],
    );
}

/// The short options of each search that take a value. `f` and git's `O` name
/// a file.
const SHORT_VALUES: [(&str, &str); 6] = [
    ("rg", "efgtTmABCdjMEr"),
    ("grep", "efmABCdD"),
    ("egrep", "ef"),
    ("zgrep", "ef"),
    ("rgrep", "ef"),
    ("git grep --no-index", "efmABCO"),
];

/// A value attached behind an unknown option in one cluster (`-kfsub/klink`)
/// is what it is without that option: every option that takes a value, with
/// `=` too, behind a letter, a digit or any other character. After a `cd`
/// the best-effort pass, which reads every end of a word at the folder the
/// call starts in, doesn't hide what is lost. (The `é` is quoted, since §3
/// reads no line with a bare one.)
#[test]
fn a_value_attached_behind_an_unknown_letter() {
    let w = World::new();
    let home = w.t.home.clone();
    let mut lost: Vec<String> = Vec::new();
    let mut denied = [0usize; 4];
    // no filter but `g` selects the link in `.`
    for (value, place) in [
        ("sub/klink", "empty"),
        ("=sub/klink", "empty"),
        ("klink", "."),
    ] {
        for (tool, letters) in SHORT_VALUES {
            for letter in letters.chars() {
                for (n, setting) in SETTINGS.into_iter().enumerate() {
                    let line = |unknown: &str| {
                        format!("cd proj && {tool} -{unknown}{letter}{value} {place}")
                    };
                    if w.verdict(&home, setting, &line("")) != 'D' {
                        continue;
                    }
                    denied[n] += 1;
                    for unknown in ["k", "kn", "n.", "5%", "'\u{e9}'"] {
                        let got = w.verdict(&home, setting, &line(unknown));
                        if got != 'D' {
                            lost.push(format!("{setting:?} {got} {}", line(unknown)));
                        }
                    }
                }
            }
        }
    }
    assert!(lost.is_empty(), "{} lost\n{}", lost.len(), lost.join("\n"));
    // every value in the three presets; under Full Access the files (`f` in
    // six tools and `O`, with `=` and without) and the filter `g`
    assert!(
        denied[..3].iter().all(|&n| n >= 68) && denied[3] >= 15,
        "{denied:?} denied without the unknown letter"
    );

    let many = "k".repeat(100);
    w.expect(
        &w.proj,
        &[("DDDD", "cd .. && rg -.f.aws/credentials foo proj/empty")],
    );
    w.expect(
        &home,
        &[
            ("UUUU", "cd proj && rg -.fnothing foo empty"),
            ("DDDD", &format!("cd proj && rg -{many}fsub/klink empty")),
        ],
    );
}

/// The same for a long cluster: the readers that peel one letter by letter
/// stop after 64, and an unknown letter moves the others one further. `f`
/// takes a path, `e` a pattern, `m` a number. A `--` after an unknown option
/// may be its value, and one after `-e` is.
#[test]
fn a_value_attached_behind_many_letters() {
    let w = World::new();
    let home = w.t.home.clone();
    let mut lost: Vec<String> = Vec::new();
    let mut denied = 0;
    // (each length up to 130 was tried once, by hand)
    let lengths = [0, 1, 61, 62, 63, 64, 130];
    for (tool, letters) in [
        ("rg", "efm"),
        ("grep", "efm"),
        ("egrep", "f"),
        ("zgrep", "f"),
        ("rgrep", "f"),
        ("git grep --no-index", "efmO"),
    ] {
        for (letter, n) in letters.chars().flat_map(|l| lengths.map(|n| (l, n))) {
            // D-P011, which looks at the others, is off under Full Access
            let setting = match letter {
                'f' | 'O' => Setting::Full,
                _ => Setting::Home,
            };
            let known = "n".repeat(n);
            let clusters = [
                format!("k{known}"),
                format!("{}k{}", &known[..n / 2], &known[n / 2..]),
                format!("{known}k"),
                known.clone(),
            ];
            for (sure, words) in [("", &["", "--zz -- "][..]), ("-e -- ", &["-e -- "])] {
                let line = |words: &str, cluster: &str| {
                    format!("cd proj && {tool} {words}-{cluster}{letter}sub/klink empty")
                };
                if w.verdict(&home, setting, &line(sure, &known)) != 'D' {
                    continue;
                }
                denied += 1;
                let doubtful = words
                    .iter()
                    .flat_map(|words| clusters.iter().map(|c| line(words, c)));
                for line in doubtful {
                    let got = w.verdict(&home, setting, &line);
                    if got != 'D' {
                        lost.push(format!("{setting:?} {got} {n} {line}"));
                    }
                }
            }
        }
    }
    assert!(lost.is_empty(), "{} lost\n{}", lost.len(), lost.join("\n"));
    // up to 63 letters each, but `git grep -Osub/klink` behind a `-e --`
    assert!(denied >= 100, "{denied} denied");

    // more unknown letters than are looked at: they are one and the same
    for many in ["k".repeat(130), ".".repeat(130)] {
        for (setting, line) in [
            (Setting::Full, format!("rg -{many}fsub/klink empty")),
            (Setting::Home, format!("rg -{many}esub/klink empty")),
            (
                Setting::Full,
                format!("git grep --no-index -{many}fsub/klink empty"),
            ),
        ] {
            let got = w.verdict(&home, setting, &format!("cd proj && {line}"));
            assert_eq!(got, 'D', "{setting:?} {line}");
        }
    }
}

/// A filter that is sure to be one still narrows the links a cluster in
/// doubt may follow.
#[test]
fn a_sure_filter_narrows_the_doubt() {
    let w = World::new();
    w.expect(
        &w.proj,
        &[
            ("UUUA", "rg -g '*.rs' -L foo ."),
            ("UUUA", "rg -g '*.rs' -.L foo ."),
            ("DDDD", "rg -g '*link' -.L foo ."),
            ("DDDD", "rg -.L foo ."),
        ],
    );
}

/// `n` source files in `big` below `dir`, a hundred to a folder.
fn big_tree(dir: &Path, n: usize) {
    for k in 0..n {
        let dir = dir.join(format!("big/d{}", k / 100));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(format!("f{k}.rs")), "x").unwrap();
    }
}

/// A filter that selects the files of a big tree runs the budget out, and
/// the call asks, under Full Access too (D-P003): with the option as without
/// it. What a protected name or a plain name says is known before that.
#[test]
fn a_big_tree_asks_as_without_the_option() {
    let w = World::new();
    big_tree(&w.proj, 3000);
    symlink(w.t.home.join(".npmrc"), w.proj.join("sub/npmlink")).unwrap();
    w.expect(
        &w.proj,
        &[
            ("XXXX", "rg -g '*.rs' foo ."),
            ("XXXX", "rg --zz -g '*.rs' foo ."),
            ("XXXX", "grep -r --include='*.rs' foo ."),
            ("XXXX", "grep -r --exclude-from x --include='*.rs' foo ."),
            // no filter, or one that selects little: no new ask
            ("UUUA", "rg --zz foo ."),
            ("UUUA", "rg --zz -g '*.toml' foo ."),
            ("DDDD", "rg --zz -g '*.rs' -g npmlink foo big ."),
            // the big tree named first
            ("XXXX", "rg --hidden -g '*' token big ~"),
            (
                "DDDD",
                "rg --ignore-file=/dev/null --hidden -g '*' token big ~",
            ),
            (
                "DDDD",
                "rg --ignore-file=/dev/null --hidden -g '*.rs' -g '.npmr?' token big ~",
            ),
            (
                "DDDD",
                "grep -r --exclude-from=/dev/null --include='*' token big ~",
            ),
            ("XXXX", "rg -g '*' token big sub"),
            ("XXXX", "rg --ignore-file=/dev/null -g '*' token big sub"),
        ],
    );
}

/// The links a cluster in doubt follows are followed in the second tree too,
/// or the call asks.
#[test]
fn a_big_tree_hides_no_link() {
    let w = World::new();
    big_tree(&w.proj, 3000);
    w.expect(
        &w.proj,
        &[
            ("DDDD", "rg -L token big sub"),
            ("DDDD", "rg -.L token big sub"),
        ],
    );
}

/// A filter selects a protected name before the folder is there: `~/.aws`
/// and the others are not on disk in this world.
#[test]
fn a_protected_folder_that_is_not_there_yet() {
    let w = World::new();
    w.expect(
        &w.proj,
        &[
            ("DDDD", "rg -g 'credentia?s' foo ~/.aws"),
            ("DDDD", "rg --zz -g 'credentia?s' foo ~/.aws"),
            ("DDDD", "rg --zz -g credentials foo ~/.aws"),
            (
                "DDDD",
                "grep -r --exclude-from x --include=credentials foo ~/.aws",
            ),
        ],
    );
    let home = w.t.home.clone();
    let words: String = (0..1000).map(|k| format!("-e w{k} ")).collect();
    w.expect(
        &home,
        &[
            ("DDDD", "rg -g credentials foo .aws"),
            ("DDDD", "rg --zz -g credentials foo .aws"),
            // where the call's own pass runs out before it
            ("DDDD", &format!("rg --zz {words}-g 'credentia?s' src .aws")),
        ],
    );
}

/// An unknown option of `git` itself may take the word after it, so a later
/// `grep` may be the subcommand.
#[test]
fn a_word_between_git_and_grep() {
    let w = World::new();
    std::fs::create_dir_all(w.t.home.join(".local/share/atrium")).unwrap();
    let data = w.t.home.join(".local/share");
    w.expect(
        &data,
        &[
            // Atrium's own data, another hard deny than a credential
            ("!!!!", "git grep --no-index '^' ."),
            ("!!!!", "git --zz x grep --no-index '^' ."),
            ("!!!!", "git --zz grep --no-index '^' ."),
            ("!!!!", "git --zz x grep --no-index '^'"),
            ("!!!!", "git --zz x --yy y grep --no-index '^' ."),
            ("!!!!", "git --zz -C . grep --no-index '^' ."),
            // the word looks like another subcommand
            ("!!!!", "git --zz log grep --no-index '^' ."),
            // `grep` is a word of the subcommand here
            ("UUUA", "git log --zz x grep"),
        ],
    );
    w.expect(
        &w.proj,
        &[
            ("DDDA", "git grep --no-index sub/**/klink empty"),
            ("DDDA", "git --zz x grep --no-index sub/**/klink empty"),
            ("UUUA", "git --zz x grep foo"),
            ("UUUA", "git --zz x status"),
        ],
    );
    std::fs::hard_link(w.t.home.join(".ssh/id_rsa"), w.proj.join("sub/hlink")).unwrap();
    let home = w.t.home.clone();
    w.expect(
        &w.proj,
        &[
            ("DDDD", "git grep --no-index '^' ."),
            ("DDDD", "git --zz x grep --no-index '^' ."),
        ],
    );
    w.expect(
        &home,
        &[(
            "DDDD",
            "cd proj && git --zz x grep --no-index '^' sub/klink",
        )],
    );
}

/// `git grep` names no tree in some reading, so the cwd is walked, for hard
/// links too, on a line whose words spend the call's budget.
#[test]
fn a_hard_link_and_a_long_git_grep() {
    let w = World::new();
    std::fs::hard_link(w.t.home.join(".ssh/id_rsa"), w.proj.join("sub/hlink")).unwrap();
    let words: String = (0..1000).map(|k| format!("-e w{k} ")).collect();
    for option in ["", "--zz "] {
        let line = format!("git grep --no-index {option}{words}");
        for setting in [Setting::Home, Setting::Full] {
            let got = w.verdict(&w.proj, setting, &line);
            assert_eq!(got, 'D', "{setting:?} git grep {option}...");
        }
    }
}

/// A `cd` is followed past an option that `git`, `sed` or `find` doesn't
/// list, for the whole line: the paths of the other commands, `key=value`
/// words, joined values and redirects.
#[test]
fn a_second_command_after_the_cd() {
    let w = World::new();
    symlink("/dev/sda", w.proj.join("sub/devlink")).unwrap();
    let home = w.t.home.clone();
    let mut lost: Vec<String> = Vec::new();
    for first in [
        "git grep --no-index --zz '^' README.md",
        "git --zz x grep foo",
        "git log --zz-unknown",
        "git diff --zz-unknown",
        "git add --zz-unknown",
        "git archive --zz-unknown HEAD",
        "sed --zz-unknown p README.md",
        "find . --zz-unknown",
    ] {
        for (want, next) in [
            ('D', "cat sub/klink"),
            ('D', "dd if=sub/klink"),
            ('D', "cat --file=sub/klink"),
            ('D', "grep -fsub/klink empty"),
            ('!', "echo x > sub/devlink"),
            ('!', "dd of=sub/devlink"),
        ] {
            for joint in ["; ", " && ", "\n"] {
                let line = format!("cd proj && {first}{joint}{next}");
                for setting in SETTINGS {
                    let got = w.verdict(&home, setting, &line);
                    if got != want {
                        lost.push(format!("{setting:?} {got} {line}"));
                    }
                }
            }
        }
    }
    assert!(lost.is_empty(), "{}", lost.join("\n"));
    w.expect(
        &home,
        &[
            (
                "DDDD",
                "cd proj && git grep --no-index --zz --output=sub/klink '^' README.md",
            ),
            ("DDDD", "cd proj && find --zz-unknown sub/klink"),
            ("DDDD", "cd proj && sed --zz-unknown p sub/klink"),
            ("UUUU", "cd proj && git log --zz-unknown; cat README.md"),
        ],
    );
}

/// What P1 really can't read still stops a `cd` from being followed, with
/// or without the option.
#[test]
fn a_cd_that_may_not_run() {
    let w = World::new();
    let home = w.t.home.clone();
    for option in ["", "--zz "] {
        let grep = format!("git grep --no-index {option}foo");
        let lines = [
            format!("cd proj & {grep}; cat sub/klink"),
            format!("if false; then cd proj; fi; {grep}; cat sub/klink"),
            format!("echo `cd proj`; {grep}; cat sub/klink"),
            format!("echo \"$X\"; cd proj && {grep} sub/klink"),
            format!("(cd proj); {grep}; cat sub/klink"),
        ];
        w.expect(&home, &lines.each_ref().map(|l| ("UUUU", l.as_str())));
    }
}

/// The folder before the `cd` is looked in too, for hard denies: there a
/// line was denied before its `cd` was followed.
#[test]
fn where_the_line_started() {
    let w = World::new();
    let home = w.t.home.clone();
    symlink("/dev/sda", home.join("devlink")).unwrap();
    std::fs::create_dir_all(home.join("proj/deep")).unwrap();
    let git = "git --zz-unknown log";
    w.expect(
        &home,
        &[
            ("DDDD", &format!("cd proj && {git}; cat .npmrc")),
            ("DDDD", &format!("cd proj && {git}; cat .npmr?")),
            ("DDDD", &format!("cd proj && {git}; dd if=.npmrc")),
            ("DDDD", &format!("cd proj && {git}; cat < .npmrc")),
            ("DDDD", &format!("cd proj && {git}; rg -g .npmrc x")),
            ("DDDD", &format!("cd proj && {git}; sh -c 'cat .npmrc'")),
            ("DDDD", &format!("cd proj && cd deep && {git}; cat .npmrc")),
            ("DDDD", &format!("cd proj; {git}; cd \"$X\"; dd if=.npmrc")),
            ("!!!!", &format!("cd proj && {git}; echo x > devlink")),
            ("!!!!", &format!("cd proj && {git}; dd of=devlink")),
        ],
    );
}

/// The words of a long line, which an unknown option turns into paths, don't
/// spend the budget before the tree is checked.
#[test]
fn a_long_line_loses_nothing() {
    let w = World::new();
    // the call's own pass gets to the end with a few, and a call has at most
    // 4096 words (`MAX_USES`)
    for n in [200, 500, 1000, 2000] {
        let words: String = (0..n).map(|k| format!("-e w{k} ")).collect();
        for tail in ["-g klink .", "-g 'k?ink' .", "-L ."] {
            for option in ["", "--zz "] {
                let line = format!("rg {option}{words}{tail}");
                for setting in [Setting::Home, Setting::Full] {
                    let got = w.verdict(&w.proj, setting, &line);
                    assert_eq!(got, 'D', "{setting:?} rg {option}{n} words {tail}");
                }
            }
        }
    }

    // the longest names there can be, on the longest line (128 KiB), with
    // half of the extra budget
    let words = format!("-e '{}' ", "あ".repeat(255)).repeat(160);
    for tail in ["-g klink .", "-L ."] {
        for option in ["", "--zz "] {
            let line = format!("cd proj && git --zz-unknown log; rg {option}{words}{tail}");
            let got = w.verdict(&w.t.home, Setting::Full, &line);
            assert_eq!(got, 'D', "rg {option}160 long names {tail}");
        }
    }
    // as a word, each is longer than any system allows: the lookup fails,
    // and nothing more is asked of it
    let words = format!("-.f'{}' ", "あ".repeat(254)).repeat(160);
    for end in ["-g klink foo .", "-.fsub/klink foo empty"] {
        let got = w.verdict(&w.proj, Setting::Full, &format!("rg {words}{end}"));
        assert_eq!(got, 'D', "rg, 160 long attached names, {end}");
    }
}

/// Long words that may each hold 64 values, up to the longest line there is
/// (128 KiB): what reading them and cutting the values out costs stays in the
/// shares of those checks, and the trees and filters keep theirs.
#[test]
fn long_words_leave_the_tree_its_share() {
    let w = World::new();
    let home = w.t.home.clone();
    let a = "a".repeat(4000);
    let words = [
        // no option has the letter `.`: it may take the rest as its value
        format!(" -{}{a}", ".".repeat(64)),
        // the rest is a path, or the value of an option (`-m`)
        format!(" -{}k/{a}", ".".repeat(60)),
        format!(" -{}m{a}", ".".repeat(60)),
    ];
    // a second reading has half of the extra budget
    for (cwd, cd, n) in [
        (&w.proj, "", 25),
        (&home, "cd proj && git --zz-unknown log; ", 12),
    ] {
        for (k, word) in words.iter().enumerate() {
            for tail in ["-L .", "-kL .", "-g klink .", "-g 'k?ink' ."] {
                let line = format!("{cd}rg{} {tail}", word.repeat(n));
                let got = w.verdict(cwd, Setting::Full, &line);
                assert_eq!(got, 'D', "{cd}rg, {n} times word {k}, {tail}");
            }
        }
    }

    // an end too long to be a name is not copied, 64 times for each word
    let line = format!(
        "git grep --no-index{} -.fsub/klink empty",
        words[0].repeat(25)
    );
    assert_eq!(w.verdict(&w.proj, Setting::Full, &line), 'D', "git grep");

    // one word of up to 100 KB is read once, not once for each letter or
    // each row of `git`'s table
    for kb in [20, 60, 100] {
        let a = "a".repeat(kb * 1000);
        let dots = ".".repeat(64);
        for (setting, line) in [
            (
                Setting::Full,
                format!("git grep --no-index --zz -e foo {a} -.fsub/klink empty"),
            ),
            (
                Setting::Home,
                format!("rg --zz foo -{dots}{a} -.esub/klink empty"),
            ),
        ] {
            let end = &line[line.len() - 20..];
            assert_eq!(w.verdict(&w.proj, setting, &line), 'D', "{kb} KB ... {end}");
        }
    }
}

/// A `cd` in a shell of its own moves nothing outside it: what stands before
/// the outer `cd`, in a shell inside or not, is read once, and the second
/// reading has its budget for what is behind.
#[test]
fn a_cd_in_a_shell_of_its_own() {
    let w = World::new();
    let home = w.t.home.clone();
    symlink("/dev/sda", w.proj.join("sub/devlink")).unwrap();
    let words =
        |n: usize, word: &str| -> String { (0..n).map(|k| format!(" {word}{k}")).collect() };
    let cd = "cd proj && git --zz-unknown log";
    let inside = "sh -c 'cd proj; cat README.md'";
    for (want, what, line) in [
        (
            'D',
            "words",
            format!("{inside}; cat{}; {cd}; cat sub/klink", words(500, "w")),
        ),
        (
            '!',
            "values",
            format!(
                "sh -c 'cat{}'; {cd}; echo x > sub/devlink",
                words(335, "k=/opt/none/x")
            ),
        ),
        (
            '!',
            "paths",
            format!(
                "sh -c 'cat{}'; {cd}; echo x > sub/devlink",
                words(1060, "/x")
            ),
        ),
        // each shell is where its own `cd` led
        ('D', "", format!("{inside}; {cd}; cat sub/klink")),
        ('D', "", "sh -c 'cd proj; git --zz x; cat sub/klink'".into()),
        (
            'D',
            "",
            "cd proj; sh -c 'cd sub; git --zz x; cat klink'".into(),
        ),
        ('D', "", format!("{cd}; sh -c 'cd sub'; cat sub/klink")),
        ('U', "", format!("sh -c '{cd}'; cat sub/klink")),
        ('U', "", format!("{cd}; sh -c 'cd sub'; cat klink")),
    ] {
        let got = w.verdict(&home, Setting::Full, &line);
        let end = line.rsplit("; ").next().unwrap();
        assert_eq!(got, want, "{what} ... {end}");
    }
}

/// The second reading may run out: the call didn't, and asks because Atrium
/// can't read it in full, as without a second reading.
#[test]
fn a_second_reading_that_runs_out_says_nothing() {
    let w = World::new();
    let words =
        |n: usize, word: &str| -> String { (0..n).map(|k| format!(" {word}{k}")).collect() };
    let cd = "cd proj && git --zz-unknown log";
    // a chain of links only the new folder has, for the filesystem caps
    symlink(w.proj.join("src"), w.proj.join("l9")).unwrap();
    for k in 0..9 {
        symlink(format!("l{}", k + 1), w.proj.join(format!("l{k}"))).unwrap();
    }
    for (n, line) in [
        (400, format!("{cd}; cat{}", words(400, "w"))),
        (225, format!("{cd}; cat{}", words(225, "k=w"))),
        (200, format!("{cd}; cat{}", words(200, "l0/x"))),
    ] {
        for setting in SETTINGS {
            let got = w.verdict(&w.t.home, setting, &line);
            assert_eq!(got, 'U', "{setting:?} {n} words");
        }
    }
}

/// A followed `cd` costs a second reading of what is behind it. It comes
/// last, so a long line keeps every deny of the folder it started in: each
/// length here is about halfway between the one where a reading that comes
/// first loses the deny and the one where a single reading does.
#[test]
fn a_long_line_after_a_followed_cd() {
    let w = World::new();
    let home = w.t.home.clone();
    symlink("/dev/sda", home.join("devlink")).unwrap();
    symlink("/dev/sda", w.proj.join("sub/devlink")).unwrap();
    symlink(home.join(".ssh/id_rsa"), home.join("homelink")).unwrap();
    let words =
        |n: usize, word: &str| -> String { (0..n).map(|k| format!(" {word}{k}")).collect() };
    let cd = "cd proj && git --zz-unknown log";
    for (want, n, line) in [
        (
            'D',
            640,
            format!("{cd}; cat{}; cat homelink", words(640, "k=w")),
        ),
        ('D', 650, format!("{cd}; cat{} homelink", words(650, "w"))),
        ('D', 650, format!("{cd}; cat{} k=homelink", words(650, "w"))),
        (
            'D',
            340,
            format!("{cd}; cat{} k=homelink", words(340, "k=w")),
        ),
        (
            '!',
            550,
            format!("{cd}; cat{}; echo x > devlink", words(550, "w")),
        ),
        // the new folder's denies need the room of two readings
        (
            'D',
            110,
            format!("{cd}; cat{} k=sub/klink", words(110, "k=w")),
        ),
        (
            '!',
            110,
            format!("{cd}; cat{}; echo x > sub/devlink", words(110, "k=w")),
        ),
        // what stands before the `cd` is read once
        (
            'D',
            500,
            format!("cat{}; {cd}; cat sub/klink", words(500, "w")),
        ),
        (
            '!',
            500,
            format!("cat{}; {cd}; echo x > sub/devlink", words(500, "w")),
        ),
    ] {
        let end: String = line
            .chars()
            .rev()
            .take(40)
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect();
        assert_eq!(
            w.verdict(&home, Setting::Full, &line),
            want,
            "{n} words, ... {end}"
        );
    }
}

/// A line without a `cd` has no second reading. That would spend the last of
/// the budget, and a long line that Full Access allows would ask.
#[test]
fn a_long_line_without_a_cd_is_read_once() {
    let w = World::new();
    let allowed = |git: &str, n: usize| {
        let line = format!("{git}{}", "; echo a b c d".repeat(n));
        w.verdict(&w.t.home, Setting::Full, &line) == 'A'
    };
    // the longest line the budget is enough for
    let (mut most, mut over) = (100, 500);
    assert!(allowed("git log", most) && !allowed("git log", over));
    while over - most > 1 {
        let n = (most + over) / 2;
        if allowed("git log", n) {
            most = n;
        } else {
            over = n;
        }
    }
    assert!(allowed("git --zz-unknown log", most - 1), "{most} commands");
}

/// The user's Deny rules see the paths behind a followed `cd` as well. One
/// with a path scope still needs every path of the call inside it.
#[test]
fn a_deny_rule_after_a_followed_cd() {
    let w = World::new();
    w.t.write("note", "x");
    let home = w.t.home.clone();
    let inside = format!("{}/**", home.display());
    let deny = |matcher: RuleMatcher, scope: Option<&String>| {
        let decision = RuleDecision::Deny;
        let mut r = rule(RuleScope::Global, ToolKind::Execute, matcher, decision, "d");
        r.path_scope = scope.cloned();
        r
    };
    let sources = deny(
        RuleMatcher::PathGlob {
            glob: format!("{}/src/**", w.proj.display()),
        },
        None,
    );
    let scoped = deny(RuleMatcher::Any, Some(&inside));
    let cd = "cd proj && cd sub && git --zz-unknown log";
    let out = "/opt/none/note";
    for (want, rule, line) in [
        ('!', &sources, format!("{cd}; cat ../src/main.rs")),
        ('!', &sources, format!("{cd}; cat k=../src/main.rs")),
        ('U', &sources, format!("{cd}; cat ../README.md")),
        ('!', &scoped, format!("{cd}; cat ../README.md ../../note")),
        (
            'U',
            &scoped,
            format!("{cd}; cat ../README.md ../../../note"),
        ),
        ('U', &scoped, format!("cat {out}; {cd}; cat ../README.md")),
        ('U', &scoped, format!("cat k={out}; {cd}; cat ../README.md")),
        ('U', &scoped, format!("{cd}; cat ../README.md; cat k={out}")),
        ('!', &scoped, format!("{cd}; rg foo")),
        // `a` has no folder in either reading
        ('U', &scoped, format!("sh -c 'cd -; cat a'; {cd}; rg foo")),
    ] {
        for preset in [Preset::Home, Preset::FullAccess] {
            let got = w.judge(&home, (preset, vec![rule.clone()]), &line);
            assert_eq!(got, want, "{preset:?} {line}");
        }
    }
    // the paths are read, though the budget is out before all is checked: so
    // from about the length where a write is no longer denied, for 40 words
    symlink("/dev/sda", w.proj.join("sub/devlink")).unwrap();
    let denied = |n: usize, end: &str| {
        let words: String = (0..n).map(|k| format!(" w{k}")).collect();
        let line = format!("cat{words}; cd proj && git --zz-unknown log; {end}");
        w.judge(&home, (Preset::Home, vec![sources.clone()]), &line) == '!'
    };
    let n = (450..800)
        .step_by(10)
        .find(|&n| !denied(n, "echo x > sub/devlink"))
        .unwrap();
    assert!(n > 450, "too short a range");
    assert!(denied(n + 15, "cat src/main.rs"), "{n} words");
}

/// macOS (APFS) lets a name have 255 UTF-16 units once composed, up to 765
/// bytes: a tree or a file of such a name is read as any other, whichever way
/// the line writes it. (Linux stops at 255 bytes, so it can't hold these.)
#[cfg(target_os = "macos")]
#[test]
fn a_name_only_macos_allows() {
    let w = World::new();
    let key = w.t.home.join(".ssh/id_rsa");
    for (stored, written, n) in [
        ("あ", "あ", 100),
        ("あ", "あ", 255),
        ("é", "é", 255),
        ("é", "e\u{301}", 255),
        ("😀", "😀", 127),
    ] {
        let (dir, name) = (w.proj.join(stored.repeat(n)), written.repeat(n));
        std::fs::create_dir(&dir).unwrap();
        symlink(&key, dir.join("klink")).unwrap();
        w.expect(
            &w.proj,
            &[
                ("DDDD", &format!("rg -g klink foo '{name}'")),
                ("DDDD", &format!("rg --zz -g klink foo '{name}'")),
                ("DDDD", &format!("rg -kL foo '{name}'")),
                ("DDDD", &format!("rg -.f'{name}/klink' empty")),
            ],
        );
        std::fs::remove_dir_all(&dir).unwrap();
        symlink(&key, &dir).unwrap();
        w.expect(
            &w.proj,
            &[
                ("DDDD", &format!("rg -f'{name}' empty")),
                ("DDDD", &format!("rg -.f'{name}' empty")),
            ],
        );
        w.expect(
            &w.t.home,
            &[("DDDD", &format!("cd proj && rg -kf'{name}' empty"))],
        );
        std::fs::remove_file(&dir).unwrap();
    }
    // an attached name over 765 bytes isn't looked up: it finds nothing, not
    // even in another spelling
    for (stored, written, n) in [
        ("が", "か\u{3099}", 128),
        ("각", "\u{1100}\u{1161}\u{11a8}", 86),
    ] {
        let file = w.proj.join(stored.repeat(n));
        std::fs::write(&file, "x").unwrap();
        let other = w.proj.join(written.repeat(n));
        assert!(std::fs::symlink_metadata(other).is_err(), "{written} x {n}");
    }
}

/// A long name that isn't there, or can't be, changes nothing.
#[test]
fn a_long_name_that_is_not_there() {
    let w = World::new();
    for name in ["あ".repeat(100), "あ".repeat(256), "😀".repeat(191)] {
        w.expect(
            &w.proj,
            &[
                ("UUUA", &format!("rg --zz -g klink foo '{name}'")),
                ("UUUA", &format!("rg -.f'{name}' foo empty")),
            ],
        );
    }
}

/// A path attached to an option behind an unknown letter needs no file to
/// be there: a credential's own name is enough.
#[test]
fn an_attached_path_that_is_not_there() {
    let w = World::new();
    let home = w.t.home.clone();
    let many = "k".repeat(100);
    for tool in ["rg", "grep"] {
        for cluster in ["k", "k.", many.as_str()] {
            for name in [".netrc", ".NetRC", ".kube/config"] {
                let line = format!("cd ~ && {tool} -{cluster}f{name} foo /dev/null");
                assert_eq!(w.verdict(&home, Setting::Full, &line), 'D', "{line}");
            }
        }
    }
}

/// A `key=value` a glob names is looked up in the folder the glob was
/// expanded in, when both folders are only the last known ones.
#[test]
fn a_globbed_value_in_its_own_folder() {
    let w = World::new();
    let home = w.t.home.clone();
    let key = home.join(".ssh/id_rsa");
    for (dir, name) in [(&home, "h"), (&w.proj, "p")] {
        // `if=h1` names a link here, `if=h2` one that is in the other folder
        std::fs::write(dir.join(format!("if={name}1")), "x").unwrap();
        std::fs::write(dir.join(format!("if={name}2")), "x").unwrap();
        symlink(&key, dir.join(format!("{name}1"))).unwrap();
    }
    symlink(&key, home.join("p2")).unwrap();
    symlink(&key, w.proj.join("h2")).unwrap();
    let doubt = "cd proj && git --zz-unknown log; cd -";
    w.expect(
        &home,
        &[
            ("DDDD", &format!("{doubt}; dd i*h1")),
            ("DDDD", &format!("{doubt}; dd i*p1")),
            ("UUUU", &format!("{doubt}; dd i*h2")),
            ("UUUU", &format!("{doubt}; dd i*p2")),
        ],
    );
}

/// `git --zz x grep` may search the whole home folder, and that asks under
/// Full Access too (D-P003), as it does with an option of `grep`'s own.
#[test]
fn a_git_grep_of_the_whole_home() {
    let w = World::new();
    w.expect(
        &w.t.home,
        &[
            ("UUUU", "git grep --no-index --zz foo"),
            ("UUUU", "git --zz x grep --no-index foo"),
            ("UUUA", "git --zz x log"),
        ],
    );
}
