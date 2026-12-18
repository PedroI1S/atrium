//! `dev`'s path words and directory walk (`policy/words.rs` at `5c4d154f`),
//! restored for the §2 best-effort pass (D-178): the words of a command that
//! name paths, in a fixed order, and the working directory each is resolved
//! against. The best-effort pass resolves them lexically, as `dev`'s engine
//! did; the filesystem is P2's (§5).
//!
//! The logic is `dev`'s; the changes are the §8 charges (see `dev/mod.rs`)
//! and `WalkOpts::fixed_cwd`, the wiring for P1's units (see [`walk`]).

use std::path::{Component, Path, PathBuf};
use std::rc::Rc;

use crate::policy::RedirectOp;
use crate::policy::model::{ComputeBudget, TildeAt, TildeLit};

use super::shell::{Compound, Join, Unit, base, own};
use super::{spent, spent_alloc};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum Role {
    Read,
    /// Known to write (redirects, `rm`, `cp`, `of=`, …).
    Write,
    /// A command that isn't a known reader: only Atrium's protected paths
    /// treat it as a write.
    MaybeWrite,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum CwdState {
    Known(Rc<DirList>),
    /// After a `cd` the gate can't follow: every directory the command could
    /// be in (home, the start, every directory seen so far).
    Unknown(Rc<DirList>),
}

impl CwdState {
    /// The candidates in place, with no allocation (§8; Neon round 23,
    /// finding 5).
    pub(super) fn as_slice(&self) -> &[PathBuf] {
        &self.list().dirs
    }
    /// The list itself: units that run in the same directories share one
    /// (M1-67), so what is derived from it is derived once.
    pub(super) const fn list(&self) -> &Rc<DirList> {
        match self {
            CwdState::Known(v) | CwdState::Unknown(v) => v,
        }
    }
    pub(super) fn is_unknown(&self) -> bool {
        matches!(self, CwdState::Unknown(_))
    }
}

#[derive(Debug, Clone)]
pub(super) struct Use {
    pub(super) word: String,
    pub(super) role: Role,
    pub(super) unit: usize,
    /// One resolution per cwd candidate.
    pub(super) paths: Vec<PathBuf>,
    /// The argv word of the unit (`seg.argv`) the word came from (P5 round
    /// 5; review 4, findings 3 and 4): the rev 4 hooks are looked up per
    /// unit and per argv word, not per spelling.
    pub(super) src: Src,
}

/// Where a [`Use`]'s word came from in its unit (P5 round 5).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Src {
    /// `seg.argv[k]` itself (after brace expansion).
    Argv(usize),
    /// A value read out of `seg.argv[k]`: a suffix of a short-flag cluster
    /// (`-e.npmrc`), the value of `--flag=value`, or of `key=value`.
    FromArgv(usize),
    /// An assignment, or a token of a `sed`/`awk` script.
    Other,
    /// A redirect target (M1-57 round 2: the shell opens it, so item 2
    /// reads it through links as it reads an argv word).
    Redirect,
}

#[derive(Debug, Default)]
pub(super) struct Walk {
    pub(super) uses: Vec<Use>,
    pub(super) unit_cwd: Vec<CwdState>,
    pub(super) unknown: bool,
    pub(super) total: usize,
    /// The call is bigger than the checker will take on.
    pub(super) overflow: bool,
    /// Of those, a structural limit: more than `MAX_USES` uses or
    /// `MAX_PATHS` paths, `dev`'s "too large" (§1 step 1, §8; integrated
    /// review 1, finding 2). A brace or variant expansion `dev` couldn't
    /// bound sets `overflow` only.
    pub(super) structural: bool,
}

/// How [`walk`] reads the units it is given.
#[derive(Debug, Clone, Copy, Default)]
pub(super) struct WalkOpts {
    /// The units carry no join, compound or text structure (P1's tolerant
    /// units, `BestEffortUnit`): the directory a relative word resolves
    /// against isn't known from them, so no `cd` is followed and only words
    /// that don't depend on it (absolute, or `~`/`$HOME`-anchored) are
    /// checked. The raw text's own analysis, which follows `cd` as `dev`
    /// did, checks the rest. Without this, a lost `&&` would resolve
    /// `cd proj && cat .npmrc`'s `.npmrc` in home (review 2, finding 2c).
    pub(super) fixed_cwd: bool,
    /// D-212 (M1-52 round 21): the call is not read in full (D-213), so a
    /// `~` with quoting near it (a word's mark, `Unit::tilde`) and a `~`
    /// that starts a value split out of a word also read as `./~…` at the
    /// unit's cwd, next to the home reading. On a call read in full the
    /// units carry no marks and this is `false`: `dev` adds no literal
    /// reading of its own there.
    pub(super) literal_tilde: bool,
    /// Which words are read as paths (M1-67).
    pub(super) words: Words,
}

/// Which of a unit's words [`walk`] reads as paths. Everything, except on
/// the hard-deny reserve (M1-67, `check_on_reserve`), where a word's cost
/// must not hide the commands after it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum Words {
    #[default]
    All,
    /// Not the values a short-option cluster may hold (up to 64 suffixes of
    /// one word, each up to `SUFFIX_MAX_BYTES`).
    NoClusters,
    /// None: only where each unit runs.
    Skip,
}

pub(super) const MAX_USES: usize = 4096;
/// The longest suffix of an option cluster read as a value: Linux's
/// `PATH_MAX` (M1-59 round 2, finding 6).
const SUFFIX_MAX_BYTES: usize = 4096;
pub(super) const MAX_PATHS: usize = 16384;
/// Directories a known cwd may be (each `cd` that may fail doubles them).
const MAX_CANDIDATES: usize = 32;
/// Directories an unknown cwd is checked against, besides home and the start.
const MAX_SEEN: usize = 64;
const MAX_BRACE_RESULTS: usize = 256;
/// The longest `{x..y}` sequence expanded.
const MAX_SEQUENCE: usize = 64;

pub(super) type Resolver<'a> = &'a dyn Fn(&str, &Path, &Path, &mut ComputeBudget) -> PathBuf;

pub(super) const WRITERS: &[&str] = &[
    "rm",
    "mv",
    "cp",
    "tee",
    "touch",
    "chmod",
    "chown",
    "chgrp",
    "ln",
    "truncate",
    "install",
    "mkdir",
    "rmdir",
    "rsync",
    "unlink",
    "shred",
    "patch",
    "ed",
    "ex",
    "wipefs",
    "blkdiscard",
];

/// Commands that only read what they are given. For Atrium's protected
/// paths, anything else counts as a writer.
pub(super) const READERS: &[&str] = &[
    "cat",
    "head",
    "tail",
    "less",
    "more",
    "wc",
    "ls",
    "stat",
    "file",
    "grep",
    "egrep",
    "fgrep",
    "rg",
    "ag",
    "ack",
    "diff",
    "cmp",
    "md5",
    "md5sum",
    "shasum",
    "sha1sum",
    "sha256sum",
    "du",
    "df",
    "tree",
    "echo",
    "printf",
    "which",
    "whereis",
    "type",
    "readlink",
    "realpath",
    "basename",
    "dirname",
    "test",
    "[",
    "pwd",
    "sort",
    "uniq",
    "cut",
    "tr",
    "nl",
    "od",
    "xxd",
    "hexdump",
    "strings",
    "bat",
    "jq",
    "column",
    "fold",
    "expand",
    "true",
    "false",
    "id",
    "whoami",
    "uname",
    "date",
    "cd",
    "pushd",
    "popd",
    "find",
    "open",
    "spctl",
    "mdls",
    "mdfind",
    "codesign",
    "awk",
    "gawk",
    "mawk",
    "sed",
    "perl",
];

fn strings_len(v: &[String]) -> usize {
    v.iter().map(String::len).sum::<usize>() + v.len()
}

/// Whether this command might write to the paths it is given: everything
/// that isn't a known reader, and the write forms of the readers
/// (`sort -o`, `find -delete`, …).
pub(super) fn is_writer(eff: &[String], m: &mut ComputeBudget) -> bool {
    let Some(first) = eff.first() else {
        return false;
    };
    let b = base(first, m);
    if is_known_writer(eff, m) {
        return true;
    }
    let args = &eff[1..];
    // every argument is read at most a few times below
    if spent(m, strings_len(args).saturating_mul(4)) {
        return false;
    }
    let flag = |a: &String, c: char| a.starts_with('-') && !a.starts_with("--") && a.contains(c);
    let operands = args
        .iter()
        .filter(|a| !a.starts_with('-') || *a == "-")
        .count();
    // `--out`, `--o`: GNU long options take unique prefixes
    let long_is = |a: &String, full: &str| {
        let n = a.split('=').next().unwrap_or(a);
        n.starts_with("--") && n.len() >= 3 && full.starts_with(n)
    };
    // D-231 (M1-59 round 3): a tool with a D-230 list (`sort`, `tree`) is
    // read through it, as P3 reads it: it may write when an option writes,
    // or when an option can't be read
    if matches!(&*b, "sort" | "tree")
        && let Ok(Some(may)) = crate::policy::v4::tools::options::may_write_by_options(eff, m)
    {
        return may;
    }
    match &*b {
        "sort" => args.iter().any(|a| flag(a, 'o') || long_is(a, "--output")),
        "uniq" => operands >= 2,
        "find" => args.iter().any(|a| {
            a == "-delete"
                || a.starts_with("-exec")
                || a.starts_with("-ok")
                || a.starts_with("-fprint")
                || a == "-fls"
        }),
        "xxd" => operands >= 2,
        "tree" => args.iter().any(|a| flag(a, 'o') || long_is(a, "--output")),
        "sed" => args.iter().any(|a| {
            let script = if let Some(r) = a.strip_prefix("--expression=") {
                Some(r)
            } else if a.starts_with("-e") && a.len() > 2 {
                // `-e` is two one-byte chars, so `a[2..]` is a char boundary
                Some(&a[2..])
            } else if !a.starts_with('-') && (a.contains(char::is_whitespace) || !a.contains('/')) {
                Some(a.as_str())
            } else {
                None
            };
            script.is_some_and(|s| s.contains(['w', 'W']))
        }),
        "awk" | "gawk" | "mawk" => args.iter().any(|a| {
            // gawk's `-i inplace` / `--include=inplace` rewrites its file
            a.starts_with("-i")
                || a.starts_with("--include")
                || a.contains("inplace")
                || (!a.starts_with('-') && a.contains(['>', '|']))
                || a.contains("system(")
        }),
        "codesign" => {
            let signs = args.iter().any(|a| {
                matches!(a.as_str(), "--sign" | "--force" | "--remove-signature")
                    || flag(a, 's')
                    || flag(a, 'f')
            });
            signs
                || !args.iter().any(|a| {
                    a.starts_with("-d")
                        || a.starts_with("-v")
                        || a == "--display"
                        || a == "--verify"
                })
        }
        other => !READERS.contains(&other),
    }
}

/// Commands known to write to a path or device they are given.
pub(super) fn is_known_writer(eff: &[String], m: &mut ComputeBudget) -> bool {
    let Some(first) = eff.first() else {
        return false;
    };
    let b = base(first, m);
    if WRITERS.contains(&&*b) {
        return true;
    }
    if spent(m, strings_len(eff)) {
        return false;
    }
    // D-230's option lists, read as P3 reads them (M1-59 round 2, finding
    // 4; round 3, finding 7): `sort -o`, `tree -o`, `tar -c`/`-r`/`-u`/
    // `--delete`, `git diff --output`, and `--output` of any git
    // subcommand, so a device among their words, a separate value included
    // (`sort -o /dev/sda`), is written to. Exhaustion is spent budget: the
    // caller stops.
    if crate::policy::v4::tools::options::writes_by_options(eff, m).unwrap_or(false) {
        return true;
    }
    match &*b {
        "sed" => eff.iter().skip(1).any(|a| {
            a == "-i" || a.starts_with("-i") && !a.starts_with("--") || a.starts_with("--in-place")
        }),
        "perl" => eff.iter().skip(1).any(|a| {
            a.starts_with("-i") || (a.starts_with('-') && !a.starts_with("--") && a.contains('i'))
        }),
        _ => false,
    }
}

/// `$HOME`, `${HOME}`, `$PWD` and a leading `~` expanded.
pub(super) fn expand_home(word: &str, home: &Path, cwd: &Path, m: &mut ComputeBudget) -> String {
    let h = home.to_string_lossy();
    let c = cwd.to_string_lossy();
    if spent(m, word.len().saturating_mul(4)) || spent_alloc(m, word.len() + h.len().max(c.len())) {
        return String::new();
    }
    if let Some(after) = word.strip_prefix('~') {
        let (name, rest) = match after.find('/') {
            Some(i) => (&after[..i], &after[i..]),
            None => (after, ""),
        };
        let user = home.file_name().map(|n| n.to_string_lossy().into_owned());
        if name.is_empty() || user.as_deref() == Some(name) {
            return format!("{h}{rest}");
        }
        if name == "+" || name == "-" {
            return format!("{c}{rest}");
        }
        return word.to_string();
    }
    for (var, val) in [
        ("$HOME", &*h),
        ("${HOME}", &*h),
        ("$PWD", &*c),
        ("${PWD}", &*c),
    ] {
        if let Some(rest) = word.strip_prefix(var)
            && (rest.is_empty() || rest.starts_with('/'))
        {
            return format!("{val}{rest}");
        }
    }
    word.to_string()
}

/// The word names a place through the working directory (`~+`, `~-`,
/// `$PWD`, `${PWD}`, `$OLDPWD`): absolute once expanded, but where it
/// points depends on the folder the command runs in, which
/// `WalkOpts::fixed_cwd` doesn't know (P5 round 6; review 5, finding 4).
pub(super) fn depends_on_cwd(word: &str) -> bool {
    let tilde = |c: char| {
        word.strip_prefix('~')
            .and_then(|r| r.strip_prefix(c))
            .is_some_and(|r| r.is_empty() || r.starts_with('/'))
    };
    tilde('+')
        || tilde('-')
        || ["$PWD", "${PWD}", "$OLDPWD", "${OLDPWD}"]
            .iter()
            .any(|v| word.starts_with(v))
}

/// A word `WalkOpts::fixed_cwd` reads: absolute once `~` and `$HOME` are
/// expanded, and not through the working directory.
pub(super) fn fixed_cwd_word(word: &str, home: &Path, start: &Path, m: &mut ComputeBudget) -> bool {
    !depends_on_cwd(word) && Path::new(&expand_home(word, home, start, m)).is_absolute()
}

pub(super) fn normalize(p: &Path, m: &mut ComputeBudget) -> PathBuf {
    let n = p.as_os_str().len();
    if spent(m, n.saturating_mul(2)) || spent_alloc(m, n + 2) {
        return PathBuf::from("/");
    }
    let mut out = PathBuf::new();
    for c in p.components() {
        match c {
            Component::ParentDir => {
                if !out.pop() && !out.has_root() {
                    out.push("..");
                }
            }
            Component::CurDir => {}
            other => out.push(other.as_os_str()),
        }
    }
    if out.as_os_str().is_empty() {
        out.push(".");
    }
    out
}

/// Pure resolution: expands `~`/`$HOME`, joins onto `cwd`, removes `.`/`..`.
pub(super) fn lexical_resolve(
    word: &str,
    cwd: &Path,
    home: &Path,
    m: &mut ComputeBudget,
) -> PathBuf {
    let w = expand_home(word, home, cwd, m);
    let p = Path::new(&w);
    if p.is_absolute() {
        normalize(p, m)
    } else {
        if spent_alloc(m, cwd.as_os_str().len() + w.len() + 1) {
            return PathBuf::from("/");
        }
        normalize(&cwd.join(p), m)
    }
}

fn has_unknown_var(w: &str) -> bool {
    w.contains('$') || w.contains('`')
}

/// `a{b,c}d` → `abd`, `acd`; `{1..3}`, `{a..c}`, `{01..10..2}` as the
/// shell's sequence expressions (round 7 item 1). `None` when it would make
/// more than a few hundred words.
pub(super) fn brace_expand(w: &str, m: &mut ComputeBudget) -> Option<Vec<String>> {
    let mut work = vec![own(w, m)];
    let mut out = vec![];
    while let Some(x) = work.pop() {
        if spent(m, x.len()) || spent_alloc(m, x.len().saturating_mul(4)) {
            return None;
        }
        let cs: Vec<char> = x.chars().collect();
        // matching braces and their top-level commas, in one pass
        let mut stack: Vec<(usize, Vec<usize>)> = vec![];
        // (open, close, the words between them)
        let mut best: Option<(usize, usize, Vec<String>)> = None;
        for (i, &c) in cs.iter().enumerate() {
            match c {
                '{' => {
                    if super::grow(&mut stack, m) {
                        return None;
                    }
                    stack.push((i, vec![]));
                }
                ',' => {
                    if let Some(top) = stack.last_mut() {
                        if super::grow(&mut top.1, m) {
                            return None;
                        }
                        top.1.push(i);
                    }
                }
                '}' => {
                    let Some((open, commas)) = stack.pop() else {
                        continue;
                    };
                    if (open > 0 && cs[open - 1] == '$')
                        || best.as_ref().is_some_and(|b| open >= b.0)
                    {
                        continue;
                    }
                    if spent(m, i - open) || spent_alloc(m, (i - open).saturating_mul(4)) {
                        return None;
                    }
                    let alts = if commas.is_empty() {
                        let inner: String = cs[open + 1..i].iter().collect();
                        match brace_sequence(&inner, m) {
                            Some(v) => v,
                            None => continue,
                        }
                    } else {
                        let mut bounds = vec![open];
                        bounds.extend(commas);
                        bounds.push(i);
                        (0..bounds.len() - 1)
                            .map(|k| cs[bounds[k] + 1..bounds[k + 1]].iter().collect())
                            .collect()
                    };
                    best = Some((open, i, alts));
                }
                _ => {}
            }
        }
        match best {
            None => {
                if super::grow(&mut out, m) {
                    return None;
                }
                out.push(x)
            }
            Some((open, close, alts)) => {
                if spent_alloc(m, cs.len().saturating_mul(4)) {
                    return None;
                }
                let pre: String = cs[..open].iter().collect();
                let post: String = cs[close + 1..].iter().collect();
                for alt in alts {
                    if spent(m, pre.len() + alt.len() + post.len())
                        || spent_alloc(m, pre.len() + alt.len() + post.len())
                    {
                        return None;
                    }
                    if super::grow(&mut work, m) {
                        return None;
                    }
                    work.push(format!("{pre}{alt}{post}"));
                }
            }
        }
        if work.len() + out.len() > MAX_BRACE_RESULTS {
            return None;
        }
    }
    Some(out)
}

/// A sequence expression's words: `1..3`, `a..c`, `05..1..2`. `None`: not
/// a sequence, or a long one (the braces stay as written: a path check then
/// can't read the word and asks).
fn brace_sequence(inner: &str, m: &mut ComputeBudget) -> Option<Vec<String>> {
    if spent(m, inner.len()) {
        return None;
    }
    let parts: Vec<&str> = inner.split("..").collect();
    if !(2..=3).contains(&parts.len()) {
        return None;
    }
    let step: i64 = match parts.get(2) {
        Some(s) => s.parse::<i64>().ok()?.checked_abs()?.max(1),
        None => 1,
    };
    let (a, b) = (parts[0], parts[1]);
    let letter = |s: &str| {
        let mut it = s.chars();
        match (it.next(), it.next()) {
            (Some(c), None) if c.is_ascii_alphabetic() => Some(c),
            _ => None,
        }
    };
    let mut out = vec![];
    if let (Some(x), Some(y)) = (letter(a), letter(b)) {
        let (x, y) = (x as i64, y as i64);
        let dir = if x <= y { 1 } else { -1 };
        let mut v = x;
        while (dir == 1 && v <= y) || (dir == -1 && v >= y) {
            if out.len() >= MAX_SEQUENCE {
                return None;
            }
            if spent(m, 1) || spent_alloc(m, 32) {
                return None;
            }
            out.push(char::from(u8::try_from(v).ok()?).to_string());
            // checked (review 3, finding 1: `{a..a..9223372036854775807}`
            // overflowed); past `i64` the sequence ends, as no letter is there
            let Some(next) = v.checked_add(dir * step) else {
                break;
            };
            v = next;
        }
        return Some(out);
    }
    let int = |s: &str| {
        let d = s.strip_prefix(['-', '+']).unwrap_or(s);
        if d.is_empty() || !d.chars().all(|c| c.is_ascii_digit()) {
            return None;
        }
        s.parse::<i64>().ok()
    };
    let (x, y) = (int(a)?, int(b)?);
    // a leading zero pads every word to the wider end
    let padded = |s: &str| {
        let d = s.strip_prefix('-').unwrap_or(s);
        d.len() > 1 && d.starts_with('0')
    };
    let width = if padded(a) || padded(b) {
        a.len().max(b.len())
    } else {
        0
    };
    let dir = if x <= y { 1 } else { -1 };
    let mut v = x;
    while (dir == 1 && v <= y) || (dir == -1 && v >= y) {
        if out.len() >= MAX_SEQUENCE {
            return None;
        }
        if spent(m, width + 20) || spent_alloc(m, width + 20 + std::mem::size_of::<String>()) {
            return None;
        }
        out.push(if v < 0 {
            // `unsigned_abs`: `-v` overflowed for `i64::MIN` (review 3,
            // finding 1: `{-9223372036854775808..-9223372036854775808}`)
            format!("-{:0>w$}", v.unsigned_abs(), w = width.saturating_sub(1))
        } else {
            format!("{v:0>width$}")
        });
        v = v.checked_add(dir * step)?;
    }
    Some(out)
}

/// A word that names a path, its role, where it came from in its unit, and
/// `dev`'s own reading of a literal `~` in it (`Unit::tilde`, M1-52 round
/// 19), which every word brace expansion makes of it keeps.
type PathWord = (String, Role, Src, Option<TildeLit>);

/// Words that name paths, in the order the gate and the engine both use.
/// With `opts.literal_tilde` (D-212: a call not read in full), a word or value
/// that may hold a literal `~` keeps its mark on each brace branch that
/// starts with a `~`; otherwise no word has one.
fn words_of(
    unit: &Unit,
    opts: WalkOpts,
    overflow: &mut bool,
    m: &mut ComputeBudget,
) -> Vec<PathWord> {
    let mut out = vec![];
    if opts.words == Words::Skip {
        return out;
    }
    let literal = opts.literal_tilde;
    let clusters = opts.words == Words::All;
    for (w, role, src, tilde) in raw_words_of(unit, literal, clusters, m) {
        // M1-57 round 3 (review round 2, finding 3): a word whose brace
        // expansion is over `dev`'s limit (`{1..20}{1..20}`, `{1..1000}`)
        // is read as written (one word) and the walk goes on: ending it
        // here dropped every later unit of the line, and with them every
        // hit `dev` finds on them (`echo {1..20}{1..20}; sudo id`). The raw
        // text's checks still read the word's text. A spent budget still
        // stops here. A bounded expansion is always expanded (round 4,
        // review round 3, finding 1.2): one that takes the unit past
        // `MAX_USES` words is "too large", as on `937c66f`, not dropped.
        let expanded = match brace_expand(&w, m) {
            Some(v) => Some(v),
            None if m.is_exhausted() => return out,
            None => None,
        };
        match expanded {
            None => {
                if super::grow(&mut out, m) {
                    return out;
                }
                let tilde = tilde.filter(|_| literal && w.starts_with('~'));
                out.push((w, role, src, tilde));
            }
            Some(v) => {
                for e in v {
                    if super::grow(&mut out, m) {
                        return out;
                    }
                    // only a branch that starts with the `~` reads it,
                    // after brace expansion (round 20: `{~'',/etc/passwd}`;
                    // round 21, Neon round 20, finding 3: a split value
                    // `{./README.md,~''/…}`)
                    let tilde = tilde.filter(|_| literal && e.starts_with('~'));
                    out.push((e, role, src, tilde));
                }
            }
        }
        if out.len() > MAX_USES {
            *overflow = true;
            return out;
        }
    }
    out
}

/// One resolution of `word` per directory of `cands`, as written (a leading
/// `~` read as home); for a word with a literal `~` (M1-52 round 19), also
/// `./word` in each, after them (D-212: readings only add). Path
/// `n < cands.len()` is `cands[n]`'s. The literal name and the list's
/// growth are charged first.
fn resolutions(
    word: &str,
    tilde: Option<TildeLit>,
    cands: &[PathBuf],
    home: &Path,
    resolve: Resolver<'_>,
    m: &mut ComputeBudget,
) -> Vec<PathBuf> {
    // only a word that starts with the `~` reads it (round 20)
    let tilde = tilde.filter(|_| word.starts_with('~'));
    let mut paths: Vec<PathBuf> = cands.iter().map(|c| resolve(word, c, home, m)).collect();
    if tilde.is_some() {
        if spent_alloc(m, word.len() + 2 + std::mem::size_of_val(cands)) {
            return paths;
        }
        let rel = format!("./{word}");
        paths.reserve_exact(cands.len());
        for c in cands {
            paths.push(resolve(&rel, c, home, m));
        }
    }
    paths
}

/// Words inside a `sed`/`awk` script (`w /path`, `print > \"/path\"`).
/// `literal`: `words_of`'s (a token's `~` is read only with it).
fn push_script_tokens(
    script: &str,
    role: Role,
    literal: bool,
    out: &mut Vec<PathWord>,
    m: &mut ComputeBudget,
) {
    for tok in script.split_whitespace().take(64) {
        if spent(m, tok.len()) {
            return;
        }
        let t = tok.trim_matches(|c| "\"'{}();".contains(c));
        if !t.is_empty() {
            if super::grow(out, m) {
                return;
            }
            // a `~` inside a script is no word's first byte, so the tool
            // reading the script may take it literally (round 20; read so
            // only on a call not read in full, `words_of`)
            out.push((own(t, m), role, Src::Other, split_tilde(t, literal, m)));
        }
    }
}

/// M1-59 round 3, finding 6: the script tokens of the suffixes of cluster
/// `w` that start at the byte offsets `starts` (ascending, each too long to
/// be a path: `sed -e'<4 KB of spaces>; w f'`), exactly as
/// [`push_script_tokens`] on each suffix gives them (a leading `=` of a
/// suffix dropped), in one pass over `w`: each suffix's first token when
/// the suffix starts inside it, and every whole token of any suffix's first
/// 64 once. The scan is charged first; nothing is copied but the tokens.
fn push_long_suffix_tokens(
    w: &str,
    starts: &[usize],
    role: Role,
    literal: bool,
    out: &mut Vec<PathWord>,
    m: &mut ComputeBudget,
) {
    let (Some(&first), Some(&last)) = (starts.first(), starts.last()) else {
        return;
    };
    if spent(m, w.len() - first) {
        return;
    }
    // the tokens' byte spans from the first suffix on, as far as the last
    // suffix's 64 tokens reach (at most 64 letters in, so a bounded count)
    let mut spans: Vec<(usize, usize)> = Vec::new();
    let mut at_or_before_last = 0usize;
    let mut open: Option<usize> = None;
    for (i, c) in w[first..].char_indices() {
        let i = first + i;
        match (c.is_whitespace(), open) {
            (false, None) => open = Some(i),
            (true, Some(s)) => {
                if spent_alloc(m, std::mem::size_of::<(usize, usize)>()) {
                    return;
                }
                spans.push((s, i));
                open = None;
                if s <= last {
                    at_or_before_last += 1;
                }
                if spans.len() >= at_or_before_last + 64 {
                    break;
                }
            }
            _ => {}
        }
    }
    if let Some(s) = open
        && spans.len() < at_or_before_last + 64
    {
        if spent_alloc(m, std::mem::size_of::<(usize, usize)>()) {
            return;
        }
        spans.push((s, w.len()));
    }
    let (mut lo, mut hi) = (usize::MAX, 0usize);
    for &p in starts {
        if spent(m, spans.len() + 1) {
            return;
        }
        let p = if w[p..].starts_with('=') { p + 1 } else { p };
        let Some(i) = spans.iter().position(|&(_, e)| e > p) else {
            continue;
        };
        let (s, e) = spans[i];
        let whole_from = if s < p {
            // the suffix starts inside this token: its own first token
            push_script_tokens(&w[p..e], role, literal, out, m);
            i + 1
        } else {
            i
        };
        lo = lo.min(whole_from);
        hi = hi.max((i + 64).min(spans.len()));
    }
    for &(s, e) in spans.iter().take(hi).skip(lo) {
        push_script_tokens(&w[s..e], role, literal, out, m);
    }
}

/// The marks of a unit (`Unit::tilde`, ascending) at its argv words or at
/// its redirect targets, read in order: `at(idx)` for ascending `idx` gives
/// the mark there, each mark passed once (round 19).
struct MarkCursor<'t> {
    marks: &'t [(TildeAt, TildeLit)],
    pos: usize,
    redirects: bool,
}

impl<'t> MarkCursor<'t> {
    fn new(marks: &'t [(TildeAt, TildeLit)], redirects: bool) -> Self {
        Self {
            marks,
            pos: 0,
            redirects,
        }
    }

    fn at(&mut self, idx: usize) -> Option<TildeLit> {
        while let Some(&(at, lit)) = self.marks.get(self.pos) {
            let k = match (at, self.redirects) {
                (TildeAt::Argv(k), false) | (TildeAt::Redirect(k), true) => k,
                _ => {
                    self.pos += 1;
                    continue;
                }
            };
            if k > idx {
                return None;
            }
            self.pos += 1;
            if k == idx {
                return Some(lit);
            }
        }
        None
    }
}

/// `dev`'s reading of a `~` in a value split out of a word (`key=value`,
/// `--flag=value`, a flag cluster's suffix, an assignment's value, a
/// `sed`/`awk` token; round 20, Neon round 19, finding 4): it is not the
/// word's first byte, so a shell may take it literally (bash and dash after
/// `if=`; any shell when it was quoted), and `dev` reads it both ways
/// (`Both`: home, and `./~…`), which only adds. Any `~` in the value marks
/// it: `words_of` keeps the mark only on a brace branch that starts with
/// the `~`, after brace expansion (round 21, Neon round 20, finding 3:
/// `--file={./README.md,~''/…}`). Only with `literal` (`words_of`, D-212),
/// so a call read in full pays no scan; the scan is charged first. Each
/// value is scanned once (a flag cluster's suffixes read the word's last
/// `~` instead, `raw_words_of`), so the cost stays linear.
fn split_tilde(v: &str, literal: bool, m: &mut ComputeBudget) -> Option<TildeLit> {
    (literal && !spent(m, v.len()) && v.contains('~')).then_some(TildeLit::Both)
}

/// `words_of`'s words of `unit` before brace expansion; `literal` is
/// `words_of`'s (`split_tilde`). Without `clusters`, the values a
/// short-option word may hold are left out (`Words::NoClusters`).
fn raw_words_of(
    unit: &Unit,
    literal: bool,
    clusters: bool,
    m: &mut ComputeBudget,
) -> Vec<PathWord> {
    let mut out = vec![];
    // each mark is passed once by each cursor below (round 19)
    if spent(m, unit.tilde.len().saturating_mul(2)) {
        return out;
    }
    let mut argv_marks = MarkCursor::new(&unit.tilde, false);
    let mut redirect_marks = MarkCursor::new(&unit.tilde, true);
    for (_, v) in &unit.seg.assignments {
        if super::grow(&mut out, m) {
            return out;
        }
        out.push((
            own(v, m),
            Role::Read,
            Src::Other,
            split_tilde(v, literal, m),
        ));
    }
    let role = if is_known_writer(&unit.eff, m) {
        Role::Write
    } else if is_writer(&unit.eff, m) {
        Role::MaybeWrite
    } else {
        Role::Read
    };
    let script_cmd = unit
        .eff
        .first()
        .is_some_and(|f| matches!(&*base(f, m), "sed" | "awk" | "gawk" | "mawk"));
    for (idx, w) in unit.seg.argv.iter().enumerate() {
        if spent(m, w.len()) {
            return out;
        }
        // the whole word's mark (round 19); a value read out of it takes
        // `split_tilde` (round 20)
        let tilde = argv_marks.at(idx);
        if idx == 0 {
            // running a binary isn't writing it
            if w.contains('/') {
                if super::grow(&mut out, m) {
                    return out;
                }
                out.push((own(w, m), Role::Read, Src::Argv(0), tilde));
            }
            continue;
        }
        if w.starts_with("--") {
            if let Some((_, v)) = w.split_once('=') {
                if super::grow(&mut out, m) {
                    return out;
                }
                out.push((
                    own(v, m),
                    role,
                    Src::FromArgv(idx),
                    split_tilde(v, literal, m),
                ));
                if script_cmd {
                    push_script_tokens(v, role, literal, &mut out, m);
                }
            }
        } else if w.starts_with('-') && w.len() > 1 {
            if !clusters {
                continue;
            }
            // every suffix after a flag letter: `-uf.npmrc` is `-u -f .npmrc`
            // (§8: `dev` copies every suffix of the cluster, up to 64 of
            // them; charged as it is, see the handoff)
            if spent_alloc(m, w.len().saturating_mul(4)) {
                return out;
            }
            let cs: Vec<char> = w.chars().skip(1).collect();
            // the cluster's last `~`, found once (one scan, charged first,
            // only with `literal`): suffix `k` holds a `~` when it starts at
            // or before it, so no suffix is scanned again (round 21)
            let last_tilde = if literal {
                if spent(m, cs.len()) {
                    return out;
                }
                cs.iter().rposition(|&c| c == '~')
            } else {
                None
            };
            // the suffixes' lengths in bytes, from the end (one scan,
            // charged first): a suffix longer than `PATH_MAX` names no file
            // a tool can open (`ENAMETOOLONG`), so it is not read (M1-59
            // round 2, finding 6: a 10 KB cluster starved the checks)
            if spent(m, cs.len()) {
                return out;
            }
            let total: usize = cs.iter().map(|c| c.len_utf8()).sum();
            let mut before = cs.first().map_or(0, |c| c.len_utf8());
            // the starts of the suffixes too long to be paths: a script's
            // tokens are still read from them (round 3, finding 6)
            let mut long_starts: Vec<usize> = Vec::new();
            for k in 1..=cs.len().min(64) {
                if k >= cs.len() {
                    break;
                }
                let suffix_bytes = total - before;
                before += cs[k].len_utf8();
                if suffix_bytes > SUFFIX_MAX_BYTES {
                    if script_cmd {
                        if spent_alloc(m, std::mem::size_of::<usize>()) {
                            return out;
                        }
                        long_starts.push(w.len() - suffix_bytes);
                    }
                    continue;
                }
                if spent(m, cs.len() - k) || spent_alloc(m, (cs.len() - k).saturating_mul(4)) {
                    return out;
                }
                let rest: String = cs[k..].iter().collect();
                let rest = rest.strip_prefix('=').unwrap_or(&rest);
                if !rest.is_empty() {
                    if super::grow(&mut out, m) {
                        return out;
                    }
                    let tilde = last_tilde.is_some_and(|t| t >= k).then_some(TildeLit::Both);
                    out.push((rest.to_string(), role, Src::FromArgv(idx), tilde));
                    if script_cmd {
                        push_script_tokens(rest, role, literal, &mut out, m);
                    }
                }
            }
            if !long_starts.is_empty() {
                push_long_suffix_tokens(w, &long_starts, role, literal, &mut out, m);
            }
        } else {
            if super::grow(&mut out, m) {
                return out;
            }
            out.push((own(w, m), role, Src::Argv(idx), tilde));
            if script_cmd {
                push_script_tokens(w, role, literal, &mut out, m);
            }
            if idx > 0
                && let Some((k, v)) = w.split_once('=')
                && !k.is_empty()
            {
                let r = if k == "of" { Role::Write } else { role };
                if super::grow(&mut out, m) {
                    return out;
                }
                out.push((own(v, m), r, Src::FromArgv(idx), split_tilde(v, literal, m)));
            }
        }
    }
    for w in derived_words(&unit.eff, m) {
        if super::grow(&mut out, m) {
            return out;
        }
        out.push((w, Role::Write, Src::Other, None));
    }
    for (ri, r) in unit.seg.redirects.iter().enumerate() {
        let tilde = redirect_marks.at(ri);
        if r.op == RedirectOp::Dup {
            continue;
        }
        let role = match r.op {
            RedirectOp::Read => Role::Read,
            _ => Role::Write,
        };
        if super::grow(&mut out, m) {
            return out;
        }
        out.push((own(&r.target, m), role, Src::Redirect, tilde));
    }
    out
}

/// The most operands [`derived_words`] pairs (each with each later one).
const DERIVED_OPERANDS_MAX: usize = 32;

/// M1 gate round 3, Neon finding 2: the paths `cp`/`install`/`ln` write
/// into a folder (`<dest>/<basename(src)>`; for `ln` with one operand, the
/// cwd: M1-62 round 2, finding 2) and the targets of `ln -s` read
/// against the link's folder, as P2 reads them (`v4::paths::command`'s
/// `derived_names`), from `dev`'s words, so a line P1 doesn't read in full
/// (`for …; do ln -s ../../.ssh/authorized_keys a/b/x; done`, a `$X`
/// operand) is checked too. `dev` doesn't look at the disk, and a word may
/// expand to none: each operand is paired with every later one as the
/// folder, and for `ln` with its parent too (readings only add). The
/// options are read by P3's reader (`options.rs`); a unit it can't read
/// adds nothing. Charged first; at most `DERIVED_OPERANDS_MAX` operands.
fn derived_words(eff: &[String], m: &mut ComputeBudget) -> Vec<String> {
    use crate::policy::tools::OptValue;
    use crate::policy::v4::tools::options::{self, WordRead};
    let mut out = Vec::new();
    let Some(first) = eff.first() else {
        return out;
    };
    let b = base(first, m);
    let link = match &*b {
        "cp" | "install" => false,
        "ln" => true,
        _ => return out,
    };
    let Ok(Some((read, _))) = options::read_strings(eff, m) else {
        return out;
    };
    if read.unknown.is_some() || read.unsupported.is_some() || spent(m, read.seen.len() * 8 + 1) {
        return out;
    }
    if &*b == "install" && read.has_any(&["-d", "--directory"]) {
        return out;
    }
    let symbolic = link && read.has_any(&["-s", "--symbolic"]);
    let no_target = read.has_any(&["-T", "--no-target-directory"]);
    let mut operands: Vec<&str> = Vec::new();
    let mut dirs: Vec<&str> = Vec::new();
    if spent(m, eff.len() + 1) || spent_alloc(m, eff.len() * 2 * std::mem::size_of::<&str>()) {
        return out;
    }
    for (j, (w, _)) in read.words.iter().enumerate() {
        match w {
            WordRead::Operand => operands.push(&eff[j]),
            WordRead::Value(OptValue::Dest) => dirs.push(&eff[j]),
            WordRead::Options {
                attached: Some((at, OptValue::Dest)),
            } => dirs.push(eff[j].get(*at..).unwrap_or("")),
            _ => {}
        }
    }
    operands.truncate(DERIVED_OPERANDS_MAX);
    // (folder, source, whole source): into a folder `cp`, `install` and
    // `ln` (symbolic or hard; M1-62 round 2, finding 2) write
    // `<folder>/<basename(source)>`; `ln -s` also links to a relative
    // source read against the link's folder (the whole source)
    let mut pairs: Vec<(&str, &str, bool)> = Vec::new();
    let n = operands.len();
    if spent(m, n * (n + dirs.len()) * 2 + 2)
        || spent_alloc(
            m,
            (n * (n + dirs.len()) * 2 + 2) * std::mem::size_of::<(&str, &str, bool)>(),
        )
    {
        return out;
    }
    if !dirs.is_empty() {
        for d in &dirs {
            for s in &operands {
                pairs.push((d, s, false));
                if symbolic {
                    pairs.push((d, s, true));
                }
            }
        }
    } else if link && n == 1 && !no_target {
        // `ln t`: the link is `./basename(t)`
        pairs.push((".", operands[0], false));
    } else {
        for (k, s) in operands.iter().enumerate() {
            for d in &operands[k + 1..] {
                if !no_target {
                    pairs.push((d, s, false));
                    if symbolic {
                        pairs.push((d, s, true));
                    }
                }
                if symbolic {
                    pairs.push((dir_of(d), s, true));
                }
            }
        }
    }
    for (d, s, whole) in pairs {
        if d.is_empty() || spent(m, d.len() + s.len() + 2) || spent_alloc(m, d.len() + s.len() + 2)
        {
            continue;
        }
        let tail = if whole {
            // an absolute target reads the same anywhere
            if s.starts_with('/') || s.starts_with('~') || s.is_empty() {
                continue;
            }
            s
        } else {
            let t = s.trim_end_matches('/');
            match t.rsplit('/').next() {
                Some(name) if !name.is_empty() && name != "." && name != ".." => name,
                _ => continue,
            }
        };
        let sep = if d.ends_with('/') { "" } else { "/" };
        out.push(format!("{d}{sep}{tail}"));
    }
    out
}

/// The folder holding `p` (`dirname`).
fn dir_of(p: &str) -> &str {
    let t = p.trim_end_matches('/');
    match t.rfind('/') {
        Some(0) => "/",
        Some(i) => &t[..i],
        None => ".",
    }
}

/// What a directory change does to the tracked directory.
enum Cd {
    /// The shell is in one of these if the command worked (one per
    /// candidate the command ran in, or one for an absolute target).
    Moved(Vec<PathBuf>),
    /// The engine can't say where the shell is (`popd`, `pushd`, `cd -`,
    /// `cd $X`, a `cd` in a subshell or pipeline, options it can't read);
    /// these are the targets it can name.
    Lost(Vec<PathBuf>),
}

/// The effect of `unit` if it changes directory, resolved against every
/// directory the shell may be in (`cands`). `followed`: where it goes can be
/// followed (not in a pipeline or the background).
///
/// A `cd` whose target has a glob character is `Lost`, as on `dev`: `dev`
/// never read glob candidates for `cd`, so §12's dropped M1-28 "globbed
/// `cd` candidates" have nothing to remove here.
fn cd_effect(
    unit: &Unit,
    followed: bool,
    cands: &[PathBuf],
    start: &Path,
    home: &Path,
    resolve: Resolver<'_>,
    m: &mut ComputeBudget,
) -> Option<Cd> {
    let first = unit.eff.first()?;
    let name = base(first, m);
    if !matches!(&*name, "cd" | "pushd" | "popd" | "chdir") {
        return None;
    }
    if name == "popd" {
        return Some(Cd::Lost(vec![]));
    }
    // Options: `-L`, `-P`, `-e`, `-@` alone or in a cluster (`-LP`, `-Pe`),
    // then `--`. Any other option leaves the `cd` unread: its targets stay
    // candidates but the directory becomes unknown (re-review blocker 4).
    // each word with the tilde mark of its argv word (round 19)
    let marks = unit.eff_marks(&unit.eff, m);
    let mut pos = 0;
    if spent_alloc(
        m,
        unit.eff.len() * std::mem::size_of::<(&String, Option<TildeLit>)>(),
    ) {
        return Some(Cd::Lost(vec![]));
    }
    let mut args: Vec<(&String, Option<TildeLit>)> = Vec::with_capacity(unit.eff.len());
    for (j, a) in unit.eff.iter().enumerate().skip(1) {
        if spent(m, 1) {
            return Some(Cd::Lost(vec![]));
        }
        while marks.get(pos).is_some_and(|&(k, _)| k < j) {
            pos += 1;
        }
        let lit = marks.get(pos).filter(|&&(k, _)| k == j).map(|&(_, l)| l);
        args.push((a, lit));
    }
    let mut readable = true;
    while let Some((a, _)) = args.first() {
        if spent(m, a.len() + args.len()) {
            return Some(Cd::Lost(vec![]));
        }
        let a = a.as_str();
        if a == "--" {
            args.remove(0);
            break;
        }
        // `a` starts with the one-byte `-`, so `a[1..]` is a char boundary
        if a.len() > 1 && a.starts_with('-') && !a[1..].starts_with(|c: char| c.is_ascii_digit()) {
            if !a[1..].chars().all(|c| matches!(c, 'L' | 'P' | 'e' | '@')) {
                readable = false;
            }
            args.remove(0);
        } else {
            break;
        }
    }
    let resolve_all = |a: &str, lit: Option<TildeLit>, m: &mut ComputeBudget| {
        // `~-` ($OLDPWD), `~+` ($PWD), `~+N`/`~-N`, `-N`, `+N` (the
        // directory stack): not a directory the line names (round 5
        // blocker 6)
        let stack_form = |w: &str| {
            w.strip_prefix(['-', '+'])
                .is_some_and(|n| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()))
        };
        // the mark first (round 20, Neon round 19, finding 3): a literal
        // `~` (`~''-`, `''~+`) names `./~-` / `./~+`, a folder like any
        // other; only the home reading of `~-` / `~+` is `$OLDPWD` / `$PWD`
        let lit = lit.filter(|_| a.starts_with('~'));
        let stack = a.starts_with("~+") || a.starts_with("~-") || stack_form(a);
        let home_reading = !stack;
        if stack && lit.is_none() {
            return None;
        }
        let unreadable = |w: &str| has_unknown_var(w) || w.contains(['*', '?', '[']);
        // a literal `~` (round 19) is `./~…` in each directory, after the
        // home reading (D-212: readings only add). The list is allocated
        // once, its slots charged first (round 20, finding 5)
        let expanded = if home_reading {
            let e = expand_home(a, home, start, m);
            if unreadable(&e) {
                return None;
            }
            Some(e)
        } else {
            // the scans, charged first (round 21, Neon round 20, finding 6:
            // a later operand of `cd OLD NEW` was not charged before)
            if spent(m, a.len().saturating_mul(3)) || unreadable(a) {
                return None;
            }
            None
        };
        let abs = expanded
            .as_deref()
            .is_some_and(|e| Path::new(e).is_absolute());
        let slots = match (&expanded, abs) {
            (None, _) => 0,
            (Some(_), true) => 1,
            (Some(_), false) => cands.len(),
        } + if lit.is_some() { cands.len() } else { 0 };
        if spent_alloc(m, slots.saturating_mul(std::mem::size_of::<PathBuf>())) {
            return None;
        }
        let mut out: Vec<PathBuf> = Vec::with_capacity(slots);
        if let Some(e) = &expanded {
            if abs {
                out.push(resolve(e, start, home, m));
            } else {
                for c in cands {
                    out.push(resolve(e, c, home, m));
                }
            }
        }
        if lit.is_some() {
            if spent_alloc(m, a.len() + 2) {
                return None;
            }
            let rel = format!("./{a}");
            for c in cands {
                out.push(resolve(&rel, c, home, m));
            }
        }
        // a marked `~-` / `~+`: the home reading names no folder the line
        // does, so the `cd` can't be followed (the literal one is still a
        // candidate)
        Some((out, stack))
    };
    let targets: Option<Vec<PathBuf>> = match args.as_slice() {
        [] if name == "pushd" => None,
        [] => Some(vec![home.to_path_buf()]),
        // `$OLDPWD`: not something the line names
        [(a, _)] if a.as_str() == "-" => None,
        [(a, lit)] => resolve_all(a, *lit, m).map(|(t, lost)| {
            if lost {
                readable = false;
            }
            t
        }),
        // `cd OLD NEW` (zsh) and other forms: every word may be the target
        more => {
            readable = false;
            Some(
                more.iter()
                    .filter(|(a, _)| a.as_str() != "-")
                    .filter_map(|(a, lit)| resolve_all(a, *lit, m).map(|(t, _)| t))
                    .flatten()
                    .collect(),
            )
        }
    };
    // `pushd` keeps a stack the line can pop later: never followed.
    Some(match targets {
        Some(t) if readable && name != "pushd" && followed => Cd::Moved(t),
        Some(t) => Cd::Lost(t),
        None => Cd::Lost(vec![]),
    })
}

fn paths_bytes(v: &[PathBuf]) -> usize {
    v.iter()
        .map(|p| p.as_os_str().len() + std::mem::size_of::<PathBuf>())
        .sum()
}

/// Directories a shell may be in, shared by every unit that runs there
/// (M1-67: a copy per unit let a line of long `cd`s spend any budget).
#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct DirList {
    dirs: Vec<PathBuf>,
    /// No directory is in it twice (D-208).
    once: bool,
}

impl DirList {
    fn new(dirs: Vec<PathBuf>) -> Rc<Self> {
        let once = dirs.len() < 2;
        Rc::new(Self { dirs, once })
    }
}

/// Lists of directories one after the other, joined without copying them
/// (M1-67): [`Dirs::settle`] makes them one list, each directory once.
#[derive(Debug, Default, Clone)]
struct Dirs(Vec<Rc<DirList>>);

impl Dirs {
    fn of(dirs: Vec<PathBuf>) -> Self {
        Self(vec![DirList::new(dirs)])
    }

    fn is_empty(&self) -> bool {
        self.0.iter().all(|l| l.dirs.is_empty())
    }

    /// The lists, shared: a pointer each, charged first (§8).
    fn share(&self, m: &mut ComputeBudget) -> Self {
        if spent(m, self.0.len())
            || spent_alloc(m, self.0.len() * std::mem::size_of::<Rc<DirList>>())
        {
            return Self::default();
        }
        self.clone()
    }

    /// Adds `more`'s lists after these.
    fn join(&mut self, more: Self, m: &mut ComputeBudget) {
        for l in more.0 {
            if super::grow(&mut self.0, m) {
                return;
            }
            self.0.push(l);
        }
    }

    /// D-208: one list, without the later copies of a directory, keeping
    /// the order. A `cd` that may fail keeps both where it went and where
    /// the shell was, so `cd a; cat x; cd a; …` made `2^k` candidates
    /// holding only `k + 1` folders (`S`, `S/a`, `S/a/a`, …), each read again
    /// for every word of every later unit. The same folder twice resolves a
    /// word to the same path twice, so nothing is lost. A list here twice is
    /// dropped whole; then each path is hashed once and each one kept is
    /// copied once, charged first (§8). A settled list costs nothing more.
    fn settle(&mut self, m: &mut ComputeBudget) {
        if matches!(self.0.as_slice(), [l] if l.once) {
            return;
        }
        if spent(m, self.0.len())
            || spent_alloc(
                m,
                self.0.len() * (2 * std::mem::size_of::<*const DirList>() + 1),
            )
        {
            return;
        }
        let mut lists = std::collections::HashSet::with_capacity(self.0.len());
        self.0.retain(|l| lists.insert(Rc::as_ptr(l)));
        if matches!(self.0.as_slice(), [l] if l.once) {
            return;
        }
        let n: usize = self.0.iter().map(|l| l.dirs.len()).sum();
        let bytes: usize = self.0.iter().map(|l| paths_bytes(&l.dirs)).sum();
        if spent(m, bytes) || spent_alloc(m, n * (3 * std::mem::size_of::<&PathBuf>() + 1)) {
            return;
        }
        let mut set: std::collections::HashSet<&PathBuf> =
            std::collections::HashSet::with_capacity(n);
        let mut kept: Vec<&PathBuf> = Vec::with_capacity(n);
        for p in self.0.iter().flat_map(|l| &l.dirs) {
            if set.insert(p) {
                kept.push(p);
            }
        }
        let bytes: usize = kept
            .iter()
            .map(|p| p.as_os_str().len() + std::mem::size_of::<PathBuf>())
            .sum();
        if spent_alloc(m, bytes) {
            return;
        }
        let dirs = kept.into_iter().cloned().collect();
        self.0 = vec![Rc::new(DirList { dirs, once: true })];
    }

    /// The one list of a settled `Dirs`.
    fn list(&self) -> Rc<DirList> {
        self.0.first().map(Rc::clone).unwrap_or_default()
    }

    /// The directories of a settled `Dirs`.
    fn as_slice(&self) -> &[PathBuf] {
        self.0.first().map_or(&[], |l| &l.dirs)
    }
}

/// The directories a line named, for when the shell's is lost.
#[derive(Default)]
struct Seen {
    dirs: Vec<PathBuf>,
    /// `lost`'s answer for this many of them.
    lost: Option<(usize, Rc<DirList>)>,
}

impl Seen {
    fn is_full(&self) -> bool {
        self.dirs.len() >= MAX_SEEN
    }

    fn push_all(&mut self, more: &Dirs, m: &mut ComputeBudget) {
        for l in &more.0 {
            if self.is_full() || spent(m, 1) {
                return;
            }
            push_seen(&mut self.dirs, &l.dirs, m);
        }
    }

    /// An unknown directory: home, the start and every directory the line
    /// named. Made again only when the line named another since.
    fn lost(&mut self, home: &Path, start: &Path, m: &mut ComputeBudget) -> Dirs {
        if let Some((n, l)) = &self.lost
            && *n == self.dirs.len()
        {
            return Dirs(vec![Rc::clone(l)]);
        }
        let mut d = Dirs::of(lost_cands(home, start, &self.dirs, m));
        d.settle(m);
        self.lost = Some((self.dirs.len(), d.list()));
        d
    }
}

/// Appends up to `MAX_SEEN` directories. No two candidates are compared by
/// value: the gate (filesystem) and the engine (lexical) must build lists of
/// the same shape from the same words.
fn push_seen(seen: &mut Vec<PathBuf>, more: &[PathBuf], m: &mut ComputeBudget) {
    for p in more {
        if seen.len() >= MAX_SEEN {
            return;
        }
        if spent_alloc(m, p.as_os_str().len() + std::mem::size_of::<PathBuf>()) {
            return;
        }
        seen.push(p.clone());
    }
}

/// `Seen::lost`'s directories, as they come.
fn lost_cands(home: &Path, start: &Path, seen: &[PathBuf], m: &mut ComputeBudget) -> Vec<PathBuf> {
    if spent_alloc(
        m,
        home.as_os_str().len() + start.as_os_str().len() + paths_bytes(seen),
    ) {
        return vec![];
    }
    let mut v = vec![home.to_path_buf(), start.to_path_buf()];
    v.extend(seen.iter().cloned());
    v
}

/// Whether the command after unit `i` in the same text is an `exit` that
/// certainly ends the shell the `cd` ran in: not in a pipeline, a group or
/// the background (there it leaves only a child: round 5 blocker 6), and not
/// `return` (which fails outside a function and lets the line go on:
/// re-review blocker 3).
fn exits_after(units: &[Unit], i: usize, m: &mut ComputeBudget) -> bool {
    let u = &units[i];
    if spent(m, units.len() - i) {
        return false;
    }
    units[i + 1..]
        .iter()
        .find(|n| n.ctx == u.ctx)
        .is_some_and(|n| {
            n.pipe == 0
                && !n.background
                && !n.grouped
                && !n.seg.piped
                && n.seg.argv.first().is_some_and(|f| f == "exit")
                && n.eff.first().is_some_and(|f| base(f, m) == "exit")
        })
}

/// The directory state of one text (the line, a payload, a substitution):
/// each has its own `&&` chain.
struct Level {
    /// `Unit::ctx` of the text; `None` for the line itself.
    ctx: Option<u32>,
    depth: u8,
    /// Settled (one list) while a unit is read (`too_many`).
    cands: Dirs,
    /// where the shell is when an `&&` chain stopped early
    pool: Dirs,
    unknown: bool,
    /// The text runs in the shell of the one around it (`eval`, `source`).
    same_shell: bool,
    /// An `&&` chain ended at the last command: its stopping places join
    /// the candidates before the next command of this text, not before what
    /// the last command runs itself (payloads, substitutions, `-exec`),
    /// which runs only if the chain got that far (round 5 major).
    pending: bool,
    /// The join of the last command of this text seen so far.
    last_join: Join,
    /// `close_join` of the last command of this text seen so far.
    last_close: Option<Join>,
    /// The text ran where its owner may be in a child (round 6 item 7):
    /// past it the shell is where it was or where the text ended.
    union: bool,
    /// The last command of this text seen so far came after `||` and may
    /// not have run (round 7 item 2): a text it runs in this shell (`||
    /// eval …`, `|| source …`) then adds to where the shell may be.
    last_skippable: bool,
    /// The compound commands open at this point, outermost first.
    frames: Vec<Frame>,
}

/// One open compound command of a text (round 6 item 4): its commands keep
/// their own `&&` chain; the chain around it is put aside until it ends.
struct Frame {
    id: u32,
    kind: Compound,
    /// Where the shell was when the compound started.
    entry: Dirs,
    /// The chain around it, put aside.
    saved_pool: Dirs,
    saved_last_join: Join,
}

/// Ends the innermost compound: the shell carries on where its commands left
/// it (and, unless it is a `{ …; }` that always runs once, where it was
/// before: the body may not have run); where its chain may have stopped
/// joins the chain around it, which decides when that counts.
fn close_frame(lv: &mut Level, m: &mut ComputeBudget) {
    let Some(f) = lv.frames.pop() else { return };
    let inner = std::mem::take(&mut lv.pool);
    lv.pool = f.saved_pool;
    lv.pool.join(inner, m);
    if f.kind != Compound::Brace && !lv.unknown {
        lv.cands.join(f.entry, m);
    }
    lv.last_join = f.saved_last_join;
    lv.pending = false;
}

/// Ends a stopped `&&` chain: where it may have stopped becomes a candidate.
fn flush_pool(
    lv: &mut Level,
    seen: &mut Seen,
    home: &Path,
    start: &Path,
    w: &mut Walk,
    m: &mut ComputeBudget,
) {
    lv.pending = false;
    if lv.pool.is_empty() {
        return;
    }
    if lv.unknown {
        seen.push_all(&lv.pool, m);
        lv.pool = Dirs::default();
        lv.cands = seen.lost(home, start, m);
    } else {
        let pool = std::mem::take(&mut lv.pool);
        lv.cands.join(pool, m);
    }
    too_many(lv, seen, home, start, w, m);
}

/// Too many candidates to follow: the directory becomes unknown (asks).
fn too_many(
    lv: &mut Level,
    seen: &mut Seen,
    home: &Path,
    start: &Path,
    w: &mut Walk,
    m: &mut ComputeBudget,
) {
    // each folder once (D-208), before the count. Only the candidates,
    // which stay few: the pool of an `&&` chain grows by one folder per
    // command and is read again here on every command, so it is
    // deduplicated as it joins the candidates (`flush_pool`, then here),
    // once per chain (M1-57 round 2, review round 1, finding 5).
    lv.cands.settle(m);
    if !lv.unknown && lv.cands.as_slice().len() > MAX_CANDIDATES {
        seen.push_all(&lv.cands, m);
        seen.push_all(&lv.pool, m);
        lv.pool = Dirs::default();
        lv.unknown = true;
        w.unknown = true;
        lv.cands = seen.lost(home, start, m);
    }
}

/// Adds unit `i`'s words to `w`, each resolved against each of `cands`.
/// `false` when the walk ends there: too much for `dev`, or no budget left.
#[allow(clippy::too_many_arguments)]
fn read_words(
    w: &mut Walk,
    i: usize,
    unit: &Unit,
    cands: &[PathBuf],
    home: &Path,
    resolve: Resolver<'_>,
    opts: WalkOpts,
    m: &mut ComputeBudget,
) -> bool {
    for (word, role, src, tilde) in words_of(unit, opts, &mut w.overflow, m) {
        let paths = resolutions(&word, tilde, cands, home, resolve, m);
        w.total += paths.len();
        if w.uses.len() >= MAX_USES || w.total > MAX_PATHS {
            w.overflow = true;
            w.structural = true;
            return false;
        }
        if super::grow(&mut w.uses, m) {
            return false;
        }
        w.uses.push(Use {
            src,
            word,
            role,
            unit: i,
            paths,
        });
    }
    !(w.overflow || m.is_exhausted())
}

/// The words of units whose directories an earlier [`walk`] found (M1-67):
/// the words never move the shell, so that part isn't done again.
pub(super) fn walk_words(
    units: &[Unit],
    unit_cwd: Vec<CwdState>,
    unknown: bool,
    home: &Path,
    resolve: Resolver<'_>,
    opts: WalkOpts,
    m: &mut ComputeBudget,
) -> Walk {
    let mut w = Walk {
        unknown,
        ..Walk::default()
    };
    for (i, (unit, c)) in units.iter().zip(&unit_cwd).enumerate() {
        if spent(m, 1) || !read_words(&mut w, i, unit, c.as_slice(), home, resolve, opts, m) {
            break;
        }
    }
    w.unit_cwd = unit_cwd;
    w
}

/// Resolves every word against every directory the shell may be in.
///
/// A `cd` that is followed by `&&` moves the rest of that chain to its
/// target; after `;`, `||`, a newline or the end of an `&&` chain the shell
/// may be in the target or where it was before (the `cd` may have failed), so
/// both stay candidates. A command written as `cd DIR || exit` leaves only the
/// target. A change the engine can't follow makes the directory unknown:
/// every directory the line named, home and the start.
///
/// Each text (the line, a `sh -c` or `eval` payload, a substitution, a
/// here-doc a shell reads) keeps its own chain, starting where the text
/// around it is; when it ends, the text around it carries on where it was,
/// unless the text ran in the same shell (`eval`, `source`), which takes
/// over where it ended (re-review majors 1 and 2).
///
/// With `opts.fixed_cwd` (P1's units, wiring for §2): every unit is at
/// `start`, no `cd` moves it, and only words whose resolution doesn't
/// depend on the working directory are kept.
pub(super) fn walk(
    units: &[Unit],
    start: &Path,
    home: &Path,
    resolve: Resolver<'_>,
    opts: WalkOpts,
    m: &mut ComputeBudget,
) -> Walk {
    let mut w = Walk::default();
    let mut seen = Seen::default();
    let mut stack: Vec<Level> = vec![Level {
        ctx: None,
        depth: 0,
        cands: Dirs::of(vec![start.to_path_buf()]),
        pool: Dirs::default(),
        unknown: false,
        same_shell: false,
        pending: false,
        last_join: Join::Seq,
        last_close: None,
        union: false,
        last_skippable: false,
        frames: vec![],
    }];
    if opts.fixed_cwd {
        if spent_alloc(m, start.as_os_str().len() + 64) {
            return w;
        }
        let at_start = DirList::new(vec![start.to_path_buf()]);
        for (i, unit) in units.iter().enumerate() {
            if spent(m, 1) {
                return w;
            }
            if super::grow(&mut w.unit_cwd, m) {
                return w;
            }
            w.unit_cwd.push(CwdState::Known(Rc::clone(&at_start)));
            for (word, role, src, _) in words_of(unit, opts, &mut w.overflow, m) {
                // a literal `~` names `./~…`, which depends on the folder
                // (round 19): only the home reading is read here
                if !fixed_cwd_word(&word, home, start, m) {
                    continue;
                }
                let paths = vec![resolve(&word, start, home, m)];
                w.total += 1;
                if w.uses.len() >= MAX_USES || w.total > MAX_PATHS {
                    w.overflow = true;
                    w.structural = true;
                    return w;
                }
                if super::grow(&mut w.uses, m) {
                    return w;
                }
                w.uses.push(Use {
                    src,
                    word,
                    role,
                    unit: i,
                    paths,
                });
            }
            if w.overflow {
                return w;
            }
        }
        return w;
    }
    for (i, unit) in units.iter().enumerate() {
        if spent(m, 1 + stack.len()) {
            return w;
        }
        // leave the texts this unit isn't in
        while stack.len() > 1 {
            let top = &stack[stack.len() - 1];
            let other =
                top.depth > unit.level || (top.depth == unit.level && top.ctx != Some(unit.ctx));
            if !other {
                break;
            }
            let Some(mut done) = stack.pop() else { break };
            while !done.frames.is_empty() {
                if spent(m, 1) {
                    return w;
                }
                close_frame(&mut done, m);
            }
            if done.same_shell
                && let Some(parent) = stack.last_mut()
            {
                // the text ran in this shell: past it the shell is where the
                // text ended; where its chains stopped joins this text's
                // pool (it counts once this text's own chain is over). When
                // it may have run in a child, the shell may also still be
                // where it was (round 6 item 7).
                if done.unknown && !parent.unknown {
                    seen.push_all(&parent.cands, m);
                    seen.push_all(&parent.pool, m);
                    parent.pool = Dirs::default();
                    parent.unknown = true;
                    w.unknown = true;
                    parent.cands = seen.lost(home, start, m);
                } else if done.union {
                    parent.cands.join(done.cands, m);
                } else {
                    parent.cands = done.cands;
                }
                if !done.pool.is_empty() && !parent.unknown {
                    parent.pool.join(done.pool, m);
                    parent.pending |= parent.last_join != Join::And;
                }
            }
        }
        // enter the text it is in
        let top_depth = stack[stack.len() - 1].depth;
        if unit.level > top_depth || (unit.level > 0 && stack.len() == 1) {
            let top = &stack[stack.len() - 1];
            let entered = Level {
                ctx: Some(unit.ctx),
                depth: unit.level,
                cands: top.cands.share(m),
                pool: Dirs::default(),
                unknown: top.unknown,
                same_shell: unit.same_shell,
                pending: false,
                last_join: Join::Seq,
                last_close: None,
                union: unit.shell_union || (unit.same_shell && top.last_skippable),
                last_skippable: false,
                frames: vec![],
            };
            stack.push(entered);
        }
        let Some(lv) = stack.last_mut() else {
            return w;
        };
        // leave the compounds this unit isn't in, enter the ones it is in
        if spent(m, lv.frames.len() + unit.compound.len()) {
            return w;
        }
        let common = lv
            .frames
            .iter()
            .zip(&unit.compound)
            .take_while(|(f, c)| f.id == c.1)
            .count();
        if lv.frames.len() > common {
            while lv.frames.len() > common {
                close_frame(lv, m);
                if m.is_exhausted() {
                    return w;
                }
            }
            let closer = unit
                .seg
                .argv
                .first()
                .is_some_and(|f| matches!(f.as_str(), "}" | "fi" | "done" | "esac"));
            if !closer {
                // `( … ) && x`: the group's place in the chain is the join
                // written after it (none read: a `;`)
                let j = lv.last_close.unwrap_or(Join::Seq);
                if j == Join::And {
                    let c = lv.cands.share(m);
                    lv.pool.join(c, m);
                }
                lv.last_join = j;
                lv.pending = j != Join::And && !lv.pool.is_empty();
            }
        }
        for &(kind, id) in &unit.compound[common..] {
            if lv.pending {
                flush_pool(lv, &mut seen, home, start, &mut w, m);
            }
            // after `||` the compound may not run at all
            let kind = if kind == Compound::Brace && lv.last_join == Join::Or {
                Compound::Cond
            } else {
                kind
            };
            let entry = lv.cands.share(m);
            if spent_alloc(m, std::mem::size_of::<Frame>()) {
                return w;
            }
            lv.frames.push(Frame {
                id,
                kind,
                entry,
                saved_pool: std::mem::take(&mut lv.pool),
                saved_last_join: lv.last_join,
            });
            lv.last_join = Join::Seq;
        }
        too_many(lv, &mut seen, home, start, &mut w, m);
        if lv.pending {
            flush_pool(lv, &mut seen, home, start, &mut w, m);
        }
        let c = lv.cands.list();
        if super::grow(&mut w.unit_cwd, m) {
            return w;
        }
        w.unit_cwd.push(if lv.unknown {
            CwdState::Unknown(c)
        } else {
            CwdState::Known(c)
        });
        if !read_words(&mut w, i, unit, lv.cands.as_slice(), home, resolve, opts, m) {
            return w;
        }
        // a command piped into the next one doesn't end a chain: the
        // pipeline's status is its last command's
        if spent(m, units.len() - i) {
            return w;
        }
        let mid_pipe = unit.pipe != 0
            && units[i + 1..]
                .iter()
                .find(|n| n.ctx == unit.ctx && n.level == unit.level)
                .is_some_and(|n| n.pipe == unit.pipe);
        let join = if mid_pipe { Join::And } else { unit.join };
        // after `||` this command may not run (`a || cd x && y`: `y` may run
        // where the shell was): where it was stays a candidate
        let skipped_from = lv.last_join == Join::Or && !lv.unknown;
        let lv_skippable = lv.last_join == Join::Or;
        let entry = if skipped_from {
            lv.cands.share(m)
        } else {
            Dirs::default()
        };
        // a `cd` in a loop or a function body may run any number of times
        let repeats = lv
            .frames
            .iter()
            .any(|f| matches!(f.kind, Compound::Loop | Compound::Func));
        // a `cd` in a `( … )` group is followed inside it, and where it went
        // stays a candidate after it (the group's frame adds where the shell
        // was: round 7 major); in a pipeline or the background it is lost
        let in_paren = unit.compound.iter().any(|c| c.0 == Compound::Paren)
            && unit.pipe == 0
            && !unit.seg.piped
            && !unit.background;
        let followed = !unit.grouped || in_paren;
        // (once the directory is lost and the list of those named is full,
        // where this one goes adds nothing: only that it is a `cd` counts)
        let from = if lv.unknown && seen.is_full() {
            &[]
        } else {
            lv.cands.as_slice()
        };
        let effect = match cd_effect(unit, followed, from, start, home, resolve, m) {
            Some(Cd::Moved(t)) if repeats => Some(Cd::Lost(t)),
            e => e,
        };
        let moved = effect.is_some();
        match effect {
            None => {
                if join == Join::And {
                    let c = lv.cands.share(m);
                    lv.pool.join(c, m);
                }
            }
            Some(Cd::Moved(targets)) => {
                push_seen(&mut seen.dirs, &targets, m);
                if lv.unknown {
                    lv.cands = seen.lost(home, start, m);
                } else {
                    let from = std::mem::replace(&mut lv.cands, Dirs::of(targets));
                    if join == Join::And {
                        lv.pool.join(from, m);
                    } else if !(join == Join::Or && exits_after(units, i, m)) {
                        lv.cands.join(from, m);
                    }
                }
            }
            Some(Cd::Lost(targets)) => {
                push_seen(&mut seen.dirs, &targets, m);
                if !lv.unknown {
                    seen.push_all(&lv.cands, m);
                    seen.push_all(&lv.pool, m);
                }
                lv.pool = Dirs::default();
                lv.unknown = true;
                w.unknown = true;
                lv.cands = seen.lost(home, start, m);
            }
        }
        if skipped_from && moved && !lv.unknown {
            lv.cands.join(entry, m);
        }
        lv.last_join = join;
        lv.last_close = unit.close_join;
        lv.last_skippable = lv_skippable;
        if join != Join::And && !lv.pool.is_empty() {
            lv.pending = true;
        }
        too_many(lv, &mut seen, home, start, &mut w, m);
    }
    w
}
