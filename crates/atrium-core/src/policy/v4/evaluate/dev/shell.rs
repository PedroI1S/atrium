//! `dev`'s tolerant shell lexer (`policy/shell.rs` at `5c4d154f`), restored
//! for the §2 best-effort pass (D-178): one pass that yields simple commands
//! (argv, assignments, redirects) and looks inside substitutions and payloads
//! (`sh -c`, `eval`, `find -exec`, here-docs, piped `echo`).
//!
//! The logic is `dev`'s. The only changes (see `dev/mod.rs`):
//! - every scan, copy and match charges the shared budget `m` before it runs,
//!   and allocations are charged by size first (§8); a routine that finds the
//!   budget spent stops and returns what it has, which nothing trusts;
//! - `base` compares command names folded (CR-19, §4, §10 row 3);
//! - byte slices of a `&str` are at char boundaries.

use std::borrow::Cow;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::atomic::{AtomicU32, Ordering};

use crate::policy::model::{ComputeBudget, FoldRules, TildeAt, TildeLit, TildeMarks, UnitOrigin};
use crate::policy::v4::paths::sensitive::fold_listed_component;
use crate::policy::{Redirect, RedirectOp, Segment};

use super::super::dir_scan::DirScan;
use super::{grow, spent, spent_alloc, strings_bytes};

pub(super) const MAX_DEPTH: u8 = 6;

/// How a command is joined to the one after it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) enum Join {
    /// `;`, a newline, `&`, `|` or the end of the line.
    #[default]
    Seq,
    /// `&&`: the next command runs only if this one succeeded.
    And,
    /// `||`: the next command runs only if this one failed.
    Or,
}

/// One simple command, plus what the lexer saw inside it.
#[derive(Debug, Clone)]
pub(super) struct Unit {
    pub(super) seg: Segment,
    /// argv after reserved words and wrappers (`env`, `command`, `exec`, …).
    pub(super) eff: Vec<String>,
    /// Command and process substitution bodies found in this command.
    pub(super) subs: Vec<String>,
    /// One of `subs` is a process substitution (`<(…)` / `>(…)`), whose
    /// output or input is another process rather than text.
    pub(super) proc_sub: bool,
    /// Inside parentheses, a pipeline, or otherwise not in plain sequence:
    /// a `cd` here makes the working directory unknown.
    pub(super) grouped: bool,
    /// For `find … -exec CMD {} …`: the directories `find` walks.
    pub(super) exec_roots: Option<Vec<String>>,
    /// Produced by a payload or substitution, not written at top level.
    pub(super) derived: bool,
    /// Non-zero: the units sharing this number are one pipeline.
    pub(super) pipe: u32,
    /// The operator after this command, as written (top level of its text).
    pub(super) join: Join,
    /// Which text this command was written in: every `lex` call (the line,
    /// one payload, one substitution, one here-doc) has its own number, so
    /// the directory walk can keep one `&&` chain per text.
    pub(super) ctx: u32,
    /// How deeply that text is nested (0: the line itself).
    pub(super) level: u8,
    /// The text runs in the shell of the text around it (`eval`, `source`,
    /// `.`), so a `cd` in it moves that shell too; otherwise it runs in a
    /// child (`sh -c`, a substitution, `find -exec`, a pipe).
    pub(super) same_shell: bool,
    /// Followed by `&`: it runs in the background, in a child.
    pub(super) background: bool,
    /// The compound commands of its text it is inside, outermost first, each
    /// with a number unique to that compound (round 6 item 4): the directory
    /// walk keeps one `&&` chain per compound and joins it to the chain
    /// around it when the compound ends.
    pub(super) compound: Vec<(Compound, u32)>,
    /// The join written right after a `( … )` group this command ends
    /// (`(true) && x`): the group's own place in the chain around it.
    pub(super) close_join: Option<Join>,
    /// With `same_shell`: the owner (`eval`, `source`) may run in a child
    /// instead (in a pipeline, a group or the background), so the shell
    /// after it may be where it was or where the text ended (round 6 item 7).
    pub(super) shell_union: bool,
    /// The other readings of its wrappers (`eff` is the first): every check
    /// of what the command runs looks at all of them (M1-18, K1).
    pub(super) alt: Vec<Vec<String>>,
    /// Where it was written (M1-52 round 17): the byte offset of its first
    /// word that is not part of a redirect in the text it was lexed from,
    /// nested in the origin of the shell unit whose `-c` script that text
    /// is. `None` for a unit of any other text (`eval`, `| sh`, `find
    /// -exec`, a substitution, a here-doc or here-string body, `env -S`, a
    /// wrapper's other reading, `ambiguous_tail`, `crontab`): the exact
    /// model has no unit for it, and it takes only facts that add hard
    /// denies (`deny::unit_facts`).
    pub(super) origin: Option<UnitOrigin>,
    /// `dev`'s own reading of a leading `~` the shell doesn't expand (M1-52
    /// round 19), per argv word and redirect target of `seg`, in the order
    /// they were read; empty when no word has one. The cooked words keep
    /// their `~…` text (code payloads read them as text); only the unit's
    /// own path words (`words::walk`) and targets (`deny`'s
    /// `tilde_readings`) consult it.
    pub(super) tilde: TildeMarks,
    /// An unknown variable in an `env -S` text may make other words the
    /// command (issue 109). On one unit only for each command.
    pub(super) moved: bool,
}

impl Unit {
    /// `eff` and every other reading of the command's wrappers.
    pub(super) fn readings(&self) -> impl Iterator<Item = &[String]> {
        std::iter::once(self.eff.as_slice()).chain(self.alt.iter().map(Vec::as_slice))
    }

    /// The marks of `tilde` on the argv words that `eff` reads, by their
    /// index in `eff` (when `eff` is the end of `seg.argv`, as a reading
    /// without substituted words is), ascending. Empty when the unit has
    /// none or the budget is spent; charged first (§8).
    pub(super) fn eff_marks(
        &self,
        eff: &[String],
        m: &mut ComputeBudget,
    ) -> Vec<(usize, TildeLit)> {
        if self.tilde.is_empty() {
            return vec![];
        }
        let n = self.seg.argv.len();
        let Some(k0) = n.checked_sub(eff.len()) else {
            return vec![];
        };
        // §8 (round 20, Neon round 19, finding 5): `eff`'s length before
        // its bytes are summed, the comparison and the scan of the marks
        // before they run, and the result's one exact allocation before it
        // is made
        if spent(m, eff.len() + 1) {
            return vec![];
        }
        if spent(m, strings_bytes(eff) + 2 * self.tilde.len()) || self.seg.argv[k0..] != *eff {
            return vec![];
        }
        let n = self
            .tilde
            .iter()
            .filter(|(at, _)| matches!(at, TildeAt::Argv(k) if *k >= k0))
            .count();
        if spent_alloc(m, n * std::mem::size_of::<(usize, TildeLit)>()) {
            return vec![];
        }
        let mut out = Vec::with_capacity(n);
        for &(at, lit) in &self.tilde {
            if let TildeAt::Argv(k) = at
                && k >= k0
            {
                out.push((k - k0, lit));
            }
        }
        out
    }
}

/// Heap bytes of a unit's tilde marks (charged with a copy, §8).
pub(super) fn tilde_bytes(t: &TildeMarks) -> usize {
    t.len() * std::mem::size_of::<(TildeAt, TildeLit)>()
}

/// Heap bytes a copy of `u` allocates (charged before a copy, §8).
pub(super) fn unit_bytes(u: &Unit) -> usize {
    let seg = strings_bytes(&u.seg.argv)
        + u.seg
            .assignments
            .iter()
            .map(|(k, v)| k.len() + v.len() + 2 * std::mem::size_of::<String>())
            .sum::<usize>()
        + u.seg
            .redirects
            .iter()
            .map(|r| r.target.len() + std::mem::size_of::<Redirect>())
            .sum::<usize>();
    std::mem::size_of::<Unit>()
        + seg
        + strings_bytes(&u.eff)
        + strings_bytes(&u.subs)
        + u.exec_roots.as_deref().map_or(0, strings_bytes)
        + tilde_bytes(&u.tilde)
        + u.compound.len() * std::mem::size_of::<(Compound, u32)>()
        + u.alt.iter().map(|a| strings_bytes(a)).sum::<usize>()
}

/// What kind of compound command a command is inside.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Compound {
    /// `( … )`: a subshell.
    Paren,
    /// `{ …; }`: runs once, in this shell.
    Brace,
    /// `if`, `case`, `coproc`: the body may not run (or runs in a child).
    Cond,
    /// `while`, `until`, `for`, `select`: the body runs any number of times.
    Loop,
    /// A function body: runs only when called, any number of times.
    Func,
}

/// An unknown wrapper invocation whose readings exceeded the bounded search
/// limit, together with whether the command sits downstream of a pipe.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct UnboundedUnknown {
    pub(super) words: Vec<String>,
    pub(super) piped: bool,
}

#[derive(Debug, Clone, Default)]
pub(super) struct Lexed {
    pub(super) units: Vec<Unit>,
    /// Why rules and Home's read-only list must not allow the line.
    pub(super) reasons: Vec<String>,
    /// More commands than the checker takes on (`MAX_UNITS`).
    pub(super) overflow: bool,
    /// Words of an unknown wrapper invocation whose readings could not be
    /// bounded (M1-18, K1 fail-closed).
    pub(super) unbounded_unknown_words: Vec<UnboundedUnknown>,
    /// Every here-doc and here-string body at this level.
    pub(super) stdin_texts: Vec<String>,
    /// The number of this text (`Unit::ctx`).
    pub(super) ctx: u32,
}

/// Heap bytes a copy of `l` allocates.
fn lexed_bytes(l: &Lexed) -> usize {
    std::mem::size_of::<Lexed>()
        + l.units.iter().map(unit_bytes).sum::<usize>()
        + strings_bytes(&l.reasons)
        + strings_bytes(&l.stdin_texts)
        + l.unbounded_unknown_words
            .iter()
            .map(|u| strings_bytes(&u.words) + std::mem::size_of::<UnboundedUnknown>())
            .sum::<usize>()
}

/// Charges and copies `l` (§8).
fn clone_lexed(l: &Lexed, m: &mut ComputeBudget) -> Lexed {
    let n = l.units.len() + l.reasons.len() + l.stdin_texts.len();
    if spent(m, n) || spent_alloc(m, lexed_bytes(l)) {
        return Lexed {
            ctx: l.ctx,
            ..Lexed::default()
        };
    }
    l.clone()
}

/// Charges and copies `s` (§8). Empty when the budget is spent.
pub(super) fn own(s: &str, m: &mut ComputeBudget) -> String {
    if spent_alloc(m, s.len()) {
        return String::new();
    }
    s.to_string()
}

/// Charges and copies `v` (§8). Empty when the budget is spent.
pub(super) fn own_vec(v: &[String], m: &mut ComputeBudget) -> Vec<String> {
    if spent(m, v.len()) || spent_alloc(m, strings_bytes(v)) {
        return vec![];
    }
    v.to_vec()
}

/// `v.contains(x)`, charged by the bytes compared (§8).
pub(super) fn contains_vec(v: &[Vec<String>], x: &[String], m: &mut ComputeBudget) -> bool {
    if spent(m, v.len().saturating_mul(strings_bytes(x).max(1))) {
        return true;
    }
    v.iter().any(|e| e == x)
}

/// `v.contains(x)`, charged by the bytes compared (§8).
pub(super) fn contains_str(v: &[String], x: &str, m: &mut ComputeBudget) -> bool {
    if spent(m, v.len().saturating_mul(x.len().max(1))) {
        return true;
    }
    v.iter().any(|e| e == x)
}

pub(super) const MAX_UNITS: usize = 512;

struct Builder {
    assignments: Vec<(String, String)>,
    argv: Vec<String>,
    redirects: Vec<Redirect>,
    subs: Vec<String>,
    proc_sub: bool,
    /// For [`Runs`]: a word has a `$` or a backtick that the shell leaves as
    /// it is (`'$('`), or a backtick inside a `` `…` ``, whose `\` is gone.
    plain: bool,
    /// For [`Runs`]: a word has a `$[…]`, or a `${…}` that is more than a name
    /// (`subs` has the rest of what the shell runs).
    ran: bool,
    piped: bool,
    grouped: bool,
    pipe: u32,
    join: Join,
    background: bool,
    compound: Vec<(Compound, u32)>,
    close_join: Option<Join>,
    /// Char index of its first word that is not part of a redirect
    /// (`Unit::origin`, M1-52 round 17).
    start: Option<usize>,
    /// `Unit::tilde` (M1-52 round 19).
    tilde: TildeMarks,
}

static PIPE_IDS: AtomicU32 = AtomicU32::new(1);
static CTX_IDS: AtomicU32 = AtomicU32::new(1);
static GROUP_IDS: AtomicU32 = AtomicU32::new(1);

impl Builder {
    fn new(piped: bool, grouped: bool) -> Self {
        Self {
            pipe: 0,
            assignments: vec![],
            argv: vec![],
            redirects: vec![],
            subs: vec![],
            proc_sub: false,
            plain: false,
            ran: false,
            piped,
            grouped,
            join: Join::Seq,
            background: false,
            compound: vec![],
            close_join: None,
            start: None,
            tilde: vec![],
        }
    }
    fn is_empty(&self) -> bool {
        self.assignments.is_empty() && self.argv.is_empty() && self.redirects.is_empty()
    }
    /// For [`Runs`]: the `$` at `i`, outside `'…'`, which the lexer takes for
    /// a plain one. It starts a `$[…]`, or in zsh a `$X[ 1 ]`. And bash joins
    /// it to what is behind a `\` and a newline (`"$\⏎(…)"`), zsh doesn't:
    /// then both are noted, since it isn't clear.
    fn note_dollar(&mut self, chars: &[char], i: usize) {
        let starts = chars.get(i + 1) == Some(&'[')
            || parameter(chars, i).is_some_and(|end| zsh_goes_on(chars, end));
        self.ran |= starts || chars[i + 1..].starts_with(&['\\', '\n']);
        self.plain |= !starts && starts_no_run(chars, i);
    }
}

enum Pending {
    Redirect(u32, RedirectOp),
    HereString,
}

pub(super) fn is_name(s: &str) -> bool {
    let mut it = s.chars();
    match it.next() {
        Some(c) if c.is_ascii_alphabetic() || c == '_' => {}
        _ => return false,
    }
    it.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// How deeply the scanners below may nest (`$(` in `"` in `${` …) before
/// they give up and report the construct as unclosed (fail closed).
const MAX_SCAN_NEST: u16 = 128;

/// `chars[from..to]` as a `String`, charged by size (§8).
fn collect_chars(chars: &[char], from: usize, to: usize, m: &mut ComputeBudget) -> String {
    let from = from.min(chars.len());
    let to = to.min(chars.len()).max(from);
    let n = to - from;
    if spent_alloc(m, n.saturating_mul(4)) {
        return String::new();
    }
    chars[from..to].iter().collect()
}

/// `start` is just after the opening delimiter; returns the body and the
/// index just past the matching `)`.
///
/// Round 6 item 3: every scanner skips every quoting construct the shell
/// reads inside it with the same scanners, at any depth: in a `$(…)`,
/// quotes, `${…}`, `` `…` `` and nested `$(…)`/`$((…))`; in a `"…"`,
/// `$(…)`, `` `…` `` and `${…}`; in a `${…}`, all of them (a `'` only
/// outside double quotes).
fn scan_paren(chars: &[char], start: usize, m: &mut ComputeBudget) -> (String, usize, bool) {
    scan_paren_n(chars, start, 0, m)
}

fn scan_paren_n(
    chars: &[char],
    start: usize,
    n: u16,
    m: &mut ComputeBudget,
) -> (String, usize, bool) {
    if n > MAX_SCAN_NEST {
        return (
            collect_chars(chars, start, chars.len(), m),
            chars.len(),
            false,
        );
    }
    let mut depth = 1usize;
    let mut i = start;
    while i < chars.len() {
        if spent(m, 1) {
            return (String::new(), chars.len(), false);
        }
        match chars[i] {
            '\\' => i += 1,
            '\'' => {
                i += 1;
                while i < chars.len() && chars[i] != '\'' {
                    if spent(m, 1) {
                        return (String::new(), chars.len(), false);
                    }
                    i += 1;
                }
            }
            '"' => {
                let (end, _) = skip_dq(chars, i + 1, n + 1, m);
                i = end;
                continue;
            }
            '`' => {
                let (_, end, _) = scan_backtick(chars, i + 1, m);
                i = end;
                continue;
            }
            '$' if chars.get(i + 1) == Some(&'{') => {
                let (_, j, closed) = scan_dollar_brace_n(chars, i + 2, false, n + 1, m);
                if !closed {
                    return (
                        collect_chars(chars, start, chars.len(), m),
                        chars.len(),
                        false,
                    );
                }
                i = j + 1;
                continue;
            }
            '(' => depth += 1,
            ')' => {
                depth -= 1;
                if depth == 0 {
                    return (collect_chars(chars, start, i, m), i + 1, true);
                }
            }
            _ => {}
        }
        i += 1;
    }
    (
        collect_chars(chars, start, chars.len(), m),
        chars.len(),
        false,
    )
}

/// From just after an opening `"`: the index just past the closing `"`, and
/// whether there was one. `$(…)`, `` `…` `` and `${…}` inside are skipped
/// whole (their quotes are their own).
fn skip_dq(chars: &[char], start: usize, n: u16, m: &mut ComputeBudget) -> (usize, bool) {
    if n > MAX_SCAN_NEST {
        return (chars.len(), false);
    }
    let mut i = start;
    while i < chars.len() {
        if spent(m, 1) {
            return (chars.len(), false);
        }
        match chars[i] {
            '"' => return (i + 1, true),
            '\\' => i += 2,
            '$' if chars.get(i + 1) == Some(&'(') => {
                let (_, end, ok) = scan_paren_n(chars, i + 2, n + 1, m);
                if !ok {
                    return (chars.len(), false);
                }
                i = end;
            }
            '$' if chars.get(i + 1) == Some(&'{') => {
                let (_, j, closed) = scan_dollar_brace_n(chars, i + 2, true, n + 1, m);
                if !closed {
                    return (chars.len(), false);
                }
                i = j + 1;
            }
            '`' => {
                let (_, end, ok) = scan_backtick(chars, i + 1, m);
                if !ok {
                    return (chars.len(), false);
                }
                i = end;
            }
            _ => i += 1,
        }
    }
    (chars.len(), false)
}

fn scan_backtick(chars: &[char], start: usize, m: &mut ComputeBudget) -> (String, usize, bool) {
    let mut i = start;
    let mut body = String::new();
    while i < chars.len() {
        if spent(m, 1) || spent_alloc(m, 4) {
            return (String::new(), chars.len(), false);
        }
        match chars[i] {
            '\\' if i + 1 < chars.len() => {
                body.push(chars[i + 1]);
                i += 2;
                continue;
            }
            '`' => return (body, i + 1, true),
            c => body.push(c),
        }
        i += 1;
    }
    (body, chars.len(), false)
}

/// For [`Builder::plain`]: whether `chars[i]`, which the shell leaves as it
/// is, looks like the start of a run once the quotes are gone (`'$('`,
/// `"$""("`). A `$[…]` outside `'…'` is one: the old `$((…))`. A `${NAME}` is
/// none, whoever reads it.
fn starts_no_run(chars: &[char], i: usize) -> bool {
    match (chars[i], chars.get(i + 1)) {
        // (`'kill $$'`: whatever follows, [`shell_run`] isn't sure of it)
        ('$', Some('\'' | '"')) if i > 0 && chars[i - 1] == '$' => false,
        ('`', _) | ('$', None) => true,
        ('$', Some('{')) => {
            let behind = chars[i + 2..].iter();
            let mut behind = behind.skip_while(|c| c.is_ascii_alphanumeric() || **c == '_');
            behind.next() != Some(&'}')
        }
        ('$', Some('(' | '[' | '\'' | '"' | '\\')) => true,
        _ => parameter(chars, i).is_some_and(|end| zsh_goes_on(chars, end)),
    }
}

/// Substitution bodies in text that is expanded but not word-split (here-doc
/// bodies, `$((…))`).
pub(super) fn find_substitutions(text: &str, m: &mut ComputeBudget) -> Vec<String> {
    if spent(m, text.len()) || spent_alloc(m, text.len().saturating_mul(4)) {
        return vec![];
    }
    let chars: Vec<char> = text.chars().collect();
    let mut out = vec![];
    let mut i = 0;
    while i < chars.len() {
        if spent(m, 1) {
            return out;
        }
        if chars[i] == '$' && chars.get(i + 1) == Some(&'(') {
            let (body, end, _) = scan_paren(&chars, i + 2, m);
            if spent_alloc(m, std::mem::size_of::<String>()) {
                return out;
            }
            out.push(body);
            i = end;
        } else if chars[i] == '`' {
            let (body, end, _) = scan_backtick(&chars, i + 1, m);
            if spent_alloc(m, std::mem::size_of::<String>()) {
                return out;
            }
            out.push(body);
            i = end;
        } else {
            i += 1;
        }
    }
    out
}

/// The body of a `${…}` starting at `start` (just after the `{`) and the
/// index of its closing `}`: quotes, escapes, `$(…)`, `` `…` `` and nested
/// `${…}` inside don't end it (`${x:-"}"}`, `"${x:-"'"}"`,
/// `"${x:-$(echo '"')}"`). Inside double quotes (`in_dq`) a single quote is
/// an ordinary character. The flag is false when no closing `}` was found.
fn scan_dollar_brace(
    chars: &[char],
    start: usize,
    in_dq: bool,
    m: &mut ComputeBudget,
) -> (String, usize, bool) {
    scan_dollar_brace_n(chars, start, in_dq, 0, m)
}

fn scan_dollar_brace_n(
    chars: &[char],
    start: usize,
    in_dq: bool,
    n: u16,
    m: &mut ComputeBudget,
) -> (String, usize, bool) {
    let start = start.min(chars.len());
    if n > MAX_SCAN_NEST {
        return (
            collect_chars(chars, start, chars.len(), m),
            chars.len(),
            false,
        );
    }
    let mut j = start;
    let unclosed = |m: &mut ComputeBudget| {
        (
            collect_chars(chars, start, chars.len(), m),
            chars.len(),
            false,
        )
    };
    while j < chars.len() {
        if spent(m, 1) {
            return (String::new(), chars.len(), false);
        }
        match chars[j] {
            '}' => return (collect_chars(chars, start, j, m), j, true),
            '\\' => j += 2,
            '$' if chars.get(j + 1) == Some(&'(') => {
                let (_, end, ok) = scan_paren_n(chars, j + 2, n + 1, m);
                if !ok {
                    return unclosed(m);
                }
                j = end;
            }
            '$' if chars.get(j + 1) == Some(&'{') => {
                let (_, k, closed) = scan_dollar_brace_n(chars, j + 2, in_dq, n + 1, m);
                if !closed {
                    return unclosed(m);
                }
                j = k + 1;
            }
            '`' => {
                let (_, end, ok) = scan_backtick(chars, j + 1, m);
                if !ok {
                    return unclosed(m);
                }
                j = end;
            }
            '"' => {
                let (end, ok) = skip_dq(chars, j + 1, n + 1, m);
                if !ok {
                    return unclosed(m);
                }
                j = end;
            }
            '\'' if !in_dq => {
                j += 1;
                while j < chars.len() && chars[j] != '\'' {
                    if spent(m, 1) {
                        return (String::new(), chars.len(), false);
                    }
                    j += 1;
                }
                if j >= chars.len() {
                    return unclosed(m);
                }
                j += 1;
            }
            _ => j += 1,
        }
    }
    unclosed(m)
}

/// A `${…}` with no closing `}` where quotes are read the shell's way: a
/// shell that reads them otherwise ends it at the first `}`, and what
/// follows is a command line too, checked as one (round 5 blocker 2).
fn ambiguous_tail(chars: &[char], start: usize, tails: &mut Vec<String>, m: &mut ComputeBudget) {
    let start = start.min(chars.len());
    if spent(m, chars.len() - start) {
        return;
    }
    if let Some(k) = chars[start..].iter().position(|c| *c == '}') {
        let rest = collect_chars(chars, start + k + 1, chars.len(), m);
        if spent(m, rest.len()) {
            return;
        }
        if !rest.trim().is_empty() && !spent_alloc(m, std::mem::size_of::<String>()) {
            tails.push(rest);
        }
    }
}

/// How a pass reads the texts `env -S` splits (issue 109).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) enum EnvRead {
    /// `dev`'s own reading: the words between blanks, quotes and all. Every
    /// line is read this way first, so no verdict gets weaker.
    #[default]
    AsBefore,
    /// As `env` splits them (`split_env_text`), at any depth, a variable
    /// whose value Atrium doesn't know kept as written.
    Kept,
    /// The same, with those variables unset up to the command's name.
    Unset,
    /// Like `Unset`, but the first one that is a whole word in the place of an
    /// option is a `-u`: the next word is its value, and gone too.
    Taken,
}

/// The texts lexed so far, and how `env -S` is read in them.
#[derive(Default)]
pub(super) struct LexCache {
    texts: HashMap<(String, u8), Rc<Lexed>>,
    env: EnvRead,
    /// The next command's first `env -S` text finds `HOME` and `PWD` as they
    /// were before the line (`folders_are_known`).
    folders: bool,
    /// Whether an unknown variable was read in an `env -S` text, so that the
    /// `Unset` reading may differ from the `Kept` one. For the whole line, and
    /// never cleared: once is enough, so a text that comes from `texts` the
    /// second time needn't set it again. The same goes for the next two.
    env_vars: bool,
    /// Whether the `Taken` reading may differ from the `Unset` one.
    env_takes: bool,
    /// Whether an `env` has an option that no build knows (`read_env_argv`).
    env_unknown: bool,
}

fn refresh_ids(l: &mut Lexed, m: &mut ComputeBudget) {
    let n = l.units.len() + l.units.iter().map(|u| u.compound.len()).sum::<usize>();
    if spent(m, n) || spent_alloc(m, n.saturating_mul(24)) {
        return;
    }
    let mut ctx_map: HashMap<u32, u32> = HashMap::new();
    let mut pipe_map: HashMap<u32, u32> = HashMap::new();
    let mut group_map: HashMap<u32, u32> = HashMap::new();
    l.ctx = *ctx_map
        .entry(l.ctx)
        .or_insert_with(|| CTX_IDS.fetch_add(1, Ordering::Relaxed));
    for u in &mut l.units {
        u.ctx = *ctx_map
            .entry(u.ctx)
            .or_insert_with(|| CTX_IDS.fetch_add(1, Ordering::Relaxed));
        if u.pipe != 0 {
            u.pipe = *pipe_map
                .entry(u.pipe)
                .or_insert_with(|| PIPE_IDS.fetch_add(1, Ordering::Relaxed));
        }
        for (_, gid) in &mut u.compound {
            *gid = *group_map
                .entry(*gid)
                .or_insert_with(|| GROUP_IDS.fetch_add(1, Ordering::Relaxed));
        }
    }
}

pub(super) fn lex(line: &str, m: &mut ComputeBudget) -> Lexed {
    lex_as(line, EnvRead::AsBefore, m).0
}

/// [`lex`] with `env -S` read as `env` says, and the reading that must follow
/// for an unknown variable in one of its texts (`LexCache::env_vars` and
/// `env_takes`). What can only be told of the whole line is noted here:
/// - an option that no build of `env` knows, and a variable anywhere in the
///   line, also in a word that wasn't read as a text;
/// - two commands with a variable that may move the command (`Unit::moved`),
///   in a pipe or one inside another: each reading has both variables set or
///   both empty, and what runs may need one of each.
pub(super) fn lex_as(line: &str, env: EnvRead, m: &mut ComputeBudget) -> (Lexed, Option<EnvRead>) {
    let mut cache = LexCache {
        env,
        ..LexCache::default()
    };
    let mut l = lex_depth_uncached(line, 0, false, &mut cache, m);
    if env == EnvRead::AsBefore || spent(m, line.len() + l.units.len()) {
        return (l, None);
    }
    let unknown = env == EnvRead::Kept && cache.env_unknown;
    let moved = l.units.iter().filter(|u| u.moved);
    if (unknown && (cache.env_vars || line.contains("${")))
        || (moved.clone().count() > 1 && moved.clone().any(|u| u.pipe != 0 || u.level > 0))
    {
        let left_out = &mut l.unbounded_unknown_words;
        note_left_out(left_out, vec!["env".into(), "${}".into()], false, m);
    }
    let next = match env {
        EnvRead::Kept if cache.env_vars => Some(EnvRead::Unset),
        EnvRead::Unset if cache.env_takes => Some(EnvRead::Taken),
        _ => None,
    };
    (l, next)
}

fn lex_depth_cached(
    line: &str,
    depth: u8,
    cache: &mut LexCache,
    m: &mut ComputeBudget,
) -> Rc<Lexed> {
    if depth > MAX_DEPTH {
        if spent_alloc(m, 32) {
            return Rc::new(Lexed::default());
        }
        return Rc::new(Lexed {
            ctx: CTX_IDS.fetch_add(1, Ordering::Relaxed),
            reasons: vec!["nested too deeply".into()],
            ..Lexed::default()
        });
    }
    // building the key copies the line; the lookup hashes and compares it
    if spent(m, line.len().saturating_mul(2)) || spent_alloc(m, line.len()) {
        return Rc::new(Lexed::default());
    }
    let key = (line.to_string(), depth);
    if let Some(hit) = cache.texts.get(&key) {
        return Rc::clone(hit);
    }
    let res = Rc::new(lex_depth_uncached(line, depth, true, cache, m));
    if cache.texts.len() < 4096 && !spent_alloc(m, line.len() + 64) {
        cache.texts.insert(key, Rc::clone(&res));
    }
    res
}

fn lex_depth_fresh(line: &str, depth: u8, cache: &mut LexCache, m: &mut ComputeBudget) -> Lexed {
    let cached = lex_depth_cached(line, depth, cache, m);
    let mut l = clone_lexed(&cached, m);
    refresh_ids(&mut l, m);
    l
}

/// Pushes a reason, charged by size (§8).
fn reason(out: &mut Lexed, r: &str, m: &mut ComputeBudget) {
    if !spent_alloc(m, r.len() + std::mem::size_of::<String>()) {
        out.reasons.push(r.to_string());
    }
}

fn lex_depth_uncached(
    line: &str,
    depth: u8,
    derived: bool,
    cache: &mut LexCache,
    m: &mut ComputeBudget,
) -> Lexed {
    let mut out = Lexed {
        ctx: CTX_IDS.fetch_add(1, Ordering::Relaxed),
        ..Lexed::default()
    };
    if depth > MAX_DEPTH {
        reason(&mut out, "nested too deeply", m);
        return out;
    }
    if spent(m, line.len().saturating_mul(2)) || spent_alloc(m, line.len().saturating_mul(4)) {
        return out;
    }
    let chars: Vec<char> = line.chars().collect();
    // each char's byte offset, for `Unit::origin` (M1-52 round 17), when a
    // char is wider than a byte; charged first
    let byte_at: Vec<usize> = if line.is_ascii() {
        vec![]
    } else {
        if spent_alloc(m, chars.len().saturating_mul(std::mem::size_of::<usize>())) {
            return out;
        }
        line.char_indices().map(|(b, _)| b).collect()
    };
    let byte_of = |c: usize| {
        if byte_at.is_empty() {
            c
        } else {
            byte_at.get(c).copied().unwrap_or(line.len())
        }
    };
    // Shells treat `\r` as a word character; any other control character is
    // something this lexer can't vouch for.
    if chars.iter().any(|c| {
        (c.is_control() && !matches!(c, '\n' | '\t' | '\r')) || matches!(c, '\u{2028}' | '\u{2029}')
    }) {
        reason(&mut out, "control character", m);
    }
    let mut bodies: Vec<(usize, String)> = vec![];
    let mut i = 0usize;
    let mut cur = Builder::new(false, false);
    let mut paren_depth = 0usize;
    let mut pending: Option<Pending> = None;
    let mut heredocs: Vec<(String, bool, bool)> = vec![];
    // the command each here-doc belongs to (the one holding the `<<`)
    let mut heredoc_owners: Vec<usize> = vec![];
    let mut raw_units: Vec<Builder> = vec![];
    // Open `( … )` groups (`true`) and `{ …; }`, `if`, `while`, `until`,
    // `for`, `case`, `select` bodies (`false`); `Some(pipe)` for one a pipe
    // feeds (`… | (true; sh)`, `… | { :; sh; }`, `… | if …; then sh; fi`):
    // every command in it may read the pipe (re-review blocker 5).
    // (kind, the pipe feeding it, its number)
    let mut groups: Vec<(Compound, Option<u32>, u32)> = vec![];
    // `f()` was just read: the next compound is a function body
    let mut fn_def = false;
    // a `( … )` group just closed: redirections that follow are its own
    // (`(true) > /dev/null && x`), and so is the join after them
    let mut after_paren = false;
    // text after an unclosed `${…}` (see `ambiguous_tail`)
    let mut tails: Vec<String> = vec![];

    macro_rules! fresh {
        () => {{
            let mut next = Builder::new(false, paren_depth > 0);
            if let Some(id) = groups.iter().rev().find_map(|g| g.1) {
                next.piped = true;
                next.grouped = true;
                next.pipe = id;
            }
            next
        }};
    }
    macro_rules! flush {
        () => {{
            #[allow(unused_assignments)]
            {
                after_paren = false;
            }
            let next = fresh!();
            let mut b = std::mem::replace(&mut cur, next);
            if !b.is_empty() {
                if spent(m, groups.len())
                    || spent_alloc(
                        m,
                        std::mem::size_of::<Builder>()
                            + groups.len() * std::mem::size_of::<(Compound, u32)>(),
                    )
                {
                    return out;
                }
                b.compound = groups.iter().map(|g| (g.0, g.2)).collect();
                raw_units.push(b);
            }
        }};
    }

    while i < chars.len() {
        if spent(m, 1) {
            return out;
        }
        let c = chars[i];
        // Separators and whitespace.
        match c {
            ' ' | '\t' => {
                i += 1;
                continue;
            }
            '\\' if chars.get(i + 1) == Some(&'\n') => {
                i += 2;
                continue;
            }
            '\n' => {
                i += 1;
                flush!();
                // Here-doc bodies start on the next line.
                let owners = std::mem::take(&mut heredoc_owners);
                for (hd_idx, (delim, strip, quoted)) in
                    std::mem::take(&mut heredocs).into_iter().enumerate()
                {
                    let owner = owners.get(hd_idx).copied().unwrap_or(usize::MAX);
                    let mut body = String::new();
                    loop {
                        if i >= chars.len() {
                            break;
                        }
                        let mut j = i;
                        while j < chars.len() && chars[j] != '\n' {
                            if spent(m, 1) {
                                return out;
                            }
                            j += 1;
                        }
                        let l = collect_chars(&chars, i, j, m);
                        i = (j + 1).min(chars.len());
                        let t = if strip {
                            l.trim_start_matches('\t')
                        } else {
                            l.as_str()
                        };
                        if spent(m, t.len()) {
                            return out;
                        }
                        if t == delim {
                            break;
                        }
                        if spent_alloc(m, l.len() + 1) {
                            return out;
                        }
                        body.push_str(&l);
                        body.push('\n');
                    }
                    if spent_alloc(m, body.len() + std::mem::size_of::<(usize, String)>()) {
                        return out;
                    }
                    bodies.push((owner, body.clone()));
                    if !quoted {
                        for sub in find_substitutions(&body, m) {
                            if let Some(last) = raw_units.last_mut()
                                && !spent_alloc(m, std::mem::size_of::<String>())
                            {
                                last.subs.push(sub);
                            }
                        }
                    }
                }
                continue;
            }
            ';' => {
                i += if chars.get(i + 1) == Some(&';') { 2 } else { 1 };
                flush!();
                continue;
            }
            '(' | ')' => {
                reason(&mut out, "subshell", m);
                i += 1;
                if c == '(' {
                    // `f()` / `f ()`: a function definition, not a subshell
                    let mut k = i;
                    while matches!(chars.get(k), Some(' ' | '\t')) {
                        if spent(m, 1) {
                            return out;
                        }
                        k += 1;
                    }
                    // at any command position: after `{`, `!`, `time -p`,
                    // `coproc`, `then`, … too (round 7 item 4)
                    let n = cur.argv.len();
                    let def_position = n >= 1
                        && (opens_body(&cur.argv[..n - 1], m)
                            || (n >= 2
                                && cur.argv[n - 2] == "function"
                                && opens_body(&cur.argv[..n - 2], m)));
                    if chars.get(k) == Some(&')') && cur.assignments.is_empty() && def_position {
                        reason(&mut out, "function definition", m);
                        i = k + 1;
                        // the name and the body are one command: its place
                        // in a chain is the join after the body
                        cur.join = Join::And;
                        flush!();
                        fn_def = true;
                        continue;
                    }
                    // `… | (sh)`: the group's commands read the pipe
                    let g = (cur.is_empty() && cur.piped).then_some(cur.pipe);
                    let kind = if std::mem::take(&mut fn_def) {
                        Compound::Func
                    } else {
                        Compound::Paren
                    };
                    flush!();
                    paren_depth += 1;
                    if spent_alloc(m, std::mem::size_of::<(Compound, Option<u32>, u32)>()) {
                        return out;
                    }
                    groups.push((kind, g, GROUP_IDS.fetch_add(1, Ordering::Relaxed)));
                    cur = fresh!();
                    cur.grouped = true;
                } else {
                    // the commands inside belong to the group
                    flush!();
                    paren_depth = paren_depth.saturating_sub(1);
                    if groups
                        .last()
                        .is_some_and(|g| matches!(g.0, Compound::Paren | Compound::Func))
                    {
                        groups.pop();
                    } else {
                        // `case x in a)`: a pattern, not a group
                    }
                    cur = fresh!();
                    cur.grouped = cur.grouped || paren_depth > 0;
                    after_paren = true;
                }
                continue;
            }
            '&' if chars.get(i + 1) == Some(&'&') => {
                i += 2;
                if group_tail(&cur, after_paren)
                    && let Some(last) = raw_units.last_mut()
                {
                    // `( … ) && x`
                    last.close_join = Some(Join::And);
                }
                cur.join = Join::And;
                flush!();
                continue;
            }
            '&' if chars.get(i + 1) == Some(&'>') => {
                // `&>` / `&>>`
                let (op, n) = if chars.get(i + 2) == Some(&'>') {
                    (RedirectOp::Append, 3)
                } else {
                    (RedirectOp::Write, 2)
                };
                i += n;
                pending = Some(Pending::Redirect(1, op));
                continue;
            }
            '&' => {
                reason(&mut out, "backgrounding", m);
                i += 1;
                cur.background = true;
                flush!();
                continue;
            }
            '|' => {
                let is_pipe = chars.get(i + 1) != Some(&'|');
                i += if is_pipe && chars.get(i + 1) == Some(&'&') {
                    2
                } else if is_pipe {
                    1
                } else {
                    2
                };
                // `( … ) | x`: the group's place in the chain is the
                // pipeline's (round 7 major)
                if is_pipe
                    && after_paren
                    && group_tail(&cur, after_paren)
                    && let Some(last) = raw_units.last_mut()
                {
                    last.close_join = Some(Join::And);
                }
                // Both ends of a pipeline are not in plain sequence.
                cur.grouped |= is_pipe;
                if is_pipe && cur.pipe == 0 {
                    cur.pipe = PIPE_IDS.fetch_add(1, Ordering::Relaxed);
                }
                let id = cur.pipe;
                if !is_pipe {
                    if group_tail(&cur, after_paren)
                        && let Some(last) = raw_units.last_mut()
                    {
                        // `( … ) || x`
                        last.close_join = Some(Join::Or);
                    }
                    cur.join = Join::Or;
                }
                flush!();
                if is_pipe {
                    cur.piped = true;
                    cur.grouped = true;
                    cur.pipe = id;
                }
                continue;
            }
            '#' => {
                while i < chars.len() && chars[i] != '\n' {
                    if spent(m, 1) {
                        return out;
                    }
                    i += 1;
                }
                continue;
            }
            _ => {}
        }

        // Redirection operators (with an optional leading fd number).
        if c == '<' || c == '>' {
            if chars.get(i + 1) == Some(&'(') {
                // process substitution: handled as part of a word below
            } else {
                let fd_default = if c == '<' { 0 } else { 1 };
                let before = heredocs.len();
                i = lex_redirect(
                    &chars,
                    i,
                    fd_default,
                    &mut pending,
                    &mut heredocs,
                    &mut out,
                    m,
                );
                if heredocs.len() > before {
                    if spent_alloc(m, std::mem::size_of::<usize>()) {
                        return out;
                    }
                    heredoc_owners.push(raw_units.len());
                }
                continue;
            }
        }

        // A word.
        let mut word = String::new();
        let mut unq_glob = false;
        let mut brace = false;
        let mut expansion = false;
        let mut quoted_prefix_empty = true; // no quote seen before first char
        let mut assign_name_end: Option<usize> = None;
        // M1-52 round 18 (D-209): a word-initial unquoted `~` whose tilde
        // prefix (up to the first unquoted `/` or the end of the word) holds
        // a quoted or escaped byte is a literal `~`, as in bash, zsh and P1
        // (`~''/x`, `~""/x`, `~\/x`). A `\<newline>` is a line continuation,
        // not quoting (`~\<newline>/x` is home). Round 19 (Neon round 18,
        // finding 2): an unquoted `{` ends the prefix too, as brace
        // expansion runs first (`~{,''}/x` is `~/x` and `~''/x`).
        let mut tilde_open = false;
        let mut tilde_quoted = false;
        // the word's first byte is that unquoted `~` (round 19)
        let mut tilde_home = false;
        // round 20 (Neon round 19, finding 2): the word has a quote or an
        // escape anywhere, and an unquoted `{`, so a brace branch may start
        // with a literal `~` (`~{,''}/x`, `{~'',x}/y`, `{,''}~/x`)
        let mut has_quote = false;
        let mut saw_brace = false;
        let start_i = i;
        while i < chars.len() {
            // one step, and at most one char (4 bytes) copied into the word
            if spent(m, 1) || spent_alloc(m, 4) {
                return out;
            }
            let c = chars[i];
            match c {
                ' ' | '\t' | '\n' | ';' | '&' | '|' | '(' | ')' => break,
                '<' | '>' if chars.get(i + 1) != Some(&'(') => {
                    // `2>file`: digits directly before a redirect are the fd.
                    break;
                }
                '\\' => {
                    if let Some(n) = chars.get(i + 1) {
                        if *n != '\n' {
                            word.push(*n);
                            tilde_quoted |= tilde_open;
                            has_quote = true;
                            cur.plain |= starts_no_run(&chars, i + 1);
                        }
                        i += 2;
                    } else {
                        i += 1;
                    }
                    quoted_prefix_empty = false;
                }
                '\'' => {
                    i += 1;
                    quoted_prefix_empty = false;
                    tilde_quoted |= tilde_open;
                    has_quote = true;
                    let mut closed = false;
                    while i < chars.len() {
                        if spent(m, 1) || spent_alloc(m, 4) {
                            return out;
                        }
                        if chars[i] == '\'' {
                            closed = true;
                            i += 1;
                            break;
                        }
                        word.push(chars[i]);
                        cur.plain |= starts_no_run(&chars, i);
                        i += 1;
                    }
                    if !closed {
                        reason(&mut out, "unterminated quote", m);
                    }
                }
                '"' => {
                    i += 1;
                    quoted_prefix_empty = false;
                    tilde_quoted |= tilde_open;
                    has_quote = true;
                    let mut closed = false;
                    while i < chars.len() {
                        if spent(m, 1) || spent_alloc(m, 4) {
                            return out;
                        }
                        match chars[i] {
                            '"' => {
                                closed = true;
                                i += 1;
                                break;
                            }
                            '\\' if matches!(
                                chars.get(i + 1),
                                Some('$' | '`' | '"' | '\\' | '\n')
                            ) =>
                            {
                                if chars[i + 1] != '\n' {
                                    word.push(chars[i + 1]);
                                    cur.plain |= starts_no_run(&chars, i + 1);
                                }
                                i += 2;
                            }
                            '$' if chars.get(i + 1) == Some(&'(') => {
                                let (body, end, ok) = scan_paren(&chars, i + 2, m);
                                if !ok {
                                    reason(&mut out, "unterminated substitution", m);
                                }
                                if spent_alloc(m, body.len() + 3) {
                                    return out;
                                }
                                word.push_str("$(");
                                word.push_str(&body);
                                word.push(')');
                                cur.subs.push(body);
                                expansion = true;
                                i = end;
                            }
                            '`' => {
                                let (body, end, ok) = scan_backtick(&chars, i + 1, m);
                                if !ok {
                                    reason(&mut out, "unterminated substitution", m);
                                }
                                if spent_alloc(m, body.len() + 2) {
                                    return out;
                                }
                                word.push('`');
                                word.push_str(&body);
                                word.push('`');
                                cur.plain |= body.contains('`');
                                cur.subs.push(body);
                                expansion = true;
                                i = end;
                            }
                            '$' if chars.get(i + 1) == Some(&'{') => {
                                // `"${x:-"'"}"`: the inner quotes belong to
                                // the expansion (round 5 blocker 2)
                                let (body, j, closed) = scan_dollar_brace(&chars, i + 2, true, m);
                                if !closed {
                                    ambiguous_tail(&chars, i + 2, &mut tails, m);
                                }
                                if spent_alloc(m, body.len() + 3) {
                                    return out;
                                }
                                word.push_str("${");
                                word.push_str(&body);
                                word.push('}');
                                cur.ran |= !is_name(&body);
                                for sub in find_substitutions(&body, m) {
                                    cur.subs.push(sub);
                                }
                                expansion = true;
                                i = (j + 1).min(chars.len());
                            }
                            '$' => {
                                expansion = true;
                                word.push('$');
                                cur.note_dollar(&chars, i);
                                i += 1;
                            }
                            ch => {
                                word.push(ch);
                                i += 1;
                            }
                        }
                    }
                    if !closed {
                        reason(&mut out, "unterminated quote", m);
                    }
                }
                '$' => {
                    expansion = true;
                    if chars.get(i + 1) == Some(&'(') {
                        let dbl = chars.get(i + 2) == Some(&'(');
                        let (body, end, ok) = scan_paren(&chars, i + 2, m);
                        if !ok {
                            reason(&mut out, "unterminated substitution", m);
                        }
                        if spent_alloc(m, body.len() + 3) {
                            return out;
                        }
                        word.push_str("$(");
                        word.push_str(&body);
                        word.push(')');
                        if dbl {
                            for s in find_substitutions(&body, m) {
                                cur.subs.push(s);
                            }
                        }
                        cur.subs.push(body);
                        i = end;
                    } else if chars.get(i + 1) == Some(&'\'') {
                        // ANSI-C quoting: contents are escape sequences.
                        // (`dev` reads the word as written; no `$'…'`
                        // decoding, so nothing here for §12's M1-28 drop.)
                        word.push('$');
                        cur.plain = true;
                        i += 1;
                    } else if chars.get(i + 1) == Some(&'{') {
                        let (body, j, closed) = scan_dollar_brace(&chars, i + 2, false, m);
                        if !closed {
                            ambiguous_tail(&chars, i + 2, &mut tails, m);
                        }
                        if spent_alloc(m, body.len() + 3) {
                            return out;
                        }
                        word.push_str("${");
                        word.push_str(&body);
                        word.push('}');
                        cur.ran |= !is_name(&body);
                        i = (j + 1).min(chars.len());
                        for s in find_substitutions(&body, m) {
                            cur.subs.push(s);
                        }
                    } else {
                        word.push('$');
                        cur.note_dollar(&chars, i);
                        i += 1;
                    }
                }
                '`' => {
                    let (body, end, ok) = scan_backtick(&chars, i + 1, m);
                    if !ok {
                        reason(&mut out, "unterminated substitution", m);
                    }
                    if spent_alloc(m, body.len() + 2) {
                        return out;
                    }
                    word.push('`');
                    word.push_str(&body);
                    word.push('`');
                    cur.plain |= body.contains('`');
                    cur.subs.push(body);
                    expansion = true;
                    i = end;
                }
                '<' | '>' => {
                    // process substitution `<(…)` / `>(…)`
                    let (body, end, ok) = scan_paren(&chars, i + 2, m);
                    if !ok {
                        reason(&mut out, "unterminated substitution", m);
                    }
                    if spent_alloc(m, body.len() + 3) {
                        return out;
                    }
                    word.push(c);
                    word.push('(');
                    word.push_str(&body);
                    word.push(')');
                    cur.subs.push(body);
                    cur.proc_sub = true;
                    expansion = true;
                    i = end;
                }
                '*' | '?' | '[' => {
                    unq_glob = true;
                    word.push(c);
                    i += 1;
                }
                '{' => {
                    // brace expansion needs a `,` or `..` at depth 1
                    // (§8: `dev` rescans up to 256 chars from each `{`;
                    // charged as it is, see the handoff)
                    let mut j = i + 1;
                    let mut d = 1;
                    let mut has = false;
                    while j < chars.len() && d > 0 {
                        if spent(m, 1) {
                            return out;
                        }
                        if j - i > 256 {
                            // too far to tell: count it as expanding (asks)
                            has = true;
                            d = 0;
                            break;
                        }
                        match chars[j] {
                            '{' => d += 1,
                            '}' => d -= 1,
                            ',' if d == 1 => has = true,
                            '.' if d == 1 && chars.get(j + 1) == Some(&'.') => has = true,
                            ' ' | '\t' | '\n' | ';' | '&' | '|' => break,
                            _ => {}
                        }
                        j += 1;
                    }
                    if d == 0 && has {
                        brace = true;
                    }
                    word.push(c);
                    i += 1;
                    tilde_open = false;
                    saw_brace = true;
                }
                '~' if word.is_empty() && quoted_prefix_empty => {
                    // `~` and `~/x` are the user's home; `~name` is someone else's.
                    match chars.get(i + 1) {
                        None | Some('/') | Some(' ') | Some('\t') | Some('\n') | Some(';')
                        | Some('&') | Some('|') | Some(')') => {}
                        Some(_) => reason(&mut out, "tilde expansion", m),
                    }
                    word.push('~');
                    tilde_open = true;
                    tilde_home = true;
                    i += 1;
                }
                '=' if assign_name_end.is_none() && is_name(&word) && quoted_prefix_empty => {
                    assign_name_end = Some(word.len());
                    word.push('=');
                    i += 1;
                }
                ch => {
                    word.push(ch);
                    i += 1;
                    if ch == '/' {
                        tilde_open = false;
                    }
                    if ch != '=' {
                        // keep `quoted_prefix_empty` semantics: only quotes clear it
                    }
                }
            }
        }
        if i == start_i {
            // A lone character the loop didn't consume (shouldn't happen).
            i += 1;
            continue;
        }
        // `dev`'s own reading of a `~` the shell doesn't expand (round 19,
        // Neon round 18, findings 1, 3–5): the cooked text stays `~…`, as
        // quote removal leaves it (so it still matches P2's facts by text,
        // and an inner shell reading it again expands it), and the word
        // takes a mark its unit's path checks read, on a call not read
        // in full (D-212, D-213): literal as well as home, for a quoted or
        // escaped tilde prefix (`~''/x`), and for a `~` after quoting or
        // quoted itself (`''~/x`, `\~/x`; finding 4). It only adds a
        // reading (round 21). Not for a here-string, whose text is a body.
        let lit = if matches!(pending, Some(Pending::HereString)) {
            None
        } else if (tilde_home && tilde_quoted)
            || (!tilde_home && word.starts_with('~'))
            || (saw_brace && has_quote && !spent(m, word.len()) && word.contains('~'))
        {
            // (round 20: a brace word whose branches may start with a
            // literal `~`; only such a branch reads the mark, `words_of`.
            // An unquoted `{` makes a line Unread in P1, so this is never
            // on a line P1 read in full)
            Some(TildeLit::Both)
        } else {
            None
        };
        if spent(m, word.len()) {
            return out;
        }
        if word.starts_with('-') && !word.starts_with("--") && word.chars().count() > 64 {
            reason(&mut out, "flag cluster too long", m);
        }
        if unq_glob {
            reason(&mut out, "glob", m);
        }
        if brace {
            reason(&mut out, "brace expansion", m);
        }
        if expansion {
            reason(&mut out, "expansion", m);
        }
        // `2>file` / `3<file`: a number glued to a redirect is its fd, when
        // written unquoted (M1-52 round 17, finding 4: `'2'<in` is a word
        // and a redirect, as POSIX, P1 and P1's tolerant lexer read it)
        if let Some(op_c) = chars.get(i)
            && (*op_c == '<' || *op_c == '>')
            && chars.get(i + 1) != Some(&'(')
            && !word.is_empty()
            && quoted_prefix_empty
            && word.chars().all(|c| c.is_ascii_digit())
            && pending.is_none()
        {
            let fd: u32 = word.parse().unwrap_or(1);
            let fd_default = fd;
            let mut dummy = None;
            let before = heredocs.len();
            let new_i = lex_redirect(
                &chars,
                i,
                fd_default,
                &mut dummy,
                &mut heredocs,
                &mut out,
                m,
            );
            if heredocs.len() > before {
                if spent_alloc(m, std::mem::size_of::<usize>()) {
                    return out;
                }
                heredoc_owners.push(raw_units.len());
            }
            pending = dummy;
            i = new_i;
            continue;
        }
        if spent_alloc(
            m,
            std::mem::size_of::<Redirect>().max(std::mem::size_of::<(String, String)>()),
        ) {
            return out;
        }
        match pending.take() {
            Some(Pending::Redirect(fd, op)) => {
                let op = fix_dup(op, &word);
                if let Some(lit) = lit {
                    // the mark's slot, charged before it grows (§8)
                    if grow(&mut cur.tilde, m) {
                        return out;
                    }
                    cur.tilde
                        .push((TildeAt::Redirect(cur.redirects.len()), lit));
                }
                cur.redirects.push(Redirect {
                    fd,
                    op,
                    target: word,
                });
            }
            Some(Pending::HereString) => {
                reason(&mut out, "here-string", m);
                bodies.push((raw_units.len(), word));
            }
            None => {
                // the unit's first word that is not part of a redirect
                // (`Unit::origin`, M1-52 round 17)
                if cur.start.is_none() {
                    cur.start = Some(start_i);
                }
                // `{ …; }` groups, for a pipe into one
                // command position: nothing yet, or only words that start
                // a body (`then {`, `do if …`, `else (…)`) — round 5
                // blocker 3
                let command_position = cur.assignments.is_empty() && opens_body(&cur.argv, m);
                if command_position && quoted_prefix_empty {
                    if spent(m, cur.argv.len()) {
                        return out;
                    }
                    let kind = match word.as_str() {
                        "{" if std::mem::take(&mut fn_def)
                            || cur.argv.iter().any(|w| w == "function") =>
                        {
                            Some(Compound::Func)
                        }
                        "{" if cur.argv.iter().any(|w| w == "coproc") => Some(Compound::Cond),
                        "{" => Some(Compound::Brace),
                        "if" | "case" => Some(Compound::Cond),
                        "while" | "until" | "for" | "select" => Some(Compound::Loop),
                        _ => None,
                    };
                    if let Some(kind) = kind {
                        let kind = if std::mem::take(&mut fn_def) {
                            Compound::Func
                        } else {
                            kind
                        };
                        if spent_alloc(m, std::mem::size_of::<(Compound, Option<u32>, u32)>()) {
                            return out;
                        }
                        groups.push((
                            kind,
                            cur.piped.then_some(cur.pipe),
                            GROUP_IDS.fetch_add(1, Ordering::Relaxed),
                        ));
                    } else if matches!(word.as_str(), "}" | "fi" | "done" | "esac") {
                        if groups.last().is_some_and(|g| g.0 != Compound::Paren) {
                            groups.pop();
                        } else {
                            reason(&mut out, "unbalanced compound", m);
                        }
                    } else {
                        fn_def = false;
                    }
                }
                after_paren = false;
                if cur.argv.is_empty() && assign_name_end.is_some() {
                    let n = assign_name_end.unwrap_or(0);
                    if spent_alloc(m, word.len()) {
                        return out;
                    }
                    // `n` is the byte length of the name, which is ASCII
                    // (`is_name`), so both slices are at char boundaries.
                    cur.assignments
                        .push((word[..n].to_string(), word[n + 1..].to_string()));
                } else {
                    if let Some(lit) = lit {
                        // the mark's slot, charged before it grows (§8)
                        if grow(&mut cur.tilde, m) {
                            return out;
                        }
                        cur.tilde.push((TildeAt::Argv(cur.argv.len()), lit));
                    }
                    cur.argv.push(word);
                }
            }
        }
    }
    flush!();
    if !groups.is_empty() {
        reason(&mut out, "unbalanced compound", m);
    }
    if pending.is_some() {
        reason(&mut out, "redirect without target", m);
    }
    if !heredocs.is_empty() {
        // here-doc body never started (no newline after the operator)
    }

    // Reserved words and wrappers; payloads become extra units.
    let mut raw_pos: Vec<usize> = vec![];
    for b in raw_units {
        if spent(m, 1) || spent_alloc(m, std::mem::size_of::<usize>()) {
            return out;
        }
        let first = raw_pos.is_empty() && !derived;
        raw_pos.push(out.units.len());
        if out.units.len() > MAX_UNITS {
            out.overflow = true;
            return out;
        }
        cache.folders = first
            && cache.env != EnvRead::AsBefore
            && b.assignments.is_empty()
            && b.compound.is_empty()
            && folders_are_known(line, &b.argv, m);
        let Builder {
            assignments,
            argv,
            redirects,
            subs,
            proc_sub,
            plain,
            ran,
            piped,
            grouped,
            pipe,
            join,
            background,
            compound,
            close_join,
            mut start,
            mut tilde,
        } = b;
        // the words `env -S` splits take the place of its text (issue 109):
        // what the exact model and the marks say is about other words
        let left_out = &mut out.unbounded_unknown_words;
        let runs = match plain {
            _ if derived || proc_sub => Runs::Unclear,
            false => Runs::All,
            true if subs.is_empty() && !ran => Runs::None,
            true => Runs::Unclear,
        };
        let (argv, moved) = match read_env_argv(&argv, runs, depth, cache, piped, left_out, m) {
            Some(read) => {
                (start, tilde) = (None, vec![]);
                read
            }
            None => (argv, false),
        };
        // this text's own place for the unit; the caller nests it in the
        // origin of the shell unit whose `-c` script the text is
        let origin = start.and_then(|s| UnitOrigin::ROOT.nest(byte_of(s), line.len()));
        let seg = Segment {
            assignments,
            argv,
            redirects,
            piped,
        };
        let (eff, unknown_option) = unwrap_checked_at(&seg.argv, depth, cache, m);
        if unknown_option {
            reason(&mut out, "unknown wrapper option", m);
        }
        // the other ways its wrappers can be read (round 7 item 6): each is
        // checked as a command of its own
        let mut other_readings: Vec<Vec<String>> = if unknown_option {
            let mut readings = Vec::new();
            for e in unwrap_readings_bounded(
                &seg.argv,
                depth,
                cache,
                piped,
                &mut out.unbounded_unknown_words,
                m,
            )
            .into_iter()
            .skip(1)
            {
                if !e.is_empty() && !contains_vec(&readings, &e, m) {
                    readings.push(e);
                }
            }
            readings
        } else {
            vec![]
        };
        // a command word built by a substitution that names a program
        // plainly (`$(which sudo) id`, `$(which env) rm -rf ~`) is also read
        // as that program, behind its wrappers (round 7, beside item 5)
        if let Some(f) = eff.first()
            && has_command_substitution(f, m)
            && let Some(name) = substituted_program_at(f, depth, cache, m)
        {
            let mut e = own_vec(&eff, m);
            if !e.is_empty() {
                e[0] = name;
                // (what is left out here is noted too: issue 48, review
                // round 2)
                let left_out = &mut out.unbounded_unknown_words;
                for r in unwrap_readings_bounded(&e, depth, cache, piped, left_out, m) {
                    if !r.is_empty()
                        && !spent(m, strings_bytes(&r))
                        && r != eff
                        && !contains_vec(&other_readings, &r, m)
                    {
                        other_readings.push(r);
                    }
                }
            }
        }
        if let Some(first) = seg.argv.first()
            && RESERVED.contains(&first.as_str())
        {
            reason(&mut out, "compound command", m);
        }
        let mut extra: Vec<Lexed> = vec![];
        for body in &subs {
            let l = lex_depth_fresh(body, depth + 1, cache, m);
            out.overflow |= l.overflow;
            extend_unbounded(
                &mut out.unbounded_unknown_words,
                &l.unbounded_unknown_words,
                m,
            );
            extra.push(l);
        }
        let mut payload_units: Vec<Unit> = vec![];
        // `eval` and `source` run their text in this shell
        // (also when a substitution names them: `$(which eval)`, `$(which
        // env) eval`: round 8 blocker 1)
        // Every reading of the wrappers counts (M1-18, K1): `command -Z X
        // eval …` runs `eval` in the reading where `-Z` takes `X`.
        let mut effs: Vec<Vec<String>> = vec![own_vec(&eff, m)];
        for r in &other_readings {
            effs.push(own_vec(r, m));
        }
        let here: Vec<bool> = effs.iter().map(|e| runs_here(e, depth, cache, m)).collect();
        let same_shell_owner = here.iter().any(|h| *h);
        // in a pipeline, a group or the background it may run in a child;
        // when only some readings run the text here, the shell after it may
        // be where it was or where the text ended
        let owner_maybe_child =
            pipe != 0 || grouped || background || piped || !here.iter().all(|h| *h);
        let targets: Vec<String> = seg.redirects.iter().map(|r| own(&r.target, m)).collect();
        let payloads = code_texts_bounded(
            &seg.argv,
            &effs,
            &targets,
            depth,
            cache,
            piped,
            &mut out.unbounded_unknown_words,
            m,
        );
        // M1-52 round 17: only a shell's own `-c` script nests its units'
        // origins in this unit's; the units of any other payload (`eval`,
        // `env -S`, a substitution's output, `<(…)`, another reading) have
        // none. Round 18 (Neon round 17, finding 3): the script is the one
        // `-c` operand of the primary reading (`shell_c_codes(&eff)`, which
        // charges its scan), never any word of `eff` (`<(echo 'rm -rf ~;
        // /sh')` spelling the command word); each comparison is charged.
        let script: Option<String> =
            if origin.is_some() && eff.first().is_some_and(|f| is_shell(f, m)) {
                let mut codes = shell_c_codes(&eff, m);
                if codes.len() == 1 { codes.pop() } else { None }
            } else {
                None
            };
        for p in &payloads {
            let l = lex_depth_fresh(p, depth + 1, cache, m);
            out.overflow |= l.overflow;
            extend_unbounded(
                &mut out.unbounded_unknown_words,
                &l.unbounded_unknown_words,
                m,
            );
            let is_script = script
                .as_ref()
                .is_some_and(|s| !spent(m, s.len().min(p.len()) + 1) && s == p);
            let base = if is_script { origin } else { None };
            let ctx = l.ctx;
            payload_units.extend(l.units.into_iter().map(|mut u| {
                if u.ctx == ctx {
                    u.same_shell = same_shell_owner;
                    u.shell_union = same_shell_owner && owner_maybe_child;
                }
                u.origin = base.zip(u.origin).and_then(|(b, o)| b.join(o));
                u
            }));
            // reasons of a payload don't matter: the call is `sh -c …`, which
            // rules never match as a prefix of `sh`, and the hard-deny list
            // reads the units.
        }
        let exec_roots = None;
        let unit = Unit {
            seg,
            eff: own_vec(&eff, m),
            subs,
            proc_sub,
            grouped,
            exec_roots,
            derived,
            pipe,
            join,
            ctx: out.ctx,
            level: depth,
            same_shell: false,
            background,
            compound,
            close_join,
            shell_union: false,
            alt: other_readings.iter().map(|r| own_vec(r, m)).collect(),
            origin,
            tilde,
            moved,
        };
        let mut readings: Vec<Unit> = vec![];
        for e in other_readings {
            if spent(m, 1) || spent_alloc(m, unit_bytes(&unit)) {
                return out;
            }
            readings.push(Unit {
                eff: e,
                subs: vec![],
                grouped: true,
                derived: true,
                pipe: 0,
                join: Join::Seq,
                ctx: CTX_IDS.fetch_add(1, Ordering::Relaxed),
                level: depth + 1,
                compound: vec![],
                close_join: None,
                alt: vec![],
                origin: None,
                moved: false,
                ..unit.clone()
            });
        }
        if spent_alloc(m, std::mem::size_of::<Unit>()) {
            return out;
        }
        // the `-exec` words' tilde marks (round 19), by index in `eff`
        let find = eff.first().is_some_and(|s| base(s, m) == "find");
        let marks = if find {
            unit.eff_marks(&eff, m)
        } else {
            vec![]
        };
        out.units.push(unit);
        if find {
            find_exec_units(&eff, &marks, &mut out, depth + 1, cache, m);
        }
        for u in readings {
            if spent_alloc(m, std::mem::size_of::<Unit>()) {
                return out;
            }
            if u.eff.first().is_some_and(|s| base(s, m) == "find") {
                let e = own_vec(&u.eff, m);
                let marks = u.eff_marks(&e, m);
                out.units.push(u);
                find_exec_units(&e, &marks, &mut out, depth + 1, cache, m);
            } else {
                out.units.push(u);
            }
        }
        for l in extra {
            for mut u in l.units {
                if spent(m, 1) || spent_alloc(m, std::mem::size_of::<Unit>()) {
                    return out;
                }
                u.grouped = true;
                u.derived = true;
                u.origin = None;
                out.units.push(u);
            }
        }
        for mut u in payload_units {
            if spent(m, 1) || spent_alloc(m, std::mem::size_of::<Unit>()) {
                return out;
            }
            u.derived = true;
            out.units.push(u);
        }
    }
    if m.is_exhausted() {
        return out;
    }
    // Text fed to a shell on stdin (here-docs, here-strings, `echo … | sh`) is
    // a command line too. Any shell, `eval` or `source` marks it; each text is
    // lexed once.
    // Every reading of a command's wrappers counts (M1-18, K1).
    let is_stdin_code = |u: &Unit, cache: &mut LexCache, m: &mut ComputeBudget| {
        u.readings().any(|e| stdin_code_eff(e, depth, cache, m))
            || runs_here_any(u, depth, cache, m)
    };
    // A pipe into a command named at run time (`| $PAGER`) is read only when
    // it asks for a script on stdin (`-s`, `-`).
    let is_pipe_code = |u: &Unit, cache: &mut LexCache, m: &mut ComputeBudget| {
        u.readings().any(|e| pipe_code_eff(e, depth, cache, m))
    };
    if out.units.len() > MAX_UNITS {
        out.overflow = true;
        return out;
    }
    // (text, where its owner is when the text runs in this shell)
    let mut texts: Vec<(String, Option<usize>, bool)> = vec![];
    // A body is shell-fed (lexed for the hard-deny list) unless it is clearly
    // text: its owner is a simple command that isn't a shell, `eval`,
    // `source` or an interpreter, and whose output isn't piped or
    // process-substituted. Groups, loops, subshells and anything piped count.
    let reads_code = |u: &Unit, cache: &mut LexCache, m: &mut ComputeBudget| {
        is_stdin_code(u, cache, m)
            || u.readings().any(|e| {
                e.first().is_some_and(|f| {
                    let b = base(f, m);
                    b.starts_with("python")
                        || matches!(
                            &*b,
                            "perl" | "ruby" | "node" | "deno" | "bun" | "php" | "lua"
                        )
                })
            })
    };
    if spent(m, bodies.len())
        || spent_alloc(
            m,
            bodies
                .iter()
                .map(|(_, t)| t.len() + std::mem::size_of::<String>())
                .sum::<usize>(),
        )
    {
        return out;
    }
    out.stdin_texts = bodies.iter().map(|(_, t)| t.clone()).collect();
    let is_crontab =
        |u: &Unit, m: &mut ComputeBudget| u.eff.first().is_some_and(|f| base(f, m) == "crontab");
    for (owner, text) in &bodies {
        if spent(m, 1) {
            return out;
        }
        let owner_unit = raw_pos.get(*owner).and_then(|p| out.units.get(*p));
        if owner_unit.is_some_and(|u| is_crontab(u, m)) {
            let jobs = crontab_commands(text, m);
            texts.push((jobs, None, false));
        }
        let same_shell = raw_pos.get(*owner).copied().filter(|p| {
            out.units
                .get(*p)
                .is_some_and(|u| runs_here_any(u, depth, cache, m))
        });
        // in a child, or only in some readings of its wrappers: both
        let union = same_shell.and_then(|p| out.units.get(p)).is_some_and(|u| {
            u.pipe != 0
                || u.grouped
                || u.background
                || u.seg.piped
                || !u.readings().all(|e| runs_here(e, depth, cache, m))
        });
        let clearly_text = raw_pos
            .get(*owner)
            .and_then(|p| out.units.get(*p))
            .is_some_and(|u| {
                !u.seg.argv.first().is_some_and(|w| {
                    (RESERVED.contains(&w.as_str()) && w != "!") || w == "}" || w == ")"
                }) && !reads_code(u, cache, m)
                    // `ssh host $(echo bash) <<EOF`: for a command that runs
                    // another one, a word built by a substitution may name
                    // the program that reads the body
                    && !(u
                        .eff
                        .first()
                        .is_some_and(|f| COMMAND_RUNNERS.contains(&&*base(f, m)))
                        && u.seg.argv.iter().any(|w| has_command_substitution(w, m)))
                    && u.pipe == 0
                    && !u.proc_sub
                    && !u.grouped
            });
        if !clearly_text {
            texts.push((own(text, m), same_shell, union));
        }
    }
    let mut seen_pipes: Vec<u32> = vec![];
    for k in 0..out.units.len() {
        if spent(m, 1 + seen_pipes.len()) {
            return out;
        }
        let pipe = out.units[k].pipe;
        if pipe == 0 || !out.units[k].seg.piped || seen_pipes.contains(&pipe) {
            continue;
        }
        if !is_pipe_code(&out.units[k], cache, m) {
            continue;
        }
        seen_pipes.push(pipe);
        let mut piped: Vec<String> = vec![];
        for prev in out.units.iter().filter(|p| p.pipe == pipe) {
            echo_printf_texts(&prev.eff, &mut piped, m);
        }
        if is_crontab(&out.units[k], m) {
            let jobs: Vec<String> = piped.iter().map(|t| crontab_commands(t, m)).collect();
            piped.extend(jobs);
        }
        // a pipeline's commands run in children, except (zsh) its last
        // one: `… | source /dev/stdin` may run in this shell
        let same_shell = runs_here_any(&out.units[k], depth, cache, m).then_some(k);
        // ... in a child for other shells: both (round 6 item 7)
        texts.extend(piped.into_iter().map(|t| (t, same_shell, true)));
    }
    texts.extend(tails.into_iter().map(|t| (t, None, false)));
    let mut extra_units: Vec<Unit> = vec![];
    // a text run in this shell goes right after its owner (and the owner's
    // own payloads), so the directory walk sees its `cd`s in order
    let mut placed: Vec<(usize, Vec<Unit>)> = vec![];
    for (t, owner, union) in &texts {
        let l = lex_depth_fresh(t, depth + 1, cache, m);
        out.overflow |= l.overflow;
        extend_unbounded(
            &mut out.unbounded_unknown_words,
            &l.unbounded_unknown_words,
            m,
        );
        let mut units = vec![];
        for mut u in l.units {
            if spent(m, 1) || spent_alloc(m, std::mem::size_of::<Unit>()) {
                return out;
            }
            u.derived = true;
            u.origin = None;
            if u.ctx == l.ctx {
                u.same_shell = owner.is_some();
                u.shell_union = owner.is_some() && *union;
            }
            units.push(u);
        }
        let added = extra_units.len() + placed.iter().map(|p| p.1.len()).sum::<usize>();
        if out.units.len() + added + units.len() > MAX_UNITS {
            out.overflow = true;
            return out;
        }
        match owner {
            Some(k) => {
                if spent(m, out.units.len()) {
                    return out;
                }
                let at = out.units[k + 1..]
                    .iter()
                    .position(|n| n.ctx == out.ctx)
                    .map_or(out.units.len(), |p| k + 1 + p);
                placed.push((at, units));
            }
            None => extra_units.extend(units),
        }
    }
    let total = extra_units.len() + placed.iter().map(|p| p.1.len()).sum::<usize>();
    // the splices below move the tail of `units` once per text (§8: charged
    // as it is, see the handoff)
    if spent(
        m,
        total.saturating_add(placed.len().saturating_mul(out.units.len())),
    ) || spent_alloc(m, total.saturating_mul(std::mem::size_of::<Unit>()))
    {
        return out;
    }
    out.units.extend(extra_units);
    placed.sort_by_key(|p| std::cmp::Reverse(p.0));
    for (at, units) in placed {
        out.units.splice(at..at, units);
    }
    if spent(m, out.reasons.len().saturating_mul(8)) {
        return out;
    }
    out.reasons.sort();
    out.reasons.dedup();
    out
}

/// Appends `more` to `out`, charged by size (§8).
fn extend_unbounded(
    out: &mut Vec<UnboundedUnknown>,
    more: &[UnboundedUnknown],
    m: &mut ComputeBudget,
) {
    for u in more {
        if spent_alloc(
            m,
            strings_bytes(&u.words) + std::mem::size_of::<UnboundedUnknown>(),
        ) {
            return;
        }
        out.push(u.clone());
    }
}

/// Whether the words read so far leave the next word in command position,
/// where a reserved word opens or closes a compound command: nothing yet, or
/// only words that can precede a command (`then`, `do`, `else`, `elif`,
/// `!`, `{`, `if`, `while`, `until`, `time [-p]`, `coproc [NAME]`,
/// `function NAME`) — round 6 item 4.
fn opens_body(argv: &[String], m: &mut ComputeBudget) -> bool {
    let mut k = 0;
    while k < argv.len() {
        if spent(m, 1) {
            return false;
        }
        match argv[k].as_str() {
            "then" | "do" | "else" | "elif" | "!" | "{" | "if" | "while" | "until" => k += 1,
            "time" => {
                k += 1;
                if argv.get(k).is_some_and(|w| w == "-p") {
                    k += 1;
                }
            }
            "function" => {
                // `function NAME` (its body comes next)
                if k + 1 >= argv.len() {
                    return false;
                }
                k += 2;
            }
            "coproc" => {
                k += 1;
                // `coproc NAME {`
                if k < argv.len() && is_name(&argv[k]) && argv.get(k + 1).is_none_or(|w| w == "{") {
                    k += 1;
                }
            }
            _ => return false,
        }
    }
    true
}

/// Words that start compound commands; a segment starting with one can't be
/// matched by a rule.
pub(super) const RESERVED: &[&str] = &[
    "if", "then", "else", "elif", "fi", "for", "while", "until", "do", "done", "case", "esac",
    "function", "select", "{", "}", "!", "[[", "coproc",
];

/// Whether the command being read is only what follows a `( … )` group
/// (nothing, or its redirections): a join here is the group's.
fn group_tail(cur: &Builder, after_paren: bool) -> bool {
    cur.is_empty() || (after_paren && cur.argv.is_empty() && cur.assignments.is_empty())
}

fn fix_dup(op: RedirectOp, word: &str) -> RedirectOp {
    // `>&file` writes both stdout and stderr to the file; `<&file` is an error.
    if op == RedirectOp::Dup && !(word == "-" || word.chars().all(|c| c.is_ascii_digit())) {
        return RedirectOp::Write;
    }
    op
}

/// Lexes a redirection operator at `i`; returns the new index.
fn lex_redirect(
    chars: &[char],
    mut i: usize,
    fd_default: u32,
    pending: &mut Option<Pending>,
    heredocs: &mut Vec<(String, bool, bool)>,
    out: &mut Lexed,
    m: &mut ComputeBudget,
) -> usize {
    let c = chars[i];
    let n1 = chars.get(i + 1).copied();
    let n2 = chars.get(i + 2).copied();
    if c == '<' && n1 == Some('<') && n2 == Some('<') {
        i += 3;
        *pending = Some(Pending::HereString);
        return i;
    }
    if c == '<' && n1 == Some('<') {
        i += 2;
        let strip = chars.get(i) == Some(&'-');
        if strip {
            i += 1;
        }
        while matches!(chars.get(i), Some(' ' | '\t')) {
            if spent(m, 1) {
                return chars.len();
            }
            i += 1;
        }
        let mut delim = String::new();
        let mut quoted = false;
        while i < chars.len()
            && !matches!(
                chars[i],
                ' ' | '\t' | '\n' | ';' | '&' | '|' | '(' | ')' | '<' | '>'
            )
        {
            if spent(m, 1) || spent_alloc(m, 4) {
                return chars.len();
            }
            match chars[i] {
                '\'' | '"' | '\\' => quoted = true,
                ch => delim.push(ch),
            }
            i += 1;
        }
        reason(out, "here-doc", m);
        if spent_alloc(m, std::mem::size_of::<(String, bool, bool)>()) {
            return chars.len();
        }
        heredocs.push((delim, strip, quoted));
        return i;
    }
    let (op, n) = match (c, n1) {
        ('>', Some('>')) => (RedirectOp::Append, 2),
        ('>', Some('&')) => (RedirectOp::Dup, 2),
        ('>', Some('|')) => (RedirectOp::Write, 2),
        ('>', _) => (RedirectOp::Write, 1),
        ('<', Some('>')) => (RedirectOp::ReadWrite, 2),
        ('<', Some('&')) => (RedirectOp::Dup, 2),
        _ => (RedirectOp::Read, 1),
    };
    i += n;
    while matches!(chars.get(i), Some(' ' | '\t')) {
        if spent(m, 1) {
            return chars.len();
        }
        i += 1;
    }
    *pending = Some(Pending::Redirect(fd_default, op));
    i
}

/// The command name of a word: its last path component, folded as CR-19
/// folds a command word (§4, §10 row 3, D-118: `SUDO`, `/usr/bin/Sudo`).
/// `dev` compared the name as written; every name comparison of the restored
/// code goes through here, so this is the one place the fold applies.
pub(super) fn base<'a>(s: &'a str, m: &mut ComputeBudget) -> Cow<'a, str> {
    if spent(m, s.len()) {
        return Cow::Borrowed("");
    }
    let b = s.rsplit('/').next().unwrap_or(s);
    if b.bytes().all(|c| c.is_ascii() && !c.is_ascii_uppercase()) {
        return Cow::Borrowed(b);
    }
    match fold_listed_component(b.as_bytes(), FoldRules::REV4, m) {
        Ok(v) => Cow::Owned(String::from_utf8_lossy(&v).into_owned()),
        Err(_) => Cow::Borrowed(""),
    }
}

/// The options a wrapper takes (round 6 item 5): short letters that are
/// flags, that take a value (the rest of the word, or the next word), or
/// that take an optional value only when attached (`xargs -i{}`); long
/// options that are flags or take a value (`--opt v`, `--opt=v`); and
/// whether a bare number is an option (`nice -10`).
struct Opts {
    flags: &'static str,
    vals: &'static str,
    /// Short options whose value is optional (`xargs -i[R]`): only an
    /// attached value is theirs.
    opt_vals: &'static str,
    /// Short options whose value is optional in one implementation and
    /// needed in another (util-linux `script -t[file]`, BSD `script -t
    /// time`): a separate word is read both ways (round 7 item 6).
    either_vals: &'static str,
    long_flags: &'static [&'static str],
    long_vals: &'static [&'static str],
    /// Long options whose value is optional (`xargs --replace[=R]`): only a
    /// value after `=` is theirs.
    long_opt_vals: &'static [&'static str],
    /// Long spellings of `either_vals` (`script --timing[=file]`): a
    /// separate word is read both ways.
    long_either_vals: &'static [&'static str],
    numeric: bool,
}

const NO_OPTS: Opts = Opts {
    flags: "",
    vals: "",
    opt_vals: "",
    either_vals: "",
    long_flags: &["--help", "--version"],
    long_vals: &[],
    long_opt_vals: &[],
    long_either_vals: &[],
    numeric: false,
};

/// The option table of a wrapper `unwrap` strips, by name.
fn wrapper_opts(name: &str) -> Option<Opts> {
    let o = |flags, vals, long_flags, long_vals| Opts {
        flags,
        vals,
        opt_vals: "",
        either_vals: "",
        long_flags,
        long_vals,
        long_opt_vals: &[],
        long_either_vals: &[],
        numeric: false,
    };
    Some(match name {
        "nohup" | "builtin" | "busybox" | "toybox" => NO_OPTS,
        // bash `time -p`; GNU `time -f FMT -o FILE -a -q -v`; BSD `-l -h`
        "time" => o(
            "apqvVlh",
            "fo",
            &[
                "--append",
                "--portability",
                "--quiet",
                "--verbose",
                "--help",
                "--version",
            ],
            &["--format", "--output"],
        ),
        "command" => o("pvV", "", &[], &[]),
        "setsid" => o(
            "cfwhV",
            "",
            &["--ctty", "--fork", "--wait", "--help", "--version"],
            &[],
        ),
        "unbuffer" => o("p", "", &[], &[]),
        "caffeinate" => o("dimsu", "tw", &[], &[]),
        "sandbox-exec" => o("", "fnpD", &[], &[]),
        "chroot" => o(
            "n",
            "Ggu",
            &["--skip-chdir", "--help", "--version"],
            &["--userspec", "--groups"],
        ),
        "exec" => o("cl", "a", &[], &[]),
        "nice" => Opts {
            numeric: true,
            ..o("", "n", &["--help", "--version"], &["--adjustment"])
        },
        "ionice" => o(
            "thV",
            "cnpPu",
            &["--ignore", "--help", "--version"],
            &["--class", "--classdata", "--pid", "--pgid", "--uid"],
        ),
        "stdbuf" => o(
            "",
            "ioe",
            &["--help", "--version"],
            &["--input", "--output", "--error"],
        ),
        "timeout" => o(
            "fpv",
            "sk",
            &[
                "--foreground",
                "--preserve-status",
                "--verbose",
                "--help",
                "--version",
            ],
            &["--signal", "--kill-after"],
        ),
        // GNU `-i[R]`, `-e[E]`, `-l[N]` (optional), BSD `-I R`, `-E E`, `-L
        // N`: a separate word is read both ways (round 8 blocker 5)
        "xargs" => Opts {
            either_vals: "iel",
            long_opt_vals: &["--replace", "--eof", "--max-lines"],
            ..o(
                "0oprtx",
                "nPILsdaEJRS",
                &[
                    "--null",
                    "--interactive",
                    "--no-run-if-empty",
                    "--verbose",
                    "--exit",
                    "--open-tty",
                    "--show-limits",
                    "--help",
                    "--version",
                ],
                &[
                    "--max-args",
                    "--max-procs",
                    "--max-chars",
                    "--delimiter",
                    "--arg-file",
                    "--process-slot-var",
                ],
            )
        },
        "chrt" => o(
            "abdefimorRvhV",
            "TPD",
            &[
                "--all-tasks",
                "--batch",
                "--deadline",
                "--fifo",
                "--idle",
                "--other",
                "--rr",
                "--reset-on-fork",
                "--ext",
                "--max",
                "--verbose",
                "--help",
                "--version",
            ],
            &["--sched-runtime", "--sched-period", "--sched-deadline"],
        ),
        "taskset" => o(
            "achV",
            "",
            &["--all-tasks", "--cpu-list", "--help", "--version"],
            &[],
        ),
        "flock" => o(
            "sexnuoFvhV",
            "wE",
            &[
                "--shared",
                "--exclusive",
                "--nonblock",
                "--nb",
                "--unlock",
                "--close",
                "--no-fork",
                "--verbose",
                "--help",
                "--version",
            ],
            &["--timeout", "--wait", "--conflict-exit-code"],
        ),
        // util-linux and BSD `script` (`c` is read by the caller):
        // util-linux `-t[file]`/`--timing[=file]`, BSD `-t time`
        "script" => Opts {
            either_vals: "t",
            long_either_vals: &["--timing"],
            ..o(
                "adeFfkpqrwhV",
                "EITOBmo",
                &[
                    "--append",
                    "--return",
                    "--flush",
                    "--force",
                    "--quiet",
                    "--help",
                    "--version",
                ],
                &[
                    "--log-io",
                    "--log-in",
                    "--log-out",
                    "--log-timing",
                    "--echo",
                    "--logging-format",
                    "--output-limit",
                ],
            )
        },
        _ => return None,
    })
}

/// One option word read with a table: how many words it uses (1 or 2), or
/// `None` when the table doesn't know it. `shell_c`: the letter whose value
/// is a shell string (`flock -c`, `script -c`), returned when met.
enum Opt {
    Words(usize),
    Shell(Option<String>),
    Unknown,
    /// A value that is optional in one implementation and needed in
    /// another, given as the next word: 1 or 2 words (round 7 item 6).
    Either,
    /// A long flag written with `=value` (`taskset --cpu-list=0-3`), or
    /// short flags with something after them that isn't a flag (`taskset
    /// -c0-3`): `getopt` rejects it, so what runs isn't known; read as the
    /// flag alone, and as the flag followed by the rest as its own word (the
    /// rest starts at this byte of the word).
    Split(usize),
}

fn read_opt(a: &[String], j: usize, o: &Opts, shell_c: bool, m: &mut ComputeBudget) -> Opt {
    let w = a[j].as_str();
    if spent(m, w.len()) {
        return Opt::Words(1);
    }
    if let Some(long) = w.strip_prefix("--") {
        let (name, has_val) = match long.split_once('=') {
            Some((n, _)) => (n, true),
            None => (long, false),
        };
        // GNU `getopt_long` takes any unambiguous prefix (`--sig`,
        // `--adj`, `--comm`: round 8 blocker 5)
        let name = long_name(&format!("--{name}"), o, shell_c, m);
        if shell_c && name == "--command" {
            return Opt::Shell(match w.split_once('=') {
                Some((_, v)) => Some(own(v, m)),
                None => a.get(j + 1).map(|v| own(v, m)),
            });
        }
        if o.long_vals.contains(&name.as_str()) {
            return Opt::Words(if has_val { 1 } else { 2 });
        }
        if o.long_opt_vals.contains(&name.as_str()) {
            return Opt::Words(1);
        }
        if o.long_either_vals.contains(&name.as_str()) {
            return if has_val { Opt::Words(1) } else { Opt::Either };
        }
        if o.long_flags.contains(&name.as_str()) {
            return match w.find('=') {
                Some(at) => Opt::Split(at),
                None => Opt::Words(1),
            };
        }
        return Opt::Unknown;
    }
    // `w` is an option (`is_option`), so it starts with the one-byte `-`.
    let Some(flags) = w.get(1..) else {
        return Opt::Unknown;
    };
    if spent_alloc(m, flags.len().saturating_mul(4)) {
        return Opt::Words(1);
    }
    let cs: Vec<char> = flags.chars().collect();
    if o.numeric && cs.iter().all(|c| c.is_ascii_digit()) {
        return Opt::Words(1);
    }
    for (k, c) in cs.iter().enumerate() {
        // §8: `dev` copies the rest of the cluster for every letter; charged
        // as it is (see the handoff)
        if spent(m, 1) {
            return Opt::Words(1);
        }
        let rest: String = collect_chars(&cs, k + 1, cs.len(), m);
        if shell_c && *c == 'c' {
            return Opt::Shell(if rest.is_empty() {
                a.get(j + 1).map(|v| own(v, m))
            } else {
                Some(rest)
            });
        }
        if o.vals.contains(*c) {
            return Opt::Words(if rest.is_empty() { 2 } else { 1 });
        }
        if o.either_vals.contains(*c) {
            return if rest.is_empty() {
                Opt::Either
            } else {
                Opt::Words(1)
            };
        }
        if o.opt_vals.contains(*c) {
            return Opt::Words(1);
        }
        if !o.flags.contains(*c) {
            return if k == 0 {
                Opt::Unknown
            } else {
                Opt::Split(1 + cs[..k].iter().map(|c| c.len_utf8()).sum::<usize>())
            };
        }
    }
    Opt::Words(1)
}

/// A long option's full name in a table, from the name as written or an
/// unambiguous prefix of one; as written otherwise.
fn long_name(written: &str, o: &Opts, shell_c: bool, m: &mut ComputeBudget) -> String {
    let all = o
        .long_flags
        .iter()
        .chain(o.long_vals)
        .chain(o.long_opt_vals)
        .chain(o.long_either_vals)
        .chain(shell_c.then_some(&"--command"));
    let mut found: Option<&str> = None;
    for n in all {
        if spent(m, written.len()) {
            return String::new();
        }
        if *n == written {
            return own(written, m);
        }
        if written.len() > 3 && n.starts_with(written) {
            if found.is_some_and(|f| f != *n) {
                return own(written, m);
            }
            found = Some(n);
        }
    }
    match found {
        Some(f) => own(f, m),
        None => own(written, m),
    }
}

fn is_option(w: &str) -> bool {
    w.starts_with('-') && w.len() > 1
}

/// Strips reserved words and transparent wrappers off the front of `argv`.
pub(super) fn unwrap(argv: &[String], m: &mut ComputeBudget) -> Vec<String> {
    unwrap_checked(argv, m).0
}

/// [`unwrap`], and whether a wrapper had an option its table doesn't know
/// (round 6 item 5) or one that can be read more than one way (round 7 item
/// 6): the command it runs is then not known for sure, and the line must
/// not be allowed by a rule (it is read as if the option were a flag, as
/// before).
pub(super) fn unwrap_checked(argv: &[String], m: &mut ComputeBudget) -> (Vec<String>, bool) {
    let mut cache = LexCache::default();
    unwrap_checked_at(argv, 0, &mut cache, m)
}

fn unwrap_checked_at(
    argv: &[String],
    depth: u8,
    cache: &mut LexCache,
    m: &mut ComputeBudget,
) -> (Vec<String>, bool) {
    let (eff, unknown, choices) = unwrap_reading(argv, 0, Some(depth), Some(cache), m);
    (eff, unknown || choices > 0)
}

/// Whether the command runs text in this shell (`eval`, `source`, `.`), in
/// any reading of its wrappers, also when a substitution names it.
fn runs_here(eff: &[String], depth: u8, cache: &mut LexCache, m: &mut ComputeBudget) -> bool {
    let here = |e: &[String], m: &mut ComputeBudget| {
        e.first()
            .is_some_and(|f| matches!(&*base(f, m), "eval" | "source" | "."))
    };
    here(eff, m)
        || (eff.iter().any(|w| has_command_substitution(w, m))
            && unwrap_readings(eff, depth, cache, m)
                .iter()
                .any(|e| here(e, m)))
}

/// [`runs_here`] for any reading of a unit's wrappers.
fn runs_here_any(u: &Unit, depth: u8, cache: &mut LexCache, m: &mut ComputeBudget) -> bool {
    u.readings().any(|e| runs_here(e, depth, cache, m))
}

/// Whether one reading of a command reads a script on stdin: a shell (or a
/// word that may name one), `eval`/`source`/`.`, or a stdin script reader.
fn stdin_code_eff(e: &[String], depth: u8, cache: &mut LexCache, m: &mut ComputeBudget) -> bool {
    e.first().is_some_and(|f| maybe_shell(f, m))
        || runs_here(e, depth, cache, m)
        || reads_stdin_as_script(e, m)
}

/// Whether one reading of a command runs what is piped into it as code.
fn pipe_code_eff(e: &[String], depth: u8, cache: &mut LexCache, m: &mut ComputeBudget) -> bool {
    e.first().is_some_and(|f| {
        is_shell(f, m)
            || matches!(&*base(f, m), "eval" | "source" | ".")
            // `| s$(echo h)`, `| $(echo sh)`: a word built by running
            // something may name a shell (a variable alone, `| $PAGER`,
            // is read only with `-s` or `-`)
            || (has_command_substitution(f, m)
                && substituted_program_at(f, depth, cache, m).is_none_or(|n| {
                    let mut e = own_vec(e, m);
                    if e.is_empty() {
                        return false;
                    }
                    e[0] = n;
                    // the wrappers in front of it too (round 7 item 5)
                    let (e, unknown) = unwrap_checked(&e, m);
                    unknown
                        || e.first().is_some_and(|f| {
                            maybe_shell(f, m) || matches!(&*base(f, m), "eval" | "source" | ".")
                        })
                        || reads_stdin_as_script(&e, m)
                }))
            || (maybe_shell(f, m) && e[1..].iter().any(|a| a == "-s" || a == "-"))
    }) || reads_stdin_as_script(e, m)
        || runs_here(e, depth, cache, m)
        // `| sh -c bash`, `| script -c bash f`, `| $(which script) -c
        // bash f` (round 8 blocker 3)
        || unwrap_readings(e, depth, cache, m).iter().any(|r| {
            is_shell(r.first().map_or("", |f| f.as_str()), m)
                && !shell_c_codes(r, m).is_empty()
                && super::deny::reads_stdin_as_code(r, cache.env, m)
        })
}

/// The text a command runs as code, from every reading of its wrappers
/// (`effs`) and every step of unwrapping them (M1-18, K1 and K4): a
/// shell's `-c` string, `eval`'s words, `env -S`/`env -C` (also when a
/// substitution names `env`: `$(which env) -C ..`), the output of a `$(…)`
/// run as code or as the command word, and a process substitution a shell
/// or `source` runs (`bash <(…)`, `bash < <(…)`).
#[allow(clippy::too_many_arguments)]
fn code_texts_bounded(
    argv: &[String],
    effs: &[Vec<String>],
    targets: &[String],
    depth: u8,
    cache: &mut LexCache,
    piped: bool,
    unbounded_words: &mut Vec<UnboundedUnknown>,
    m: &mut ComputeBudget,
) -> Vec<String> {
    let mut payloads: Vec<String> = vec![];
    let add = |v: Vec<String>, out: &mut Vec<String>, m: &mut ComputeBudget| {
        for p in v {
            if !contains_str(out, &p, m) {
                out.push(p);
            }
        }
    };
    for e in effs {
        let p = payloads_of(e, m);
        add(p, &mut payloads, m);
    }
    let p = env_payloads_bounded(argv, depth, cache, piped, unbounded_words, m);
    add(p, &mut payloads, m);
    let steps = unwrap_steps(argv, depth, cache, m);
    if steps.left_out {
        // (issue 48, review round 2; a spent budget asks anyway)
        let entry = UnboundedUnknown {
            words: own_vec(argv, m),
            piped,
        };
        let compared = unbounded_words.len().saturating_mul(strings_bytes(argv));
        if !spent(m, compared) && !unbounded_words.contains(&entry) && !grow(unbounded_words, m) {
            unbounded_words.push(entry);
        }
    }
    for step in steps.kept {
        if step.first().is_some_and(|f| base(f, m) == "env") {
            let p = env_payloads_bounded(&step, depth, cache, piped, unbounded_words, m);
            add(p, &mut payloads, m);
        }
    }
    // the output of a `$(…)` that is run as code: `sh -c "$(echo …)"`,
    // `eval $(…)`, `$(…)` as the command word
    let mut code_subs: Vec<String> = vec![];
    for p in &payloads {
        code_subs.extend(find_substitutions(p, m));
    }
    // the command word, also behind a wrapper (`env $(…)`, `nohup $(…)`:
    // round 5 blocker 7), in every reading
    for w0 in argv
        .first()
        .into_iter()
        .chain(effs.iter().filter_map(|e| e.first()))
    {
        if has_command_substitution(w0, m) {
            code_subs.extend(find_substitutions(w0, m));
        }
    }
    // `bash < <(echo …)`, `source <(…)`, `bash <(…)`: a process
    // substitution a shell runs (part 1's finding 9), in any reading
    if effs.iter().any(|e| {
        e.first()
            .is_some_and(|f| maybe_shell(f, m) || matches!(&*base(f, m), "source" | "."))
    }) {
        for w in argv.iter().skip(1).chain(targets) {
            if spent(m, w.len()) {
                break;
            }
            if let Some(b) = w.strip_prefix("<(").and_then(|r| r.strip_suffix(')')) {
                code_subs.push(own(b, m));
            }
        }
    }
    let mut seen: Vec<&String> = vec![];
    for s in &code_subs {
        if spent(m, seen.len().saturating_mul(s.len().max(1))) {
            break;
        }
        if seen.contains(&s) {
            continue;
        }
        seen.push(s);
        let t = output_texts(s, depth, cache, m);
        add(t, &mut payloads, m);
    }
    payloads
}

/// Where a shell's options end, read two ways (M1-18, K3): as before (every
/// option one word) and the way the shell reads them, where each `o` or `O`
/// in a cluster (`-o NAME`, `+O NAME`, `-eo pipefail`) and `--rcfile`,
/// `--init-file` and `--emulate` take the next word. For each reading:
/// whether `-c` (or `--command`) was given, and the index of the first
/// operand.
fn shell_operand_starts(eff: &[String], m: &mut ComputeBudget) -> Vec<(bool, usize)> {
    let mut out = vec![];
    for valued in [false, true] {
        let mut seen_c = false;
        let mut j = 1;
        while j < eff.len() {
            let a = eff[j].as_str();
            if spent(m, a.len()) {
                return out;
            }
            if a == "--" {
                j += 1;
                break;
            }
            if a == "--command" {
                seen_c = true;
                j += 1;
                continue;
            }
            if a.starts_with("--") {
                j += if valued && matches!(a, "--rcfile" | "--init-file" | "--emulate") {
                    2
                } else {
                    1
                };
                continue;
            }
            if (a.starts_with('-') || a.starts_with('+')) && a.len() > 1 {
                // the first byte is the one-byte `-` or `+`
                let letters = &a[1..];
                if a.starts_with('-') {
                    seen_c |= letters.contains('c');
                }
                j += 1;
                if valued {
                    j += letters.chars().filter(|c| matches!(c, 'o' | 'O')).count();
                }
                continue;
            }
            break;
        }
        if !out.contains(&(seen_c, j)) {
            out.push((seen_c, j));
        }
    }
    out
}

/// The code a shell is given with `-c` (`sh -c CODE`, `bash -ec CODE`,
/// `bash -o errexit -c CODE`), under every reading of its options.
pub(super) fn shell_c_codes(eff: &[String], m: &mut ComputeBudget) -> Vec<String> {
    let mut out = vec![];
    for (seen_c, j) in shell_operand_starts(eff, m) {
        if seen_c
            && let Some(code) = eff.get(j)
            && !contains_str(&out, code, m)
        {
            out.push(own(code, m));
        }
    }
    out
}

/// Every way the wrappers in front of `argv` can be read (round 7 item 6):
/// the first is [`unwrap_checked`]'s; the others differ in an option whose
/// value may or may not be the next word. At most 16.
///
/// A command word built by a substitution that names a program plainly is
/// read as that program, at every step (`$(which env) $(which sudo) id`:
/// round 8 blocker 4); `depth` bounds the substitutions read.
const MAX_UNKNOWN_STARTS: usize = 24;
const MAX_UNKNOWN_EMIT: usize = 32;
/// The intermediate commands [`unwrap_steps`] keeps.
pub(super) const MAX_STEPS: usize = 64;
/// The wrappers that may be read more than one way, or that hold an `env`
/// text or a substituted name, [`unwrap_reading_steps`] reads through. Any
/// number of plain ones (`nohup nice -n 5 …`) is read: they cost their own
/// length (issue 109, round 1; it was 12 of any kind, and the command behind
/// one more was not read).
const MAX_WRAPPERS: usize = 12;
/// The options read both ways, all together, that every reading is made of.
const MAX_CHOICES: u32 = 4;

fn unwrap_readings(
    argv: &[String],
    depth: u8,
    cache: &mut LexCache,
    m: &mut ComputeBudget,
) -> Vec<Vec<String>> {
    let mut unused = vec![];
    unwrap_readings_bounded(argv, depth, cache, false, &mut unused, m)
}

fn unwrap_readings_bounded(
    argv: &[String],
    depth: u8,
    cache: &mut LexCache,
    piped: bool,
    unbounded_words: &mut Vec<UnboundedUnknown>,
    m: &mut ComputeBudget,
) -> Vec<Vec<String>> {
    let mut invs: Vec<(Vec<String>, bool)> = vec![];
    let mut unbounded = false;
    let (first, _, mut choices) = unwrap_reading_steps(
        argv,
        0,
        Some(depth),
        None,
        Some(cache),
        Some(&mut invs),
        &mut unbounded,
        m,
    );
    let mut out = vec![first];
    let mut mask = 1u32;
    while mask < (1u32 << choices.min(MAX_CHOICES)) {
        if m.is_exhausted() {
            return out;
        }
        let (e, _, cur_choices) = unwrap_reading_steps(
            argv,
            mask,
            Some(depth),
            None,
            Some(cache),
            Some(&mut invs),
            &mut unbounded,
            m,
        );
        choices = choices.max(cur_choices);
        if !contains_vec(&out, &e, m) {
            out.push(e);
        }
        mask += 1;
    }
    if choices > MAX_CHOICES {
        let (e, _, _) = unwrap_reading_steps(
            argv,
            u32::MAX,
            Some(depth),
            None,
            Some(cache),
            Some(&mut invs),
            &mut unbounded,
            m,
        );
        if !contains_vec(&out, &e, m) {
            out.push(e);
        }
    }
    let mut any_pushed = false;
    for (inv, is_env) in invs {
        if m.is_exhausted() {
            return out;
        }
        let mut inv_unbounded = false;
        expand_unknown_env_cmd(
            &inv,
            is_env,
            depth,
            cache,
            Some(&mut out),
            None,
            &mut inv_unbounded,
            m,
        );
        if inv_unbounded {
            any_pushed = true;
            let entry = UnboundedUnknown { words: inv, piped };
            if !unbounded_words.contains(&entry) {
                unbounded_words.push(entry);
            }
        }
    }
    if unbounded && !any_pushed {
        let entry = UnboundedUnknown {
            words: own_vec(argv, m),
            piped,
        };
        if !unbounded_words.contains(&entry) {
            unbounded_words.push(entry);
        }
    }
    out
}

/// One option word read for one reading: how many words it uses, or the
/// shell string of `-c`. `mask` picks, bit by bit, the reading of each
/// option that can be read two ways (`choices` counts them).
#[allow(clippy::too_many_arguments)]
fn take_opt(
    a: &mut Vec<String>,
    j: usize,
    o: &Opts,
    shell_c: bool,
    mask: u32,
    choices: &mut u32,
    unknown: &mut bool,
    m: &mut ComputeBudget,
) -> Opt {
    let mut pick = || {
        let bit = *choices < 32 && (mask >> *choices) & 1 == 1;
        *choices += 1;
        bit
    };
    // A one-letter long prefix (`script --c`, `flock --c`): GNU
    // `getopt_long` takes it for `--command` when it is unique, and refuses
    // it when it isn't. Read both ways: as `--command`, and as an option the
    // table doesn't know (M1-18, K3).
    if shell_c
        && let Some(long) = a[j].strip_prefix("--")
        && let name = long.split_once('=').map_or(long, |(n, _)| n)
        && name.len() == 1
        && "command".starts_with(name)
    {
        *unknown = true;
        if pick() {
            return Opt::Shell(match long.split_once('=') {
                Some((_, v)) => Some(own(v, m)),
                None => a.get(j + 1).map(|v| own(v, m)),
            });
        }
    }
    match read_opt(a, j, o, shell_c, m) {
        // an option the table doesn't know may take the next word as its
        // value or not: both (round 8 blocker 5)
        Opt::Unknown => {
            *unknown = true;
            let separate = !a[j].contains('=') && j + 1 < a.len();
            Opt::Words(if separate && pick() { 2 } else { 1 })
        }
        Opt::Either => Opt::Words(if pick() { 2 } else { 1 }),
        Opt::Split(at) => {
            *unknown = true;
            if pick() {
                let w = own(&a[j], m);
                // `at` is a char boundary (`read_opt` sums `len_utf8` or
                // finds the one-byte `=`); `split_at_checked` keeps it safe
                if let Some((head, rest)) = w.split_at_checked(at) {
                    let rest = rest.strip_prefix('=').unwrap_or(rest);
                    if !spent(m, a.len()) && !spent_alloc(m, w.len()) {
                        a.splice(j..=j, [head.to_string(), rest.to_string()]);
                    }
                }
            }
            Opt::Words(1)
        }
        r => r,
    }
}

/// The commands [`unwrap_steps`] passes through, `MAX_STEPS` at most.
#[derive(Default)]
pub(super) struct Steps {
    pub(super) kept: Vec<Vec<String>>,
    /// An `env` step didn't fit (issue 48, review round 3), or the wrappers
    /// go on past `MAX_WRAPPERS` (issue 109). The other steps are not noted:
    /// only an `env` step is read any further.
    pub(super) left_out: bool,
}

impl Steps {
    /// Whether the caller keeps `step`: it is a new one, and there is room.
    pub(super) fn takes(&mut self, step: &[String], m: &mut ComputeBudget) -> bool {
        if self.kept.len() < MAX_STEPS {
            return !contains_vec(&self.kept, step, m);
        }
        if !self.left_out && step.first().is_some_and(|f| base(f, m) == "env") {
            self.left_out = !holds_words(&self.kept, step, m);
        }
        false
    }
}

/// Every intermediate argv of every reading of the wrappers in front of
/// `argv` (substituted command words resolved): `env -i $(which env) -C ..
/// cat x` passes through `env -C .. cat x` (M1-18, K1).
fn unwrap_steps(argv: &[String], depth: u8, cache: &mut LexCache, m: &mut ComputeBudget) -> Steps {
    let mut steps = Steps::default();
    let mut invs: Vec<(Vec<String>, bool)> = vec![];
    let mut unbounded = false;
    let mut choices = 0u32;
    let mut mask = 0u32;
    loop {
        if m.is_exhausted() {
            return steps;
        }
        let (_, _, cur_choices) = unwrap_reading_steps(
            argv,
            mask,
            Some(depth),
            Some(&mut steps),
            Some(cache),
            Some(&mut invs),
            &mut unbounded,
            m,
        );
        choices = choices.max(cur_choices);
        mask += 1;
        if mask >= (1u32 << choices.min(MAX_CHOICES)) {
            break;
        }
    }
    if choices > MAX_CHOICES {
        unwrap_reading_steps(
            argv,
            u32::MAX,
            Some(depth),
            Some(&mut steps),
            Some(cache),
            Some(&mut invs),
            &mut unbounded,
            m,
        );
    }
    steps.left_out |= unbounded;
    let mut extra_readings: Vec<Vec<String>> = vec![];
    for (inv, is_env) in invs {
        expand_unknown_env_cmd(
            &inv,
            is_env,
            depth,
            cache,
            Some(&mut extra_readings),
            None,
            &mut unbounded,
            m,
        );
    }
    for r in extra_readings {
        if steps.takes(&r, m) {
            steps.kept.push(r);
        }
    }
    steps
}

fn unwrap_reading(
    argv: &[String],
    mask: u32,
    resolve: Option<u8>,
    cache: Option<&mut LexCache>,
    m: &mut ComputeBudget,
) -> (Vec<String>, bool, u32) {
    let mut unbounded = false;
    unwrap_reading_steps(argv, mask, resolve, None, cache, None, &mut unbounded, m)
}

/// The names [`unwrap_reading_steps`] reads through to the command behind
/// them. It stops at any name not listed here, so `deny::stdin_is_data` can
/// ask by the name alone (issue 48).
pub(super) fn unwraps(name: &str) -> bool {
    matches!(
        name,
        "{" | "}"
            | "!"
            | "do"
            | "then"
            | "else"
            | "elif"
            | "if"
            | "while"
            | "until"
            | "coproc"
            | "env"
            | "arch"
    ) || wrapper_opts(name).is_some()
}

#[allow(clippy::too_many_arguments)]
fn unwrap_reading_steps(
    argv: &[String],
    mask: u32,
    resolve: Option<u8>,
    mut steps: Option<&mut Steps>,
    mut cache: Option<&mut LexCache>,
    mut unknown_invs: Option<&mut Vec<(Vec<String>, bool)>>,
    unbounded: &mut bool,
    m: &mut ComputeBudget,
) -> (Vec<String>, bool, u32) {
    let mut local_cache = LexCache::default();
    let depth = resolve.unwrap_or(0);
    let mut a: Vec<String> = own_vec(argv, m);
    let mut unknown = false;
    let mut choices = 0u32;
    // where what is left of `a` starts: the wrappers before it are read, and
    // go at the end in one go, so a long row of them is not moved up for each
    let mut at = 0usize;
    // the wrappers passed, and those left that may be read more than one way
    // or whose words change (a plain one costs its own length)
    let mut passed = 0usize;
    let mut left = MAX_WRAPPERS;
    // whether `a` from `at` on is no longer the end of `argv`
    let mut changed = false;
    // The choices made before the first wrapper with an unknown option. The
    // caller reads that one from every word it may run
    // (`expand_unknown_env_cmd`), so what is left out behind it is noted
    // there.
    let mut choices_before: Option<u32> = None;
    loop {
        if spent(m, 1) {
            break;
        }
        let Some(first) = a.get(at) else { break };
        if left == 0 {
            // a wrapper is still in front: what it runs was not reached
            // (issue 109)
            *unbounded |= choices_before.is_none()
                && (unwraps(&base(first, m))
                    || (resolve.is_some() && has_command_substitution(first, m)));
            break;
        }
        if let Some(d) = resolve
            && has_command_substitution(first, m)
            && let Some(name) = match cache.as_deref_mut() {
                Some(c) => substituted_program_at(first, d, c, m),
                None => substituted_program_at(first, d, &mut local_cache, m),
            }
        {
            left -= 1;
            changed = true;
            a[at] = name;
            continue;
        }
        let b = base(first, m).into_owned();
        // (only an `env` step is read any further, so past the first ones
        // the others take no room)
        if let Some(st) = steps.as_deref_mut()
            && (passed < MAX_WRAPPERS || b == "env")
            && st.takes(&a[at..], m)
        {
            st.kept.push(own_vec(&a[at..], m));
        }
        passed += 1;
        if !unwraps(&b) {
            break;
        }
        // options with a table, then `operands` words before the command
        let table = |a: &mut Vec<String>,
                     o: &Opts,
                     operands: usize,
                     choices: &mut u32,
                     unk: &mut bool,
                     m: &mut ComputeBudget|
         -> usize {
            let mut j = at + 1;
            while j < a.len() {
                if spent(m, 1) {
                    return a.len();
                }
                let w = a[j].as_str();
                if w == "--" {
                    j += 1;
                    break;
                }
                if !is_option(w) {
                    break;
                }
                match take_opt(a, j, o, false, mask, choices, unk, m) {
                    Opt::Words(n) => j += n,
                    _ => j += 1,
                }
            }
            (j + operands).min(a.len())
        };
        let mut step_unknown = false;
        let mut spliced = false;
        let choices_here = choices;
        // The words as they are now, for the wrapper that turns out to have
        // an unknown option: `argv`'s own while no word has changed.
        let words_before = a.len();
        let orig_a = (changed && unknown_invs.is_some()).then(|| own_vec(&a[at..], m));
        let copied = orig_a.is_some();
        let orig = |m: &mut ComputeBudget| match orig_a {
            Some(o) => o,
            None => own_vec(argv.get(at..).unwrap_or_default(), m),
        };
        // the index of the command behind it, or `at` when it has none
        let next = match b.as_str() {
            "{" | "}" | "!" | "do" | "then" | "else" | "elif" | "if" | "while" | "until"
            | "coproc" => at + 1,
            "time" | "nohup" | "builtin" | "command" | "setsid" | "unbuffer" | "caffeinate"
            | "sandbox-exec" | "exec" | "nice" | "ionice" | "stdbuf" | "xargs" | "busybox"
            | "toybox" => {
                let o = wrapper_opts(&b).unwrap_or(NO_OPTS);
                if matches!(b.as_str(), "busybox" | "toybox") {
                    at + 1
                } else {
                    table(&mut a, &o, 0, &mut choices, &mut step_unknown, m)
                }
            }
            "timeout" | "chrt" | "taskset" => {
                let o = wrapper_opts(&b).unwrap_or(NO_OPTS);
                // `chrt -p` / `taskset -p` act on a process: no command
                if b != "timeout"
                    && a[at + 1..]
                        .iter()
                        .take_while(|w| is_option(w))
                        .any(|w| !w.starts_with("--") && w.contains('p') || w == "--pid")
                {
                    at
                } else {
                    table(&mut a, &o, 1, &mut choices, &mut step_unknown, m)
                }
            }
            "arch" => {
                // `arch [-32|-64|-x86_64|-arm64|…] [-c] [-e VAR=v] [-d VAR] CMD`
                let mut j = at + 1;
                while j < a.len() && is_option(&a[j]) {
                    if spent(m, 1) {
                        break;
                    }
                    match a[j].as_str() {
                        "-arch" | "-e" | "-d" => j += 2,
                        "-c" | "-h" | "-32" | "-64" | "-x86_64" | "-arm64" | "-arm64e"
                        | "-i386" | "-x86_64h" => j += 1,
                        _ => {
                            step_unknown = true;
                            j += 1;
                        }
                    }
                }
                j.min(a.len())
            }
            "chroot" => {
                // `chroot [opts] NEWROOT [COMMAND…]`; without a command it
                // starts a shell (see `reads_stdin_as_script`).
                let o = wrapper_opts(&b).unwrap_or(NO_OPTS);
                let j = table(&mut a, &o, 0, &mut choices, &mut step_unknown, m);
                if j + 1 < a.len() { j + 1 } else { at }
            }
            "flock" | "script" => {
                // `flock [opts] FILE COMMAND…` / `flock [opts] FILE -c 'string'`;
                // macOS `script [opts] FILE [COMMAND…]`, Linux `script -c CMD
                // [FILE]`. The wrapper's own options may come after FILE too
                // (read as options: the stricter reading). Only the
                // wrapper's own `-c` is a shell string; a `-c` after the
                // command starts belongs to the command
                // (`flock l git -c x=y push`, `script f sudo sh -c id`).
                let o = wrapper_opts(&b).unwrap_or(NO_OPTS);
                let mut j = at + 1;
                let mut file_seen = false;
                let mut shell_string: Option<String> = None;
                while j < a.len() {
                    if spent(m, 1) {
                        break;
                    }
                    let w = a[j].as_str();
                    if w == "--" {
                        j += 1;
                        if !file_seen && j < a.len() {
                            file_seen = true;
                            j += 1;
                        }
                        break;
                    }
                    if is_option(w) {
                        match take_opt(
                            &mut a,
                            j,
                            &o,
                            true,
                            mask,
                            &mut choices,
                            &mut step_unknown,
                            m,
                        ) {
                            Opt::Words(n) => j += n,
                            Opt::Shell(s) => {
                                shell_string = s;
                                break;
                            }
                            _ => j += 1,
                        }
                    } else if !file_seen {
                        file_seen = true;
                        // `script FILE CMD…`: read also as if the command
                        // started at FILE (round 7 item 6: whatever a
                        // `-t`/`--timing` before it took, the command is
                        // checked from the first word that may start it)
                        let bit = b == "script" && j + 1 < a.len() && {
                            let bit = choices < 32 && (mask >> choices) & 1 == 1;
                            choices += 1;
                            bit
                        };
                        if bit {
                            break;
                        }
                        j += 1;
                    } else {
                        break;
                    }
                }
                if let Some(cmd) = shell_string {
                    if step_unknown && let Some(invs) = unknown_invs.as_deref_mut() {
                        choices_before.get_or_insert(choices_here);
                        let entry = (orig(m), false);
                        if !invs.contains(&entry) {
                            invs.push(entry);
                        }
                    }
                    a = vec!["sh".into(), "-c".into(), cmd];
                    at = 0;
                    changed = true;
                    unknown |= step_unknown;
                    continue;
                }
                if file_seen && j < a.len() { j } else { at }
            }
            "env" => {
                let c = cache.as_deref_mut().unwrap_or(&mut local_cache);
                let scan = scan_env(
                    &mut a,
                    at + 1,
                    mask,
                    &mut choices,
                    &mut step_unknown,
                    depth,
                    c,
                    m,
                );
                *unbounded |= scan.unbounded;
                spliced = !scan.split_texts.is_empty();
                scan.cmd_index.min(a.len())
            }
            _ => break,
        };
        unknown |= step_unknown;
        if step_unknown && let Some(invs) = unknown_invs.as_deref_mut() {
            choices_before.get_or_insert(choices_here);
            let entry = (orig(m), b == "env");
            if !invs.contains(&entry) {
                invs.push(entry);
            }
        }
        changed |= spliced || a.len() != words_before;
        if step_unknown || spliced || copied || choices != choices_here {
            left -= 1;
        }
        if next == at {
            break;
        }
        at = next;
        if at >= a.len() {
            break;
        }
    }
    if at >= a.len() {
        a.clear();
    } else if at > 0 && !spent(m, a.len()) {
        a.drain(..at);
    }
    // more ways to read them than the callers try (issue 109: noted only when
    // no option was unknown, though another wrapper's says nothing of these)
    *unbounded |= choices_before.unwrap_or(choices) > MAX_CHOICES;
    (a, unknown, choices)
}

/// The flag letters of an `env` cluster before its first value letter are
/// all known (`-i`, `-0`, `-v`).
fn env_flags_ok(w: &str) -> bool {
    // callers pass an option, whose first byte is the one-byte `-`
    w.get(1..)
        .unwrap_or("")
        .chars()
        .take_while(|c| !matches!(c, 'u' | 'C' | 'P' | 'a' | 'S'))
        .all(|c| matches!(c, 'i' | '0' | 'v'))
}

/// For a short-option cluster of `env` (`-iu`, `-iCproj`, `-S'…'`): the
/// first letter that takes a value (`u`, `C`, `P`, `a`, `S`) and the rest of
/// the word after it (its value, or empty when the value is the next word).
/// `None` when every letter is a flag (or the word isn't a cluster).
fn env_cluster(w: &str, m: &mut ComputeBudget) -> Option<(char, String)> {
    let flags = w.strip_prefix('-')?;
    if flags.is_empty() || flags.starts_with('-') {
        return None;
    }
    if spent(m, flags.len()) || spent_alloc(m, flags.len().saturating_mul(4)) {
        return None;
    }
    let cs: Vec<char> = flags.chars().collect();
    let k = cs
        .iter()
        .position(|c| matches!(c, 'u' | 'C' | 'P' | 'a' | 'S'))?;
    Some((cs[k], collect_chars(&cs, k + 1, cs.len(), m)))
}

/// Splits a string into words the way a shell would (quotes, escapes);
/// assignments stay words. Used for `env -S`.
fn split_words(
    text: &str,
    depth: u8,
    cache: &mut LexCache,
    m: &mut ComputeBudget,
) -> (Vec<String>, bool) {
    let l = lex_depth_cached(text, depth, cache, m);
    if depth > MAX_DEPTH {
        if spent_alloc(m, text.len().saturating_mul(2)) {
            return (vec![], true);
        }
        return (text.split_whitespace().map(str::to_string).collect(), true);
    }
    let words = match l.units.iter().find(|u| !u.derived) {
        Some(u) => {
            let mut w: Vec<String> = vec![];
            for (k, v) in &u.seg.assignments {
                if spent_alloc(m, k.len() + v.len() + 1) {
                    return (vec![], false);
                }
                w.push(format!("{k}={v}"));
            }
            w.extend(own_vec(&u.seg.argv, m));
            w
        }
        None => {
            if spent_alloc(m, text.len().saturating_mul(2)) {
                return (vec![], false);
            }
            text.split_whitespace().map(str::to_string).collect()
        }
    };
    (words, false)
}

fn is_assignment_word(w: &str) -> bool {
    w.split_once('=').is_some_and(|(n, _)| is_name(n))
}

/// In a word `env` split, an unknown variable is `VAR`, its name and
/// `VAR_END`; `VAR_AGAIN` instead when a later `-S` splits its value too.
/// (Noncharacters: a line that holds them is read with `U+FFFD` instead.)
const VAR: char = '\u{FDD0}';
const VAR_AGAIN: char = '\u{FDD1}';
const VAR_END: char = '\u{FDD2}';
const VARS: [char; 2] = [VAR, VAR_AGAIN];

/// Whether `HOME` and `PWD` surely hold the folders they held before the
/// line, in the first text of the `env` that `argv` runs. (With `HOME=A=` the
/// word `${HOME}/x` is an assignment, and the next one the command. Taken for
/// any other variable, it would make a tool in the home folder ask whenever
/// one of its arguments has a variable too.) The caller knows that `argv` is
/// the first command of `line`, not in a loop or a function, and has no
/// assignment. What is left that could change them:
/// - what the shell expands in it, also behind the text: so there is nothing
///   but `$NAME` and `${NAME}` in the line (no `${X:=…}`), and no `(` (zsh
///   runs code in a glob's `*(e:…:)`). A number may still get in
///   (`{HOME}>f`, zsh's `$X[HOME=1]`), but `1/bin/x` is no other name;
/// - the words before the text: so they are wrappers (as
///   [`read_env_argv`] found), one `env` and its `-S`. Not `xargs`, which
///   may put other words into the text (`-I`).
fn folders_are_known(line: &str, argv: &[String], m: &mut ComputeBudget) -> bool {
    if spent(m, line.len().saturating_mul(2)) || spent(m, strings_bytes(argv).saturating_mul(2)) {
        return false;
    }
    let only_names = line.split('$').skip(1).all(|r| match r.strip_prefix('{') {
        Some(r) => r.split_once('}').is_some_and(|(name, _)| is_name(name)),
        // (`$'…'` is a plain text, and a `$` may end one)
        None => !r.starts_with(|c: char| !(c.is_alphanumeric() || "_?'\" \t".contains(c))),
    });
    // the first word with a variable holds the text
    let Some(at) = argv.iter().position(|w| w.contains(['$', '`'])) else {
        return false;
    };
    let starts = |s: &&str| argv[at].starts_with(s);
    let before = match &argv[..at] {
        [before @ .., s] if ["-S", "-vS", "--split-string"].contains(&s.as_str()) => before,
        before if ["-S", "-vS", "--split-string="].iter().any(starts) => before,
        _ => return false,
    };
    let Some((env, wrappers)) = before.split_last() else {
        return false;
    };
    only_names
        && !line.contains('(')
        && base(env, m) == "env"
        && wrappers
            .iter()
            .all(|w| !w.contains('=') && !matches!(&*base(w, m), "env" | "xargs"))
}

/// Whether `env` splits a text at `c` outside quotes: C's `isspace`, which
/// skips the same blanks before a number.
fn is_env_blank(c: char) -> bool {
    matches!(c, ' ' | '\t'..='\r')
}

/// The program that a word names, as written or by its command substitution
/// (`$(which nohup)`, [`substituted_program_at`]). Every place of the `env`
/// reading that compares a word with a program or a wrapper asks here.
fn program_of(w: &str, depth: u8, cache: &mut LexCache, m: &mut ComputeBudget) -> String {
    let name = if has_command_substitution(w, m) {
        substituted_program_at(w, depth, cache, m)
    } else {
        None
    };
    base(name.as_deref().unwrap_or(w), m).into_owned()
}

/// Splits a text as `env -S` does, reading more than either build where they
/// differ or refuse it. Sources: `parse_split_string` in GNU coreutils'
/// `env.c` and `split_spaces` in FreeBSD's (and Apple's) `envopts.c`.
///
/// - Blanks ([`is_env_blank`]) separate words. `'…'` keeps all but `\'` and
///   `\\`; `"…"` keeps blanks. `""` is a word.
/// - `#` where a word starts, and `\c`, end the text.
/// - `\_` separates words, and is a blank inside `"…"`. `\f \n \r \t \v`
///   are those characters, in the word. A `\` before a blank keeps it
///   (macOS; GNU refuses it). Before anything else it is dropped (both
///   refuse most of those).
/// - `${NAME}` is the variable's value outside `'…'`, never split here.
///   `${HOME}` and `${PWD}` where a path starts (`${HOME}/x`) stay as
///   written when they are known (`folders`), since `dev` reads them itself;
///   any other is marked (`VAR`), also `r${HOME}m`: it may be empty, or not
///   set at all.
/// - What the shell runs in it goes into the word as it stands
///   ([`shell_run`]): the shell puts the output there before `env` reads the
///   text, so nothing in it is `env`'s. It is unknown, like the shell's `$X`.
/// - What both refuse (an open quote, a last `\`) is read up to its end.
///
/// The second value: whether the words may be others, because it isn't clear
/// what the shell runs, or where that ends.
pub(super) fn split_env_text(
    text: &str,
    folders: bool,
    runs: Runs,
    m: &mut ComputeBudget,
) -> (Vec<String>, bool) {
    split_text_at(is_env_blank, text, folders, runs, m)
}

/// Whether the shell runs the `$(…)` and `` `…` `` in the words of a command.
/// The words don't say it: their quotes are gone.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Runs {
    /// All of them.
    All,
    /// None: each stands in `'…'` or behind a `\`. They are plain signs for
    /// `env`, which refuses a `$(` outside its own `'…'`.
    None,
    /// The command has both, or it is in an inner line: the quotes there
    /// don't say what the shell around it put in.
    Unclear,
}

/// What the shell runs at `chars[i]`, in a text of `env -S`: the index behind
/// it, and whether that is sure. In `env`'s `'…'` (`quoted`) a `${…}` that is
/// more than a name is the shell's too; outside, the caller reads it.
/// `no_end`: with [`Runs::None`] a `$(` had no end, and none is looked for
/// again (the others take an open run as the rest of the text).
fn shell_run(
    chars: &[char],
    i: usize,
    quoted: bool,
    runs: Runs,
    no_end: &mut bool,
    m: &mut ComputeBudget,
) -> Option<(usize, bool)> {
    if runs == Runs::None && quoted {
        return None;
    }
    // (`$$` is one thing: its second `$` starts nothing)
    if let Some(end) = parameter(chars, i) {
        // (the first `$` may be a plain sign: then `\$$X[ 1 ]` is `$X[ 1 ]`)
        let second = parameter(chars, end - 1);
        let on = |end: usize| runs != Runs::None && zsh_goes_on(chars, end);
        let unclear = starts_behind_a_number(chars, end) || on(end) || second.is_some_and(on);
        if unclear || chars[i + 1] == '$' {
            return Some((end, !unclear));
        }
    }
    if runs == Runs::None {
        // (what `env` refuses is read as if the shell ran it)
        if *no_end || !chars[i..].starts_with(&['$', '(']) {
            return None;
        }
        let (_, end, closed) = scan_paren(chars, i + 2, m);
        *no_end = !closed;
        return closed.then_some((end, true));
    }
    let (end, closed) = match (chars[i], chars.get(i + 1)) {
        // (no other backtick is inside: [`Builder::plain`]. When that isn't
        // clear, all up to the last one may be one run)
        ('`', _) => {
            let mut behind = chars[i + 1..].iter();
            let last = match runs {
                Runs::All => behind.position(|c| *c == '`'),
                _ => behind.rposition(|c| *c == '`'),
            };
            last.map_or((chars.len(), false), |at| (i + at + 2, true))
        }
        // (a `<(…)` only when the command has one: in `"…"` it is plain)
        (c, Some('(')) if c == '$' || (runs == Runs::Unclear && matches!(c, '<' | '>')) => {
            let (_, end, closed) = scan_paren(chars, i + 2, m);
            (end, closed)
        }
        ('$', Some('{')) if quoted => {
            let (_, end, closed) = scan_dollar_brace(chars, i + 2, true, m);
            ((end + 1).min(chars.len()), closed)
        }
        // the old `$((…))`, which the scanners don't know
        ('$', Some('[')) => (i + 2, false),
        _ => return None,
    };
    let run = &chars[i..end];
    let _ = spent(m, run.len());
    let more = |c: &char| !(c.is_ascii_alphanumeric() || *c == '_');
    if closed && run[1] == '{' && !run[2..run.len() - 1].iter().any(more) {
        return None;
    }
    let sure = match runs {
        Runs::All if run[0] == '`' => true,
        // (outside `"…"` a `'` in a `${…}` is a quote)
        Runs::All => !misleads(run) && !(run[1] == '{' && run.contains(&'\'')),
        // a plain word is one word in both readings
        _ => !run[1..].iter().any(|c| splits_or_quotes(*c) || *c == '$'),
    };
    Some((end, closed && sure))
}

/// The index behind a parameter without braces at `chars[i]`: `$X`, `$1`,
/// `$?`, `$$`, and zsh's `$#X`, `$=X` and `$#$`.
fn parameter(chars: &[char], i: usize) -> Option<usize> {
    let count = |from: usize, f: fn(char) -> bool| {
        let behind = chars[from..].iter();
        behind.take_while(|c| f(**c)).count()
    };
    if chars[i] != '$' {
        return None;
    }
    let at = i + 1 + count(i + 1, |c| "#+=~^".contains(c));
    let end = match count(at, |c| c.is_ascii_alphanumeric() || c == '_') {
        0 => at + usize::from(chars.get(at).is_some_and(|c| "$?!-@*".contains(*c))),
        name => at + name,
    };
    (end > i + 1).then_some(end)
}

/// Whether the parameter that ends at `end` ends in a `$` that would start
/// something with what is behind it: a `(`, or a `{` with more than a name,
/// also behind one more `$`. The lexer takes it for a start, the first `$`
/// may be a plain sign (`\$$(…)`), and `$#$(…)` is `$#` and a run in bash.
/// Only `$$` and zsh's `$#$` end so; behind `$#`, `$?` or `$1` a `(` is plain
/// for the shell and for the scanners.
fn starts_behind_a_number(chars: &[char], end: usize) -> bool {
    let i = end + usize::from(chars.get(end) == Some(&'$'));
    chars[end - 1] == '$'
        && match chars.get(i) {
            Some('(') => true,
            Some('{') => starts_no_run(chars, i - 1),
            _ => false,
        }
}

/// Whether zsh takes a blank or a quote behind the parameter that ends at `i`
/// as a part of it: in a subscript (`$X[ 1 ]`), or in a modifier
/// (`$X:s/a/b c/`, `$X:h:W: b :`). For the other shells it is plain text.
fn zsh_goes_on(chars: &[char], mut i: usize) -> bool {
    loop {
        // the sign that ends this part, and how often it comes before that
        let (end, mut left) = match chars.get(i) {
            Some('[') => (']', 1),
            Some(':') => {
                i += 1;
                while matches!(chars.get(i), Some('g' | 'w')) {
                    i += 1;
                }
                match (chars.get(i), chars.get(i + 1)) {
                    (Some('s' | 'W' | 'F'), Some(sign)) => (*sign, 3),
                    (Some(c), _) if c.is_ascii_alphanumeric() || *c == '&' => {
                        i += 1;
                        while chars.get(i).is_some_and(char::is_ascii_digit) {
                            i += 1;
                        }
                        continue;
                    }
                    _ => return false,
                }
            }
            _ => return false,
        };
        while left > 0 {
            i += 1;
            let Some(&c) = chars.get(i) else { return false };
            // (what may hold an `end` of its own counts too)
            if splits_or_quotes(c) || "`({[".contains(c) || (c == '$' && end != ']') {
                return true;
            }
            left -= u8::from(c == end);
        }
        i += 1;
    }
}

/// Whether [`scan_paren`] may end `run` elsewhere than the shell does. It
/// knows no comment, no here-doc, no pattern of a `case` (`a)`), no `\'` in
/// a `$'…'`, and no `$$` before a `(` or `{`.
fn misleads(run: &[char]) -> bool {
    let next = |i: usize| run.get(i + 1).copied();
    let starts = |i: usize| i > 0 && " \t\n;&|()`".contains(run[i - 1]);
    (0..run.len()).any(|i| match run[i] {
        '#' => starts(i),
        '<' => next(i) == Some('<'),
        '$' => {
            let number = parameter(run, i).is_some_and(|end| starts_behind_a_number(run, end));
            number || next(i) == Some('\'')
        }
        // (a word may go on in the next line)
        '\\' => next(i) == Some('\n'),
        'c' => starts(i) && run[i..].starts_with(&['c', 'a', 's', 'e']),
        _ => false,
    })
}

/// Whether GNU's `env` 8.30 to 8.32 (Ubuntu 20.04 and 22.04, RHEL 8 and 9)
/// splits `text` into other words than `words`: they split at a blank and a
/// tab only, so with a `\r` between them `-u X\rmake sudo id` runs `sudo`.
/// They skip blanks at the start. One at the end stays, which matters to an
/// option only: it is its value (`-u\r` or `-u \n`, and then `sudo id`).
fn older_gnu_differs(
    text: &str,
    words: &[String],
    folders: bool,
    runs: Runs,
    m: &mut ComputeBudget,
) -> bool {
    let older = |c| matches!(c, ' ' | '\t');
    if !text.contains(|c| is_env_blank(c) && !older(c)) {
        return false;
    }
    let text = match words.last() {
        Some(w) if w.starts_with('-') => text.trim_start_matches(is_env_blank),
        _ => text.trim_matches(is_env_blank),
    };
    split_text_at(older, text, folders, runs, m).0 != words
}

/// [`split_env_text`] for an `env` that splits at `blank`.
fn split_text_at(
    blank: fn(char) -> bool,
    text: &str,
    folders: bool,
    runs: Runs,
    m: &mut ComputeBudget,
) -> (Vec<String>, bool) {
    let mut words: Vec<String> = vec![];
    // (the chars; the marks take twice the room of `${}`; a growing word is
    // copied once more)
    if spent(m, text.len().saturating_mul(2)) || spent_alloc(m, text.len().saturating_mul(8)) {
        return (words, true);
    }
    let chars: Vec<char> = text.chars().collect();
    let mut unclear = false;
    let mut word: Option<String> = None;
    let mut quote: Option<char> = None;
    // a `${`, or a `$(`, has no end: none is looked for again
    let mut no_close = false;
    let mut no_end = false;
    let mut i = 0;
    while let Some(&c) = chars.get(i) {
        let quoted = quote == Some('\'');
        if let Some((end, sure)) = shell_run(&chars, i, quoted, runs, &mut no_end, m) {
            unclear |= !sure;
            word.get_or_insert_default().extend(&chars[i..end]);
            i = end;
            continue;
        }
        i += 1;
        match c {
            _ if blank(c) && quote.is_none() => {
                if let Some(w) = word.take()
                    && push_grown(&mut words, w, m)
                {
                    return (words, true);
                }
            }
            '#' if quote.is_none() && word.is_none() => break,
            '\'' | '"' if quote.is_none() => {
                quote = Some(c);
                word.get_or_insert_default();
            }
            _ if quote == Some(c) => quote = None,
            '\\' => {
                let Some(&e) = chars.get(i) else { break };
                let run = shell_run(&chars, i, true, runs, &mut no_end, m);
                if VARS.contains(&e) || run.is_some() {
                    // the value goes on with what the `\` starts: the arm
                    // for the variable below marks it as split again, and
                    // the shell's output may start with anything (`env`
                    // refuses the digit of a `$$`)
                    let any = runs == Runs::All && chars.get(i + 1) != Some(&'$');
                    unclear |= run.is_some_and(|(_, sure)| any || !sure);
                    if quote == Some('\'') {
                        word.get_or_insert_default().push('\\');
                    }
                    continue;
                }
                i += 1;
                let w = match (quote, e) {
                    (Some('\''), '\'' | '\\') => e,
                    (Some('\''), _) => {
                        word.get_or_insert_default().push('\\');
                        e
                    }
                    (_, 'c') => break,
                    (None, '_') => {
                        if let Some(w) = word.take()
                            && push_grown(&mut words, w, m)
                        {
                            return (words, true);
                        }
                        continue;
                    }
                    (_, '_') => ' ',
                    (_, 'f') => '\x0c',
                    (_, 'n') => '\n',
                    (_, 'r') => '\r',
                    (_, 't') => '\t',
                    (_, 'v') => '\x0b',
                    _ => e,
                };
                word.get_or_insert_default().push(w);
            }
            '$' if quote != Some('\'') && chars.get(i) == Some(&'{') && !no_close => {
                let w = word.get_or_insert_default();
                // (more than a name is the shell's, and ends where it says)
                let (name, end, closed) = scan_dollar_brace(&chars, i + 1, true, m);
                if !closed {
                    no_close = true;
                    unclear |= runs != Runs::None;
                    w.push('$');
                    continue;
                }
                let run = &chars[i - 1..=end];
                i = end + 1;
                // (outside `"…"` a `'` in it is a quote)
                unclear |= match runs {
                    Runs::All => name.contains('\'') || (name.contains('$') && misleads(run)),
                    Runs::None => false,
                    Runs::Unclear => is_a_text(&name),
                };
                let quoted = quote.is_some() && chars.get(i) == Some(&'"');
                let path = chars.get(i + usize::from(quoted)) == Some(&'/');
                let folder = folders && matches!(&*name, "HOME" | "PWD");
                if folder && w.is_empty() && path {
                    w.push_str("${");
                    w.push_str(&name);
                    w.push('}');
                } else if name.contains(VARS) {
                    // the name is made of another one's value
                    w.push(VAR_AGAIN);
                    w.extend(name.chars().filter(|c| !VARS.contains(c) && *c != VAR_END));
                    w.push(VAR_END);
                } else {
                    w.push(VAR);
                    w.push_str(&name);
                    w.push(VAR_END);
                }
            }
            // a value an outer `-S` put here
            VAR | VAR_AGAIN => {
                let w = word.get_or_insert_default();
                w.push(VAR_AGAIN);
                let name = chars[i..].iter().take_while(|c| **c != VAR_END);
                let before = w.len();
                w.extend(name);
                i += w[before..].chars().count() + 1;
                w.push(VAR_END);
            }
            _ => word.get_or_insert_default().push(c),
        }
    }
    if let Some(w) = word {
        let _ = push_grown(&mut words, w, m);
    }
    (words, unclear)
}

/// `w` with its unknown variables written `${NAME}` again, or without them.
fn show_vars(w: String, unset: bool, m: &mut ComputeBudget) -> String {
    if spent(m, w.len()) || !w.contains(VARS) {
        return w;
    }
    if spent_alloc(m, w.len()) {
        return String::new();
    }
    let mut out = String::with_capacity(w.len());
    let mut name = false;
    for c in w.chars() {
        match c {
            VAR | VAR_AGAIN => {
                name = true;
                if !unset {
                    out.push_str("${");
                }
            }
            VAR_END => {
                name = false;
                if !unset {
                    out.push('}');
                }
            }
            _ if name && unset => {}
            _ => out.push(c),
        }
    }
    out
}

/// `w` without its unknown variables, but for those in the folder of a path,
/// which stay as written, like the shell's: `${D}/s${U}do` is `${D}/sudo`.
/// They don't change which program a word names, and `rm -rf ${BUILD}/x`
/// deletes no `/x`. (Not in an option: `-${X}S/bin/a` may be a `-S`.)
fn empty_vars(w: String, m: &mut ComputeBudget) -> String {
    if !w.contains(VARS) || !w.contains('/') {
        return show_vars(w, true, m);
    }
    if spent(m, w.len().saturating_mul(4)) || spent_alloc(m, w.len().saturating_mul(4)) {
        return String::new();
    }
    let empty = show_vars(w.clone(), true, m);
    if empty.starts_with('-') {
        return empty;
    }
    let mut out = String::with_capacity(w.len());
    // (a text for a shell has more than one word)
    let ends = |c| is_env_blank(c) || ";&|()<>`'\"\\".contains(c);
    for word in w.split_inclusive(ends) {
        let (folder, name) = word.split_at(word.rfind('/').unwrap_or(0));
        out.push_str(&show_vars(folder.to_string(), false, m));
        out.push_str(&show_vars(name.to_string(), true, m));
    }
    out
}

/// Whether a variable in `w` fills in a part of the program's name
/// (`s${U}do`, `${A}${B}x`), or is split again. Not one that is the whole
/// word, nor one in the folder before a plain name (`/opt/${V}/node`).
fn var_fills_a_name(w: &str) -> bool {
    w.contains(VAR_AGAIN)
        || (!vanishes(w)
            && w.rsplit_once(VAR_END).is_some_and(|(_, tail)| {
                tail.rsplit_once('/')
                    .is_none_or(|(_, name)| name.is_empty())
            }))
}

/// Whether `w` is no plain word for `env -S`: it splits it, or takes a quote
/// out of it.
fn is_a_text(w: &str) -> bool {
    w.contains(splits_or_quotes)
}

fn splits_or_quotes(c: char) -> bool {
    is_env_blank(c) || matches!(c, '\\' | '\'' | '"')
}

/// **The rule for a word with a variable in the command's place**, behind
/// `env` ([`read_env_options`]) and behind a wrapper ([`read_env_argv`]): a
/// variable inside the name makes the line ask. A whole word (`${X}`), or the
/// start of its path, passes like the shell's `$X` (D-P019). The line is also
/// read without the variable, so `${NOPE} sudo id` is denied. More words
/// behind the variable are no path: with a `-` in `B`, `${B}S"rm -rf /etc"` is
/// a text. So may be `${B}Srm${C}/etc`: a second value may hold the blanks,
/// also behind a `/` (`${PREFIX}-tools/${SUB}/gcc`), unless a `/` comes right
/// behind the first (`${D}/${SUB}/tool`). Values in a row are one
/// (`${A}${B}/x` is `${X}/x`).
/// (Once the reading of `env` is in doubt, or behind `flock` and `script`:
/// [`asks_in_doubt`]. An assignment is no command, whatever its value.)
fn unknown_command_asks(w: &str) -> bool {
    let (before, name) = w.split_once(VAR).unwrap_or((w, ""));
    let mut behind = name.split_once(VAR_END).map_or("", |(_, behind)| behind);
    while let Some(next) = behind.strip_prefix(VAR) {
        behind = next.split_once(VAR_END).map_or("", |(_, behind)| behind);
    }
    let more = |c| VARS.contains(&c) || matches!(c, '$' | '`');
    let text = !behind.starts_with('/') && (is_a_text(behind) || behind.contains(more));
    w.contains(VAR_AGAIN)
        || (var_fills_a_name(w) && !before.contains('='))
        || (before.is_empty() && text)
}

/// **The rule for a word with a variable in doubt** ([`read_env_argv`]): it
/// makes the line ask, whatever its form, as it may be the command, a text
/// that a shell reads, or an option that carries one. Only a whole `${X}`
/// passes, like the shell's `$X` (D-P003).
fn asks_in_doubt(w: &str) -> bool {
    w.contains(VAR_AGAIN) || (w.contains(VAR) && !vanishes(w))
}

/// Whether nothing is left of `w` when its variables are unset or empty.
fn vanishes(w: &str) -> bool {
    w.starts_with(VARS)
        && w.split(VAR_END)
            .all(|part| part.is_empty() || part.starts_with(VARS))
}

/// Whether [`read_env_argv`] may read a command of `units` otherwise than
/// `dev` does: behind a word that is or may be `env`, a `-S` in any form, a
/// `--`, or a word with a `=` after something else than a name (`a.b=1`, an
/// assignment to `env`). (A text of plain words too: P2 knows nothing of
/// them, `Ctx::any_flag_value_device`.)
pub(super) fn env_reads_more(units: &[Unit], m: &mut ComputeBudget) -> bool {
    units.iter().any(|u| {
        let argv = &u.seg.argv;
        if spent(m, strings_bytes(argv).saturating_mul(2)) {
            return false;
        }
        let mut cache = LexCache::default();
        let is_env = |w: &String| program_of(w, 0, &mut cache, m) == "env";
        let Some(at) = argv.iter().position(is_env) else {
            return false;
        };
        argv[at + 1..].iter().any(|w| {
            may_be_split(w)
                || w == "--"
                || (w.contains('=') && !w.starts_with("--") && !is_assignment_word(w))
        })
    })
}

/// Whether `w` is or has a `-S` in any form, if it is an option of `env`.
fn may_be_split(w: &str) -> bool {
    w.starts_with("--s") || (w.starts_with('-') && w.contains('S'))
}

/// The words of a command with every `env -S` text in them replaced by the
/// words `env` splits it into, at any depth (issue 109): what is left is the
/// command as if it were written without `-S`, and is read like any other.
/// `None` when it runs no `env`, or in `dev`'s own reading.
///
/// `env` reads its words again after each `-S`, so its options are followed
/// here word by word, the ones a text gives put in front of the rest:
/// - options, also in clusters and shortened; `-L` and `-U` (FreeBSD) take a
///   value. One no build knows may take the next word: from there on every
///   word is kept, and each `-S` split wherever it stands (`doubt`);
/// - then a `-`, and every word with a `=`, whatever is before it (GNU and
///   macOS), also after `--`: the first of these ends the options, so
///   `--split-string=x` behind it is an assignment (`dev`'s own reading
///   splits it, and stays). On macOS a lone `-` ends nothing, as measured
///   (`env - -S 'echo a'`), so short options are read behind it, and one
///   with a `=` in it as an assignment too (`doubt`);
/// - then the command, which may be a wrapper or an `env` again. A wrapper's
///   own options and operands are passed, never another command's words:
///   `find_exec_units` reads an `-exec` once it knows where it ends.
///
/// Each text is charged before it is split. One is shorter than the word it
/// came from, and a text inside `n` others that still has something to
/// unquote needs about `2^n` bytes, so a line is read a few times at most:
/// there is no cap on the depth to note.
///
/// **Variables.** An unknown one that may change the command is noted in
/// `left_out`, so the line asks everywhere: in the place of an option, inside
/// the command's name ([`unknown_command_asks`]), or split again by a later
/// `-S`. In the value of an option it may only be there or not, and before a
/// plain program name (`/opt/${V}/node`) only make the word an assignment:
/// `EnvRead::Unset` reads those. A whole `${X}` in the place of an option may
/// also be one that takes the next word (`-u`): `EnvRead::Taken` reads the line
/// from the word behind that, where it matters ([`may_be_taken`]). No reading
/// tells one variable that is there from another that isn't, so at a second
/// such word in one reading, of the same `env` or a later one, every word left
/// may be the command (`doubt`). After the command's name it is a word like
/// the shell's `$X`.
///
/// **In doubt** every word left may be `env`'s, the command or one of the
/// command's words, so a mistake here must never let a line through:
/// - the `Kept` reading makes the line ask, whatever follows, and reads on
///   only to find a hard deny: it splits every `-S`, and leaves the other
///   words exactly as they are;
/// - but for an option that no build knows (`-Z`): no `env` gets to the
///   command behind it, and `dev` lets the line through (D-P003). That is
///   noted for the line, which asks if it has a variable ([`lex_as`]). A
///   word that one build takes and another doesn't (`- -uA=1`, `--iSx`:
///   [`dash_is_a_flag`]) is no such option;
/// - the `Unset` reading, which ordinary lines get to (`-u ${NAME} make ${X}
///   install ${Y}`), and `Taken` leave every word as it is, and the variables
///   in the folder of a path ([`empty_vars`]). They ask for a word with a variable
///   unless it is a whole `${X}` ([`asks_in_doubt`]), for a text that `env`
///   would split into other words, and for a word like `--iSx` (not for
///   `--user`). Where the doubt is only an option no build knows, less asks:
///   `stopped` in [`read_env_options`].
///
/// The second value: whether a variable may make other words the command
/// (`Unit::moved`).
fn read_env_argv(
    argv: &[String],
    runs: Runs,
    depth: u8,
    cache: &mut LexCache,
    piped: bool,
    left_out: &mut Vec<UnboundedUnknown>,
    m: &mut ComputeBudget,
) -> Option<(Vec<String>, bool)> {
    if cache.env == EnvRead::AsBefore {
        return None;
    }
    let folders = std::mem::take(&mut cache.folders);
    let unset = cache.env != EnvRead::Kept;
    if !argv
        .iter()
        .any(|w| has_command_substitution(w, m) || base(w, m) == "env")
    {
        return None;
    }
    let mut todo = own_vec(argv, m);
    if spent(m, strings_bytes(argv)) {
        return None;
    }
    for w in &mut todo {
        if w.contains([VAR, VAR_AGAIN, VAR_END]) {
            *w = w.replace([VAR, VAR_AGAIN, VAR_END], "\u{FFFD}");
        }
    }
    todo.reverse();
    let mut out: Vec<String> = vec![];
    let mut any_env = false;
    let mut opaque = false;
    // the first word after a wrapper that `env` runs
    let mut wrapped: Option<usize> = None;
    let mut numbers: Vec<Number> = vec![];
    let mut state = EnvState {
        folders,
        runs,
        moved: false,
        texts: argv.iter().any(|w| may_be_split(w)),
        split: false,
    };
    // the words after a wrapper's own that may still be its: an option it
    // doesn't know, or one that may take a value or not, came before
    let mut maybe_its = 0usize;
    // where `${V}/x` is surely the command, and no option of the wrapper
    // before it, whatever `V` is ([`takes_no_path`])
    let mut fixed: Option<usize> = None;
    // a wrapper may have taken the next one's name for a value, or reads its
    // options behind the command too (`script`)
    let mut unsure = false;
    while let Some(w) = todo.pop() {
        let b = program_of(&w, depth, cache, m);
        if grow(&mut out, m) {
            return None;
        }
        // (an unset variable leaves no word)
        let gone = vanishes(&w);
        out.push(w);
        if b == "env" {
            any_env = true;
            maybe_its = 0;
            opaque |= read_env_options(&mut todo, &mut out, &mut state, depth, cache, m);
            // (what it may be to `env` is read there)
            fixed = (!unsure).then_some(out.len());
        } else if unwraps(&b) {
            if any_env && wrapped.is_none() {
                wrapped = Some(out.len());
            }
            match pass_wrapper(&b, &mut todo, &mut out, &mut numbers, depth, cache, m) {
                Some(n) => maybe_its = n,
                None => break,
            }
            let safe = takes_no_path(&b);
            unsure |= matches!(&*b, "flock" | "script") || (!safe && maybe_its > 0);
            fixed = (safe && !unsure).then_some(out.len());
        } else if maybe_its > 0 && b != "find" {
            maybe_its -= 1;
        } else if !gone {
            break;
        }
        if m.is_exhausted() {
            return None;
        }
    }
    if !any_env {
        return None;
    }
    let mut moved = state.moved;
    if unset && moved {
        // This reading has the variables of the wrappers empty too. With one
        // of an `env` empty and theirs not, other words are read, so none of
        // theirs is known to change nothing.
        numbers.clear();
    }
    if spent(m, todo.len()) || spent_alloc(m, todo.len() * std::mem::size_of::<String>()) {
        return None;
    }
    let read_to = out.len().saturating_sub(1);
    out.extend(todo.into_iter().rev());
    // a variable among the words of a wrapper that `env` runs
    let wrapped = wrapped.filter(|&from| {
        !spent(m, strings_bytes(&out).saturating_mul(4))
            && out.iter().skip(from).any(|w| w.contains(VARS))
    });
    let Some(from) = wrapped else {
        let words = out.into_iter().map(|w| show_vars(w, false, m)).collect();
        if opaque {
            note_left_out(left_out, vec!["env".into(), "${}".into()], piped, m);
        }
        return Some((words, moved));
    };
    if spent_alloc(m, strings_bytes(&out)) {
        return None;
    }
    let words: Vec<String> = out.iter().map(|w| show_vars(own(w, m), false, m)).collect();
    // the words before the command the wrappers run, as `dev` reads them
    let (eff, unknown) = unwrap_checked_at(&words, depth, cache, m);
    let command = words.len().saturating_sub(eff.len());
    if spent(m, strings_bytes(&eff)) {
        return None;
    }
    // (the command's own place too: a variable there may be one more option)
    let own_words = from..out.len().min(command + 1);
    let filled = || own_words.clone().filter(|&k| out[k].contains(VARS));
    let split_again = filled().any(|k| out[k].contains(VAR_AGAIN));
    let unknown_name = out.get(command).is_some_and(|w| unknown_command_asks(w));
    if unknown || split_again || unknown_name || !words.ends_with(&eff) {
        opaque = true;
    }
    // One that may be there or not, or be an option that takes the next
    // word, puts the rest in doubt. (Not one with something before it:
    // `5${T}` is always one word. Nor the command `${V}/x` where it is
    // `fixed`.)
    let mut movable = filled()
        .filter(|&k| k != command || fixed != Some(k) || vanishes(&out[k]))
        .filter(|&k| out[k].starts_with(VAR) || (is_option(&out[k]) && !out[k].contains('=')))
        .peekable();
    // (also a number: `nice -n ${N} sh` runs `sh` only when it is there)
    moved |= movable.peek().is_some();
    let first = movable.find(|&k| !stops_without_its_number(&out, &numbers, k));
    if let Some(first) = first {
        let later = &out[first + 1..];
        // (these take a command in an option; of the others only `env` does,
        // and it is read above)
        let carried = out[from - 1..]
            .iter()
            .any(|w| matches!(&*program_of(w, depth, cache, m), "flock" | "script"));
        opaque |= later.iter().any(|w| match carried {
            true => asks_in_doubt(w),
            false => !is_option(w) && unknown_command_asks(w),
        });
        // (so an option right behind `${V}/x` hides none: it is that program's
        // or the wrapper's, `time ${V}/java -jar x`. A text in one still asks)
        let hides_none = !carried && first == command && a_path_from_a_variable(&out[first]);
        let options = later
            .iter()
            .take_while(|w| hides_none && is_option(w) && !is_a_text(w));
        let mut entry = vec!["env".to_string()];
        // (the words before it are the wrapper's own: with it gone, only those
        // behind it take another place)
        for (k, w) in words.iter().enumerate().skip(first + 1 + options.count()) {
            // (the command `${V}/x` too: it moves nothing but as one more
            // option, and what is behind it runs then)
            if k <= command && out[k].contains(VARS) {
                continue;
            }
            if grow(&mut entry, m) {
                return None;
            }
            // (what is left with a variable asks already, or can't run)
            let w = match out[k].contains(VARS) {
                true => show_vars(own(&out[k], m), true, m),
                false => own(w, m),
            };
            if !w.is_empty() {
                entry.push(w);
            }
        }
        note_left_out(left_out, entry, piped, m);
    }
    if opaque {
        note_left_out(left_out, vec!["env".into(), "${}".into()], piped, m);
    }
    if !unset {
        return Some((words, moved));
    }
    // without the variables: those that are whole words of the wrappers' are
    // gone, and the command's name is what is left of it
    let mut kept: Vec<String> = Vec::new();
    for (k, w) in out.into_iter().enumerate() {
        if grow(&mut kept, m) {
            return None;
        }
        // (as far as the reading above went)
        if k < from || k > read_to {
            kept.push(show_vars(w, false, m));
        } else if !vanishes(&w) {
            kept.push(empty_vars(w, m));
        }
    }
    Some((kept, moved))
}

/// What the `env`s of one command hand on, in [`read_env_options`].
struct EnvState {
    /// As in [`split_env_text`], for the first text only: behind it they may
    /// have changed.
    folders: bool,
    /// As in [`split_env_text`].
    runs: Runs,
    /// A word that may be there or not, or be the command or an assignment,
    /// was read as this reading takes it (`EnvRead`).
    moved: bool,
    /// Whether the command has a word that may be a `-S`.
    texts: bool,
    /// Whether a text was split.
    split: bool,
}

/// Where in the words of [`read_env_argv`] a wrapper's number stands, and
/// whether it is an option's value (`nice -n 5`), not an operand (`timeout
/// 5`).
type Number = (usize, bool);

/// The wrappers that run nothing when an option with a path in it (`-x/bin/a`,
/// `--x=y/bin/a`) stands right before the command: they take no option there,
/// none with a value, or only a number. Any other one is taken to read it:
/// `xargs -I/a`, `time -o/a`, `exec -a/a`, `sandbox-exec -f/a`, and, as
/// measured on macOS, `stdbuf -o/a` and `caffeinate -t1/a`.
fn takes_no_path(b: &str) -> bool {
    matches!(
        b,
        "nohup"
            | "builtin"
            | "command"
            | "busybox"
            | "toybox"
            | "setsid"
            | "unbuffer"
            | "nice"
            | "ionice"
            | "arch"
            // (behind their operand)
            | "timeout"
            | "chroot"
            | "chrt"
            | "taskset"
    )
}

/// Whether the variable at `k` is a wrapper's number and nothing runs when it
/// is empty or an option: what follows can't take the number's place
/// (`timeout ${T} make`, `nice -n ${N} make`). `timeout ${T} KILL 5 x` runs
/// `x` when the variable is `-s`.
fn stops_without_its_number(out: &[String], numbers: &[Number], k: usize) -> bool {
    // (they are in the order of the words)
    let Ok(at) = numbers.binary_search_by_key(&k, |n| n.0) else {
        return false;
    };
    let value = numbers[at].1;
    // (`xargs -n -P`: the `-P` is the value, and no number)
    let letter = |w: &str| {
        w.strip_prefix('-')
            .is_some_and(|w| w.starts_with(|c: char| c.is_ascii_alphabetic()))
    };
    let number = |k: usize| {
        out.get(k).is_some_and(|w| {
            may_be_number(w) && !(value && letter(w)) && !a_path_from_a_variable(w)
        })
    };
    let signal = |w: &String| names_a_signal(w) && !a_path_from_a_variable(w);
    !number(k + 1) && !(number(k + 2) && out.get(k + 1).is_some_and(signal))
}

/// Whether `w` is `${V}/x`: no number and no signal, whatever `V` is.
fn a_path_from_a_variable(w: &str) -> bool {
    w.starts_with(VAR) && w.contains('/')
}

/// Whether a wrapper may take `w` for its number (`timeout 5s x`, `nice -n
/// 5 x`), or for an option that comes before it. (C skips any blank before a
/// number, `isspace`: `timeout $'\n5' x` runs `x`.)
fn may_be_number(w: &str) -> bool {
    let w = w.trim_start_matches(|c| is_env_blank(c) || c == '+');
    let starts = |name: &str| w.get(..3).is_some_and(|s| s.eq_ignore_ascii_case(name));
    w.starts_with(|c: char| c.is_ascii_digit() || matches!(c, '-' | '.' | VAR | VAR_AGAIN))
        || starts("inf")
        || starts("nan")
}

/// Whether `timeout -s` takes `w` (in any case, with or without `SIG`).
fn names_a_signal(w: &str) -> bool {
    const SIGNALS: [&str; 38] = [
        "HUP", "INT", "QUIT", "ILL", "TRAP", "ABRT", "IOT", "BUS", "FPE", "KILL", "USR1", "SEGV",
        "USR2", "PIPE", "ALRM", "TERM", "STKFLT", "CHLD", "CLD", "CONT", "STOP", "TSTP", "TTIN",
        "TTOU", "URG", "XCPU", "XFSZ", "VTALRM", "PROF", "WINCH", "IO", "POLL", "PWR", "SYS",
        "EMT", "INFO", "EXIT", "LOST",
    ];
    let name = match w.get(..3) {
        Some(sig) if sig.eq_ignore_ascii_case("SIG") => &w[3..],
        _ => w,
    };
    // (`RTMIN+1`)
    let real_time = name
        .get(..5)
        .is_some_and(|n| ["RTMIN", "RTMAX"].iter().any(|r| n.eq_ignore_ascii_case(r)));
    real_time || w.contains(VARS) || SIGNALS.iter().any(|s| name.eq_ignore_ascii_case(s))
}

/// Moves the options and operands of the wrapper `b` from `todo` to `out`,
/// for [`read_env_argv`]. How many words behind them may still be the
/// wrapper's, or `None` when no command follows (`flock l -c '…'`, `taskset
/// -p 1`). `numbers`: where in `out` a number of the wrapper's stands.
fn pass_wrapper(
    b: &str,
    todo: &mut Vec<String>,
    out: &mut Vec<String>,
    numbers: &mut Vec<Number>,
    depth: u8,
    cache: &mut LexCache,
    m: &mut ComputeBudget,
) -> Option<usize> {
    let o = match b {
        "busybox" | "toybox" => return Some(0),
        "arch" => NO_OPTS,
        // (a reserved word has no options)
        _ => match wrapper_opts(b) {
            Some(o) => o,
            None => return Some(0),
        },
    };
    let mut operand = matches!(
        b,
        "timeout" | "chrt" | "taskset" | "chroot" | "flock" | "script"
    );
    let mut maybe = 0usize;
    macro_rules! pass {
        () => {
            if let Some(w) = todo.pop()
                && push_grown(out, w, m)
            {
                return None;
            }
        };
    }
    loop {
        let Some(w) = todo.last() else {
            return Some(maybe);
        };
        if spent(m, w.len().saturating_mul(2)) {
            return None;
        }
        let ends = w == "--";
        if ends {
            pass!();
        }
        if ends || !is_option(w_of(todo)) {
            let runs = program_of(w_of(todo), depth, cache, m);
            let runs = runs == "find" || unwraps(&runs);
            // (`script CMD…`: read from FILE on too, as `dev` does)
            if runs && (maybe > 0 || b == "script") {
                return Some(maybe + usize::from(operand));
            }
            if !operand {
                // an option's value, when more options follow it
                let more = todo.len() > 1 && is_option(&todo[todo.len() - 2]);
                // (`nice -n ${N} ${V}/java -jar x`: `nice` takes no path)
                let command = b == "nice" && a_path_from_a_variable(w_of(todo));
                if maybe == 0 || runs || ends || !more || command {
                    return Some(maybe);
                }
                maybe -= 1;
                pass!();
                continue;
            }
            operand = false;
            maybe += usize::from(vanishes(w_of(todo)));
            if b == "timeout" && !grow(numbers, m) {
                numbers.push((out.len(), false));
            }
            pass!();
            // `flock` and `script` may have options behind FILE too
            if ends || !matches!(b, "flock" | "script") {
                return Some(maybe);
            }
            continue;
        }
        let w = w_of(todo);
        if matches!(b, "chrt" | "taskset")
            && ((!w.starts_with("--") && w.contains('p')) || w == "--pid")
        {
            return None;
        }
        let next = todo.len().checked_sub(2).map(|k| todo[k].as_str());
        let read = if b == "arch" {
            match w {
                "-arch" | "-e" | "-d" => Opt::Words(2),
                "-c" | "-h" | "-32" | "-64" | "-x86_64" | "-arm64" | "-arm64e" | "-i386"
                | "-x86_64h" => Opt::Words(1),
                _ => Opt::Unknown,
            }
        } else {
            let shell_c = matches!(b, "flock" | "script");
            let mut pair = vec![own(w, m)];
            pair.extend(next.map(|n| own(n, m)));
            read_opt(&pair, 0, &o, shell_c, m)
        };
        // where the option's own letters end
        let before = w.split(VARS).next().unwrap_or("");
        let number = match b {
            "nice" => true,
            "xargs" => !w.starts_with("--") && before.ends_with(['n', 'P', 'L', 's']),
            _ => false,
        };
        let filled = w.contains(VARS) && !before.contains('=');
        let no_value = w.contains('=');
        match read {
            Opt::Shell(_) => return None,
            Opt::Words(n) => {
                if number && !grow(numbers, m) {
                    numbers.push((out.len() + n - 1, n > 1));
                }
                maybe += usize::from(filled || (n > 1 && next.is_some_and(vanishes)));
                pass!();
                if n > 1 {
                    pass!();
                }
            }
            // the rest of it is the operand, or the next word is
            Opt::Split(_) => {
                maybe += usize::from(std::mem::take(&mut operand));
                pass!();
            }
            Opt::Unknown | Opt::Either => {
                maybe += usize::from(!no_value && next.is_some_and(|n| !is_option(n)));
                pass!();
            }
        }
    }
}

/// The next word of [`read_env_argv`]'s `todo`; none is an empty one.
fn w_of(todo: &[String]) -> &str {
    todo.last().map_or("", String::as_str)
}

/// Adds the words to `left_out`, once.
fn note_left_out(
    left_out: &mut Vec<UnboundedUnknown>,
    words: Vec<String>,
    piped: bool,
    m: &mut ComputeBudget,
) {
    let entry = UnboundedUnknown { words, piped };
    let compared = left_out.len().saturating_mul(strings_bytes(&entry.words));
    if !spent(m, compared) && !left_out.contains(&entry) && !grow(left_out, m) {
        left_out.push(entry);
    }
}

/// How much of `w`, a text that `env` splits into itself, is `-S`s glued one
/// to the other (`-S-iS--split=…`): what follows them is split into itself
/// too, so they are read here in one go, not a copy of the rest for each.
/// And whether an option no build knows is among them (`doubt`: any letter
/// may be one, as in [`read_env_options`]).
fn glued_splits(w: &str, doubt: bool) -> (usize, bool) {
    let (mut at, mut unknown) = (0, false);
    loop {
        let rest = &w[at..];
        let next = if rest.starts_with("--") {
            // (the name is ASCII when it matches)
            let name = rest.bytes().take(16).position(|b| b == b'=');
            name.filter(|n| *n > 2 && "--split-string".starts_with(&rest[..*n]))
        } else if rest.starts_with('-') {
            // (not over a second `-`: [`dash_is_a_flag`])
            let ends = |c: char| c == 'S' || VARS.contains(&c) || (!doubt && "-uCPaLU".contains(c));
            let end = rest.char_indices().skip(1).find(|(_, c)| ends(*c));
            end.filter(|(_, c)| *c == 'S').map(|(n, _)| n)
        } else {
            None
        };
        let Some(n) = next else { break };
        if at + n + 1 == w.len() {
            break;
        }
        unknown |= !rest.starts_with("--") && rest[1..n].contains(|c| !"i0v".contains(c));
        at += n + 1;
    }
    (at, unknown)
}

/// The letters of `env`'s options that take no value, and the `-` that only
/// some builds take for one.
const FLAGS: [char; 4] = ['i', '0', 'v', '-'];

/// Whether `w` is a cluster with a `-` among its flags for macOS and FreeBSD
/// (`---`, `--iSx`, `-i-C/`; as measured on macOS). GNU's knows no such flag:
/// the word is an error there, if it is no long option (`--unset`).
fn dash_is_a_flag(w: &str) -> bool {
    let Some(cluster) = w.strip_prefix('-').filter(|c| *c != "-") else {
        return false;
    };
    let rest = cluster.trim_start_matches(FLAGS);
    cluster[..cluster.len() - rest.len()].contains('-')
        && (rest.is_empty() || rest.starts_with(|c| "SuCPLU".contains(c) || VARS.contains(&c)))
}

/// Whether the words behind `w` are read otherwise when a `-u` before it takes
/// it for its value. Not a plain word, the command without the `-u`: `${A}
/// make sudo id` passes like the shell's `$A make sudo id` (D-P019).
fn may_be_taken(w: &str, depth: u8, cache: &mut LexCache, m: &mut ComputeBudget) -> bool {
    w.is_empty()
        || w.starts_with('-')
        || w.contains('=')
        || w.contains(VARS)
        || unwraps(&program_of(w, depth, cache, m))
}

/// The options and assignments of an `env`, for [`read_env_argv`]: takes
/// them off `todo` (its next word last), and leaves the command there. What
/// `dev` needs of them goes to `out` as it reads them: the options but its
/// flags, and the assignments under a plain name. Whether an unknown
/// variable may change the command.
fn read_env_options(
    todo: &mut Vec<String>,
    out: &mut Vec<String>,
    state: &mut EnvState,
    depth: u8,
    cache: &mut LexCache,
    m: &mut ComputeBudget,
) -> bool {
    let unset = cache.env != EnvRead::Kept;
    let mut opaque = false;
    let mut ended = false;
    let mut assigned = false;
    // behind a lone `-`: only macOS reads options there
    let mut dashed = false;
    let mut doubt = false;
    // Not in the `Kept` reading: an option was read that no build gets past
    // (`-u ${NAME} rm -rf …`), so nothing behind it runs, and with `NAME` set
    // it is all another command's words: only a variable inside a name asks.
    let mut stopped = false;
    // A word with an unknown variable in front was in the command's place. As
    // an assignment (`${A}/x` with `X=`) it ends the options, so an option
    // with a `=` behind it is an assignment too, and so on.
    let mut reads_on = false;
    let mut equals;
    // an `--unset NAME` of this `env` was read as GNU's reads it
    let mut two_words = false;
    // the next word is a text that was split into itself
    let mut as_split = false;
    macro_rules! emit {
        ($w:expr) => {{
            let w = show_vars($w, unset, m);
            if grow(out, m) {
                return opaque;
            }
            out.push(w);
        }};
    }
    // every word from here on may be the command: `dev` tries each word
    // behind an unknown option (`-Z`)
    macro_rules! doubt {
        () => {
            if !std::mem::replace(&mut doubt, true) {
                opaque |= !unset;
                emit!("-Z".to_string());
            }
        };
    }
    // the same for an option that no build knows (not behind a lone `-`,
    // where it is the command for GNU's)
    macro_rules! unknown {
        ($word:expr) => {
            if dashed {
                doubt!();
            } else if !std::mem::replace(&mut doubt, true) {
                cache.env_unknown = true;
                stopped = unset && !reads_on;
                emit!($word);
            }
        };
    }
    // one more word that may be read two ways: from the second on, the two
    // readings don't tell them apart (issue 109, round 1)
    macro_rules! moves {
        () => {
            if std::mem::replace(&mut state.moved, true) {
                doubt!();
            }
        };
    }
    // the next word, as the text of a `-S`: a variable in it is split again
    macro_rules! text {
        () => {{
            opaque |= todo.last().is_some_and(|v| v.contains(VARS));
            value!()
        }};
    }
    // the next word, as an option's value: an unset variable alone is none
    macro_rules! value {
        () => {
            loop {
                let Some(v) = todo.pop() else { break None };
                if spent(m, v.len().saturating_mul(2)) {
                    break None;
                }
                if !v.contains(VARS) {
                    break Some(v);
                }
                opaque |= v.contains(VAR_AGAIN);
                if vanishes(&v) {
                    moves!();
                    if unset && doubt {
                        // (the next word stays to be read on its own)
                        break None;
                    }
                }
                if !unset {
                    break Some(v);
                }
                let v = show_vars(v, true, m);
                if !v.is_empty() {
                    break Some(v);
                }
            }
        };
    }
    // the words of a text, to be read next
    macro_rules! put {
        ($words:expr) => {
            for w in $words.into_iter().rev() {
                cache.env_vars |= w.contains(VARS);
                if push_grown(todo, w, m) {
                    return opaque;
                }
            }
        };
    }
    macro_rules! split {
        ($text:expr) => {{
            let text: String = $text;
            state.split = true;
            let folders = std::mem::take(&mut state.folders);
            let (words, unclear) = split_env_text(&text, folders, state.runs, m);
            opaque |= unclear || older_gnu_differs(&text, &words, folders, state.runs, m);
            // (`--split-string=make sudo id`: `sudo` runs if the option is
            // an assignment)
            if two_words || (reads_on && equals) {
                doubt!();
            }
            as_split = matches!(&words[..], [one] if *one == text);
            put!(words);
        }};
    }
    while let Some(mut w) = todo.pop() {
        if spent(m, w.len().saturating_mul(3)) {
            return opaque;
        }
        // (a variable may hold the `=`)
        equals = w.contains('=') || w.contains(VARS);
        reads_on &= equals;
        if std::mem::take(&mut as_split) && (doubt || !ended) {
            let (at, unknown) = glued_splits(&w, doubt);
            w.drain(..at);
            if unknown {
                unknown!("-Z".to_string());
            }
        }
        if w.contains(VARS) {
            // where the variable stands, and what is surely before it
            let before = w.split(VARS).next().unwrap_or("");
            let option = !ended && before.starts_with('-');
            let assigns = !option && before.contains('=');
            let long = before.starts_with("--");
            let value = match before.strip_prefix("--") {
                // (`--unset=${X}`; any other name is doubted below)
                Some(long) => long.contains('='),
                None => before.contains(['u', 'C', 'P', 'a', 'S', 'L', 'U']),
            };
            // (`-S${X}`, `--split=${X}`: a text)
            let text = before.starts_with("--s") || (!long && before.contains('S'));
            // (`make -j${J}` with `make` taken for a value: `-j` stops it,
            // whatever `J` is. As a value itself, or as an assignment, it
            // hides nothing either: `reads_on`.)
            let stops = unset
                && !long
                && before
                    .trim_start_matches(FLAGS)
                    .starts_with(|c| !"SuCPaLU".contains(c));
            opaque |= match (doubt, option) {
                (true, _) if stopped => !is_option(&w) && unknown_command_asks(&w),
                (true, _) => asks_in_doubt(&w),
                (_, true) => !stops && (w.contains(VAR_AGAIN) || !value || text),
                // `A=1 ${MAKE} -j${J}`: an argument of `${MAKE}`. Without that
                // one it names no blocked command, and as an assignment it
                // hides none: every word behind it is in doubt (`moves!`).
                _ if ended && reads_on && w.starts_with('-') && !w.contains('/') => {
                    w.contains(VAR_AGAIN)
                }
                // in the place of the command
                _ => unknown_command_asks(&w),
            };
            if option && !doubt {
                // `-u${X}`: the next word is its value when `X` is unset
                if !long && !stops && vanishes(&w[before.len()..]) {
                    moves!();
                }
            } else if !assigns && !doubt {
                // gone, or an assignment when the variable has a `=`
                // (`/opt/${V}/node`): what follows is the command then. The
                // `Kept` reading takes it for the command.
                let passed = unset && !var_fills_a_name(&w);
                if passed || state.moved {
                    moves!();
                }
                if passed && !doubt {
                    let next = todo.last().filter(|_| !ended && vanishes(&w));
                    if next.is_some_and(|v| may_be_taken(v, depth, cache, m)) {
                        cache.env_takes = true;
                        if cache.env == EnvRead::Taken {
                            todo.pop();
                            continue;
                        }
                    }
                    reads_on = true;
                    continue;
                }
            }
        }
        if w.contains(VARS) && unset {
            w = match doubt {
                true => empty_vars(w, m),
                false => show_vars(w, true, m),
            };
            if w.is_empty() {
                continue;
            }
        }
        // two builds read it as two things, and `dev` as neither
        let differs = (doubt || !ended)
            && dash_is_a_flag(&w)
            && match env_long(&w, m).as_deref() {
                None => true,
                // `--unset NAME` is one word for macOS (`-u` with `nset`), so
                // `NAME` is the next option or the command there. Told apart
                // only in a text, or before one of the same `env`. Any other
                // line is read as on `dev` (issue 134), so `sudo` is missed in
                // `env --unset sudo id` and `env --unset sudo env -S 'x y'`.
                Some("--unset") if w != "--u" => {
                    two_words = true;
                    state.split || (state.texts && w_of(todo).starts_with('-'))
                }
                Some(_) => false,
            };
        if doubt {
            // (but for `--user`: `-u` hides no word, and moves no folder)
            let unsets = || w.trim_start_matches(FLAGS).starts_with('u');
            opaque |= unset && differs && !unsets();
            // where the text starts that `env` would split, if it is `env`'s
            let text_at = if w.starts_with("--") {
                env_long(&w, m)
                    .filter(|full| full.starts_with("--split-string"))
                    .map(|_| w.find('=').map_or(w.len(), |at| at + 1))
            } else if is_option(&w) {
                // (any letter before it may be a flag)
                w.find(|c| c == 'S' || VARS.contains(&c))
                    .filter(|at| w[*at..].starts_with('S'))
                    .map(|at| at + 1)
            } else {
                None
            };
            let Some(at) = text_at else {
                emit!(w);
                continue;
            };
            let in_next = at == w.len() && !w.ends_with('=');
            let text = match in_next {
                true => w_of(todo),
                false => &w[at..],
            };
            // (where the shell's part isn't clear, the `Kept` reading asks)
            let folders = std::mem::take(&mut state.folders);
            let (words, _) = split_env_text(text, folders, state.runs, m);
            let same = matches!(&words[..], [one] if one == text);
            // Split or not, a plain word is the same. (`-Sx`: `dev` tries
            // the `x` too, with all that follows. Not `-S-S 'a b'`: the
            // second one splits the next word.)
            let plain = text.is_empty() || (same && (in_next || !text.starts_with('-')));
            opaque |= unset && !plain;
            if plain || unset {
                emit!(w);
                continue;
            }
            if in_next {
                todo.pop();
            }
            as_split = same;
            put!(words);
            continue;
        }
        if w == "-" && !assigned {
            dashed = true;
            continue;
        }
        let assigns = dashed && !ended && w.starts_with('-') && w.contains('=');
        // (an assignment for GNU's, an option on macOS)
        if differs || (assigns && (!w.starts_with("--") || dash_is_a_flag(&w))) {
            doubt!();
            todo.push(w);
            continue;
        }
        ended |= assigns;
        if !ended && w == "--" {
            ended = true;
            continue;
        }
        if !ended && w.starts_with("--") {
            let full = env_long(&w, m);
            let (name, val) = match full.as_deref().and_then(|f| f.split_once('=')) {
                Some((n, v)) => (n, Some(v)),
                None => (full.as_deref().unwrap_or(""), None),
            };
            match (name, val) {
                ("--split-string", Some(v)) => split!(own(v, m)),
                ("--split-string", None) => {
                    if let Some(v) = text!() {
                        split!(v);
                    }
                }
                ("--unset" | "--chdir" | "--argv0", None) => {
                    let name = own(name, m);
                    let v = value!();
                    if v.is_some() || doubt {
                        emit!(name);
                    }
                    if let Some(v) = v {
                        emit!(v);
                    }
                }
                ("--unset" | "--chdir" | "--argv0", Some(_))
                | ("--block-signal" | "--default-signal" | "--ignore-signal", _) => {
                    emit!(full.unwrap_or_default());
                }
                (n, None) if !n.is_empty() => {}
                // no build knows it: read again, in doubt
                _ => {
                    unknown!("-Z".to_string());
                    todo.push(w);
                }
            }
            continue;
        }
        if !ended && is_option(&w) {
            // the first letter that takes a value, or a variable
            let at = w
                .find(|c| "SuCPaLU".contains(c) || VARS.contains(&c))
                .unwrap_or(w.len());
            if w[1..at].contains(|c| !"i0v".contains(c)) {
                if at == w.len() && !dashed {
                    // (`dev` doesn't know it either, so no other `-Z` takes
                    // one of the places `dev` has for words)
                    unknown!(w);
                } else {
                    unknown!("-Z".to_string());
                    todo.push(w);
                }
                continue;
            }
            // (a variable is noted above)
            let Some(letter) = w[at..].chars().next().filter(|c| !VARS.contains(c)) else {
                continue;
            };
            let glued = (at + 1 < w.len()).then(|| own(&w[at + 1..], m));
            if letter == 'S' {
                let text = if glued.is_some() { glued } else { text!() };
                if let Some(text) = text {
                    split!(text);
                }
                continue;
            }
            let v = if glued.is_some() { glued } else { value!() };
            // (`dev` doesn't know `-L` and `-U`)
            if doubt || (v.is_some() && !matches!(letter, 'L' | 'U')) {
                emit!(format!("-{letter}"));
                if let Some(v) = v {
                    emit!(v);
                }
            }
            continue;
        }
        if let Some((name, val)) = w.split_once('=') {
            ended = true;
            assigned = true;
            if is_name(name) {
                emit!(w);
            } else {
                if spent_alloc(m, w.len() + 2) {
                    return opaque;
                }
                let name = name.replace(|c: char| !c.is_ascii_alphanumeric(), "_");
                emit!(format!("_{name}={val}"));
            }
            continue;
        }
        // the command
        if w.starts_with('-') {
            emit!("--".to_string());
        }
        if w.contains(VARS) && spent_alloc(m, w.len()) {
            return opaque;
        }
        todo.push(w);
        return opaque;
    }
    opaque
}

/// D-218 (rev 4 §2, "A directory change always asks"): whether any of
/// `units` changes directory, read on each unit's words as written
/// (`seg.argv`), so every text `dev`'s lexer read counts: the line, a
/// subshell, a substitution, an `eval`/`source` payload, a `-c` script, a
/// `find -exec` command, and the `cd D && …` payload it writes for `env -C
/// D`. Charged first (§8); a spent budget answers false, and the call
/// asks anyway (Exhausted).
///
/// D-220 (Neon round 25, finding 3): D-219's token scan also reads every
/// word of every unit, its words as written (`seg.argv`), as unwrapped
/// (`eff`) and in its other readings (`alt`), and its assignments, with
/// `env` and a `-C` form counted across the units. So a payload `dev`
/// decodes (`printf`, `echo -e`) behind a prefix the reading above misses
/// (`time -p`, `function`, `FOO+=1`) counts. Each word is charged before
/// it is read.
pub(super) fn changes_dir(units: &[Unit], m: &mut ComputeBudget) -> bool {
    // one look per unit, an empty one included (Neon round 24, finding 5)
    if spent(m, units.len() + 1) {
        return false;
    }
    if units.iter().any(|u| argv_changes_dir(&u.seg.argv, m)) {
        return true;
    }
    let mut scan = DirScan::new();
    for u in units {
        let words = u
            .seg
            .argv
            .iter()
            .chain(&u.eff)
            .chain(u.alt.iter().flatten())
            .map(String::as_str)
            .chain(
                u.seg
                    .assignments
                    .iter()
                    .flat_map(|(k, v)| [k.as_str(), v.as_str()]),
            );
        for w in words {
            if !scan.feed_charged(w, m) {
                return false;
            }
        }
    }
    scan.done()
}

/// D-218 on a raw text `dev`'s lexer left without units (an expansion it
/// couldn't bound): it errs toward Ask, so any word of the text that names
/// a directory change (`cd`, `chdir`, `pushd`, `popd`, as a path's last
/// component too) or an `env` beside a `-…C…`/`--ch…` option counts.
/// Charged first (§8).
pub(super) fn raw_changes_dir(text: &str, m: &mut ComputeBudget) -> bool {
    if spent(m, 2 * text.len() + 1) {
        return false;
    }
    let word = |c: char| !(c.is_ascii_alphanumeric() || c == '_' || c == '-');
    let mut env = false;
    let mut chdir_opt = false;
    for t in text.split(word).filter(|t| !t.is_empty()) {
        if ["cd", "chdir", "pushd", "popd"]
            .iter()
            .any(|n| t.eq_ignore_ascii_case(n))
        {
            return true;
        }
        env |= t.eq_ignore_ascii_case("env");
        chdir_opt |= t.starts_with("--ch")
            || (!t.starts_with("--") && t.starts_with('-') && t.contains('C'));
    }
    // and D-219's token scan (D-220: a backslash-newline joined, CR-19's
    // folds), charged first
    (env && chdir_opt) || super::super::dir_scan::changes_dir_charged(text, m).unwrap_or(false)
}

/// D-218 on one command's words: its command word, past leading
/// assignments, reserved words (and zsh's `-`, `noglob`, `nocorrect`) and
/// `builtin`, `command`, `exec` or `time` with their options (D-205), is
/// `cd`, `chdir`, `pushd` or `popd` (folded as CR-19, `base`; the three
/// wrappers only as written); or it is
/// `env` with `-C`/`--chdir` among its options. `command -v cd` (`v`/`V`)
/// queries, and runs nothing. Each word is charged before it is read.
fn argv_changes_dir(argv: &[String], m: &mut ComputeBudget) -> bool {
    let mut i = 0;
    while let Some(w) = argv.get(i) {
        if spent(m, 2 * w.len() + 1) {
            return false;
        }
        if is_assignment_word(w) {
            i += 1;
            continue;
        }
        // `builtin`, `command` and `exec` as written: spelled otherwise
        // (`/usr/bin/command`, `COMMAND`) it is a program, which runs what
        // follows in a child (D-205)
        let name = match w.as_str() {
            "builtin" | "command" | "exec" => Cow::Borrowed(w.as_str()),
            _ => base(w, m),
        };
        match &*name {
            "cd" | "chdir" | "pushd" | "popd" => return true,
            "{" | "!" | "if" | "then" | "else" | "elif" | "while" | "until" | "do" | "-"
            | "noglob" | "nocorrect" | "coproc" | "time" => i += 1,
            "builtin" | "command" | "exec" if w.as_str() == &*name => {
                let exec = name == "exec";
                i += 1;
                while let Some(o) = argv.get(i) {
                    if spent(m, o.len() + 1) {
                        return false;
                    }
                    if o.len() < 2 || !o.starts_with('-') {
                        break;
                    }
                    i += 1;
                    if o == "--" {
                        break;
                    }
                    if !exec && o.contains(['v', 'V']) {
                        return false;
                    }
                    // `exec -a NAME`: the name is no command word
                    if exec && o.ends_with('a') {
                        i += 1;
                    }
                }
            }
            "env" => {
                for o in &argv[i + 1..] {
                    if spent(m, o.len() + 1) {
                        return false;
                    }
                    if o == "--" || !o.starts_with('-') {
                        break;
                    }
                    if let Some(long) = o.strip_prefix("--") {
                        let long = long.split('=').next().unwrap_or(long);
                        if !long.is_empty() && "chdir".starts_with(long) {
                            return true;
                        }
                    } else if o.contains('C') {
                        return true;
                    }
                }
                return false;
            }
            _ => return false,
        }
    }
    false
}

pub(super) const SHELLS: &[&str] = &[
    "sh", "bash", "zsh", "dash", "ksh", "fish", "ash", "csh", "tcsh", "mksh", "yash", "rbash",
    "posh", "elvish", "xonsh",
];

/// A shell by name, or by the variables that hold one (`$SHELL`, `$BASH`).
pub(super) fn is_shell(cmd: &str, m: &mut ComputeBudget) -> bool {
    SHELLS.contains(&&*base(cmd, m))
        || matches!(
            cmd,
            "$SHELL" | "${SHELL}" | "$BASH" | "${BASH}" | "$0" | "${0}"
        )
}

/// A shell by name, or a command word built at run time (`$SHELL`,
/// `s$(echo h)`, `` `which bash` ``, `s${E}h`), which may be one. Used where
/// text is handed to the command as a script (here-docs, `-c` payloads); a
/// pipe into `$PAGER` is not read as code unless it says `-s` or `-`.
pub(super) fn maybe_shell(cmd: &str, m: &mut ComputeBudget) -> bool {
    is_shell(cmd, m) || has_substitution_or_var(cmd, m)
}

fn has_substitution_or_var(w: &str, m: &mut ComputeBudget) -> bool {
    if spent(m, w.len()) {
        return false;
    }
    w.contains('$') || w.contains('`')
}

/// Commands that run a command named in their arguments somewhere else (a
/// host, a container, a namespace) and hand it their stdin.
pub(super) const COMMAND_RUNNERS: &[&str] = &[
    "ssh",
    "mosh",
    "autossh",
    "nsenter",
    "unshare",
    "docker",
    "podman",
    "nerdctl",
    "kubectl",
    "oc",
    "lxc",
    "incus",
    "machinectl",
    "systemd-run",
    "systemd-nspawn",
    "firejail",
    "bwrap",
    "flatpak-spawn",
    "toolbox",
    "distrobox",
    "distrobox-enter",
    "multipass",
    "vagrant",
    "limactl",
    "colima",
    "su",
    "runuser",
    "setpriv",
    "parallel",
];

/// A word holding a command substitution.
pub(super) fn has_command_substitution(w: &str, m: &mut ComputeBudget) -> bool {
    if spent(m, w.len()) {
        return false;
    }
    w.contains("$(") || w.contains('`')
}

/// The program a command word built by a command substitution names, when
/// it plainly names one (round 5, round 6 item 6): `$(brew --prefix)/bin/jq`
/// ends in a literal name, `$(which less)` (`command -v`, `type -p`,
/// `whence`) looks up a literal name, `$(echo node)` prints one word.
/// `None` when it may be anything (`s$(echo h)`, `$(x)/bin/$Y`, `$(x)/bin/s*`,
/// known output with a space that splits into more words): the caller then
/// reads it as a shell.
pub(super) fn substituted_program(w: &str, m: &mut ComputeBudget) -> Option<String> {
    let mut cache = LexCache::default();
    substituted_program_at(w, 0, &mut cache, m)
}

fn substituted_program_at(
    w: &str,
    depth: u8,
    cache: &mut LexCache,
    m: &mut ComputeBudget,
) -> Option<String> {
    if !has_command_substitution(w, m) || depth >= MAX_DEPTH {
        return None;
    }
    let bodies = find_substitutions(w, m);
    let mut outputs: Vec<String> = vec![];
    for body in &bodies {
        for t in output_texts(body, depth, cache, m) {
            if spent(m, t.len()) {
                return None;
            }
            let t = own(t.trim(), m);
            // output that splits into words picks the program itself
            if t.chars().any(char::is_whitespace) {
                return None;
            }
            outputs.push(t);
        }
    }
    if spent(m, w.len()) || spent_alloc(m, w.len()) {
        return None;
    }
    let unquoted: String = w.chars().filter(|c| !matches!(c, '"' | '\'')).collect();
    let literal_name = |n: &str| {
        !n.is_empty()
            && n.chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | '+' | '/'))
    };
    let last_of = |n: &str, m: &mut ComputeBudget| own(n.rsplit('/').next().unwrap_or(n), m);
    // `$(brew --prefix)/bin/jq`: a literal program after the last `/`
    if let Some((_, last)) = unquoted.rsplit_once('/')
        && !last.contains('\\')
        && literal_name(last)
        && !unquoted.ends_with(')')
        && !unquoted.ends_with('`')
    {
        return Some(own(last, m));
    }
    let whole = unquoted
        .strip_prefix("$(")
        .and_then(|r| r.strip_suffix(')'))
        .or_else(|| unquoted.strip_prefix('`').and_then(|r| r.strip_suffix('`')));
    if let Some(body) = whole
        && bodies.len() == 1
    {
        // `$(which less)`, `$(command -v jq)`, `` `type -p jq` ``
        let words: Vec<&str> = body.split_whitespace().collect();
        let name = match words.as_slice() {
            ["which" | "whence", n] => Some(*n),
            ["command", "-v" | "-V", n] => Some(*n),
            ["type", "-p" | "-P", n] => Some(*n),
            _ => None,
        };
        if let Some(n) = name {
            return literal_name(n).then(|| last_of(n, m));
        }
        // `$(echo node)`: one known word
        if let [one] = outputs.as_slice()
            && literal_name(one)
        {
            return Some(last_of(one, m));
        }
    }
    None
}

/// The names [`reads_stdin_as_script`] knows; it answers no for any other
/// (issue 48, `deny::stdin_is_data`).
pub(super) const STDIN_SCRIPTS: &[&str] = &[
    "at", "batch", "script", "chroot", "crontab", "make", "gmake",
];

/// Commands that run their standard input as a script of commands without
/// being a shell: `at`, `batch`, `crontab -`, `make -f -`, `script`.
pub(super) fn reads_stdin_as_script(eff: &[String], m: &mut ComputeBudget) -> bool {
    let Some(first) = eff.first() else {
        return false;
    };
    let args = &eff[1..];
    if spent(m, strings_bytes(args)) {
        return false;
    }
    let stdin = |w: &str| matches!(w, "-" | "/dev/stdin" | "/dev/fd/0");
    let name = base(first, m);
    if !STDIN_SCRIPTS.contains(&&*name) {
        return false;
    }
    match &*name {
        // with `-f FILE` the job comes from the file, but a body given on
        // stdin is still read as one (it costs nothing to check)
        "at" | "batch" => true,
        "script" => true,
        "chroot" => {
            // without a command, `chroot NEWROOT` starts a shell
            let mut operands = 0;
            let mut k = 0;
            while k < args.len() {
                let a = args[k].as_str();
                if matches!(a, "--userspec" | "--groups") {
                    k += 2;
                    continue;
                }
                if !a.starts_with('-') {
                    operands += 1;
                }
                k += 1;
            }
            operands <= 1
        }
        // `crontab [-u USER] [FILE]`: without a file (or with `-`) the
        // table comes from stdin; `-l`, `-r`, `-e` don't read one
        "crontab" => {
            let mut k = 0;
            let mut file = false;
            while k < args.len() {
                let a = args[k].as_str();
                if stdin(a) {
                    return true;
                }
                if let Some(flags) = a.strip_prefix('-') {
                    // letters up to `u`; after `u` the rest of the word (or
                    // the next word) is the user name (`-uroot`: round 5
                    // blocker 5)
                    let (before, user_next) = match flags.find('u') {
                        Some(p) => (&flags[..p], p + 1 == flags.len()),
                        None => (flags, false),
                    };
                    if before.contains(['l', 'r', 'e']) {
                        return false;
                    }
                    k += if user_next { 2 } else { 1 };
                    continue;
                }
                file = true;
                k += 1;
            }
            !file
        }
        "make" | "gmake" => args.iter().enumerate().any(|(i, a)| {
            let next_is_stdin = args.get(i + 1).is_some_and(|n| stdin(n));
            if let Some(v) = a
                .strip_prefix("--file=")
                .or_else(|| a.strip_prefix("--makefile="))
            {
                return stdin(v);
            }
            if matches!(a.as_str(), "--file" | "--makefile") {
                return next_is_stdin;
            }
            // `-f -`, `-f-`, `-sf -`, `-f/dev/stdin`
            if a.starts_with('-')
                && !a.starts_with("--")
                && let Some(k) = a.find('f')
            {
                let rest = &a[k + 1..];
                return if rest.is_empty() {
                    next_is_stdin
                } else {
                    stdin(rest)
                };
            }
            false
        }),
        _ => false,
    }
}

/// The commands of a crontab: each line without its five schedule fields
/// (or its `@reboot`-style word); variable lines and comments dropped.
fn crontab_commands(text: &str, m: &mut ComputeBudget) -> String {
    let mut out = String::new();
    // §8: each line is rescanned once per schedule field; charged as it is
    if spent(m, text.len().saturating_mul(6)) || spent_alloc(m, text.len() + 1) {
        return out;
    }
    for line in text.lines() {
        let l = line.trim_start();
        if l.is_empty() || l.starts_with('#') {
            continue;
        }
        let skip = if l.starts_with('@') { 1 } else { 5 };
        let mut rest = l;
        for _ in 0..skip {
            rest = rest.trim_start();
            match rest.find(char::is_whitespace) {
                Some(k) => rest = &rest[k..],
                None => rest = "",
            }
        }
        let first = l.split_whitespace().next().unwrap_or("");
        if !l.starts_with('@') && is_assignment_word(first) {
            continue;
        }
        out.push_str(rest.trim_start());
        out.push('\n');
    }
    out
}

/// Widths above this are not padded (a `%999999999s` must not allocate).
const MAX_PAD: usize = 256;

/// Decodes one backslash escape at `cs[i]` (just after the `\`), the way
/// `echo -e`, zsh's and dash's `echo`, `printf` formats and `%b` do.
/// `octal0`: octal is `\0NNN` (echo, `%b`) rather than `\NNN` (a format).
/// Returns the index after the escape, or `None` for `\c` (output stops).
pub(super) fn unescape_one(
    cs: &[char],
    i: usize,
    octal0: bool,
    out: &mut String,
    m: &mut ComputeBudget,
) -> Option<usize> {
    // at most nine chars read and two pushed
    if spent(m, 9) || spent_alloc(m, 8) {
        return None;
    }
    let Some(&c) = cs.get(i) else {
        out.push('\\');
        return Some(i);
    };
    let hex = |from: usize, max: usize| -> (u32, usize) {
        let mut v = 0u32;
        let mut n = 0;
        while n < max
            && let Some(d) = cs.get(from + n).and_then(|c| c.to_digit(16))
        {
            v = v.saturating_mul(16).saturating_add(d);
            n += 1;
        }
        (v, n)
    };
    let octal = |from: usize, max: usize| -> (u32, usize) {
        let mut v = 0u32;
        let mut n = 0;
        while n < max
            && let Some(d) = cs.get(from + n).and_then(|c| c.to_digit(8))
        {
            v = v * 8 + d;
            n += 1;
        }
        (v, n)
    };
    let mut push_code = |v: u32| {
        if let Some(ch) = char::from_u32(v & 0x10ffff) {
            out.push(ch);
        }
    };
    let simple = match c {
        'a' => Some('\x07'),
        'b' => Some('\x08'),
        'e' | 'E' => Some('\x1b'),
        'f' => Some('\x0c'),
        'n' => Some('\n'),
        'r' => Some('\r'),
        't' => Some('\t'),
        'v' => Some('\x0b'),
        '\\' | '\'' | '"' | '?' => Some(c),
        _ => None,
    };
    if let Some(ch) = simple {
        out.push(ch);
        return Some(i + 1);
    }
    match c {
        'c' => None,
        'x' | 'u' | 'U' => {
            let max = match c {
                'x' => 2,
                'u' => 4,
                _ => 8,
            };
            let (v, n) = hex(i + 1, max);
            if n == 0 {
                out.push('\\');
                out.push(c);
            } else {
                push_code(v);
            }
            Some(i + 1 + n)
        }
        '0' if octal0 => {
            let (v, n) = octal(i + 1, 3);
            push_code(v);
            Some(i + 1 + n)
        }
        '0'..='7' if !octal0 => {
            let (v, n) = octal(i, 3);
            push_code(v);
            Some(i + n)
        }
        _ => {
            out.push('\\');
            out.push(c);
            Some(i + 1)
        }
    }
}

/// `s` with every escape decoded; `false` when a `\c` stopped the output.
pub(super) fn unescape_to(s: &str, octal0: bool, out: &mut String, m: &mut ComputeBudget) -> bool {
    if spent(m, s.len()) || spent_alloc(m, s.len().saturating_mul(4)) {
        return false;
    }
    let cs: Vec<char> = s.chars().collect();
    let mut i = 0;
    while i < cs.len() {
        if spent(m, 1) || spent_alloc(m, 4) {
            return false;
        }
        if cs[i] == '\\' {
            match unescape_one(&cs, i + 1, octal0, out, m) {
                Some(n) => i = n,
                None => return false,
            }
        } else {
            out.push(cs[i]);
            i += 1;
        }
    }
    true
}

/// What `printf FORMAT ARGS…` prints: the format is reused while arguments
/// remain; a conversion with no argument left prints nothing (or `0`);
/// width, precision (`*` takes an argument), `%c` and `%b` are applied.
pub(super) fn format_printf(
    fmt: &str,
    args: &[String],
    b_octal0: bool,
    m: &mut ComputeBudget,
) -> String {
    let mut out = String::new();
    if spent(m, fmt.len()) || spent_alloc(m, fmt.len().saturating_mul(4)) {
        return out;
    }
    let cs: Vec<char> = fmt.chars().collect();
    let mut idx = 0usize;
    let mut used_positional = false;
    loop {
        let before = idx;
        let mut i = 0;
        while i < cs.len() {
            if spent(m, 1) || spent_alloc(m, 4) {
                return out;
            }
            let c = cs[i];
            if c == '\\' {
                match unescape_one(&cs, i + 1, false, &mut out, m) {
                    Some(n) => i = n,
                    None => return out,
                }
                continue;
            }
            if c != '%' {
                out.push(c);
                i += 1;
                continue;
            }
            i += 1;
            if cs.get(i) == Some(&'%') {
                out.push('%');
                i += 1;
                continue;
            }
            // `%2$s`: an argument named by number (zsh, ksh, BSD); the
            // format is then not reused (re-review blocker 5)
            let mut digits = 0;
            while cs.get(i + digits).is_some_and(|c| c.is_ascii_digit()) {
                if spent(m, 1) {
                    return out;
                }
                digits += 1;
            }
            let positional: Option<usize> = (digits > 0 && cs.get(i + digits) == Some(&'$'))
                .then(|| cs[i..i + digits].iter().collect::<String>().parse().ok())
                .flatten();
            if positional.is_some() {
                i += digits + 1;
                used_positional = true;
            }
            let mut next_arg = || {
                if let Some(n) = positional {
                    return n.checked_sub(1).and_then(|k| args.get(k)).cloned();
                }
                let a = args.get(idx).cloned();
                if a.is_some() {
                    idx += 1;
                }
                a
            };
            let mut left = false;
            while let Some(&f) = cs.get(i) {
                if matches!(f, '-' | '+' | ' ' | '#' | '0' | '\'') {
                    if spent(m, 1) {
                        return out;
                    }
                    left |= f == '-';
                    i += 1;
                } else {
                    break;
                }
            }
            // a number is at most the rest of the format; charged up front
            if spent(m, cs.len().saturating_sub(i).saturating_mul(2)) {
                return out;
            }
            let number = |i: &mut usize, next_arg: &mut dyn FnMut() -> Option<String>| {
                if cs.get(*i) == Some(&'*') {
                    *i += 1;
                    let v: i64 = next_arg().and_then(|a| a.trim().parse().ok()).unwrap_or(0);
                    return Some(v);
                }
                let mut v: Option<i64> = None;
                while let Some(d) = cs.get(*i).and_then(|c| c.to_digit(10)) {
                    v = Some(
                        v.unwrap_or(0)
                            .saturating_mul(10)
                            .saturating_add(i64::from(d)),
                    );
                    *i += 1;
                }
                v
            };
            // the arguments a conversion may copy (`*` width and precision,
            // and the converted one)
            let arg_bytes = args.iter().map(String::len).max().unwrap_or(0);
            if spent_alloc(m, arg_bytes.saturating_mul(3)) {
                return out;
            }
            let width = number(&mut i, &mut next_arg);
            let precision = if cs.get(i) == Some(&'.') {
                i += 1;
                Some(number(&mut i, &mut next_arg).unwrap_or(0))
            } else {
                None
            };
            while matches!(cs.get(i), Some('h' | 'l' | 'L' | 'q' | 'j' | 'z' | 't')) {
                if spent(m, 1) {
                    return out;
                }
                i += 1;
            }
            let conv = cs.get(i).copied();
            i += 1;
            let arg = next_arg();
            let arg_len = arg.as_deref().map_or(1, str::len);
            if spent(m, arg_len)
                || spent_alloc(m, arg_len.saturating_mul(4).saturating_add(MAX_PAD))
            {
                return out;
            }
            let mut piece = String::new();
            let mut stop = false;
            match conv {
                Some('s') => piece.push_str(arg.as_deref().unwrap_or("")),
                Some('b') => {
                    stop = !unescape_to(arg.as_deref().unwrap_or(""), b_octal0, &mut piece, m);
                }
                Some('c') => piece.extend(arg.as_deref().unwrap_or("").chars().next()),
                Some(_) => piece.push_str(arg.as_deref().unwrap_or("0")),
                None => {}
            }
            if let (Some(p), Some('s' | 'b')) = (precision, conv) {
                if spent(m, piece.len()) || spent_alloc(m, piece.len()) {
                    return out;
                }
                piece = piece.chars().take(p.max(0) as usize).collect();
            }
            if let Some(w) = width {
                let (w, left) = (w.unsigned_abs() as usize, left || w < 0);
                if spent(m, piece.len()) {
                    return out;
                }
                let n = piece.chars().count();
                if w > n && w <= MAX_PAD {
                    if spent_alloc(m, piece.len() + 2 * w) {
                        return out;
                    }
                    let pad = " ".repeat(w - n);
                    piece = if left { piece + &pad } else { pad + &piece };
                }
            }
            if spent(m, piece.len()) || spent_alloc(m, piece.len()) {
                return out;
            }
            out.push_str(&piece);
            if stop {
                return out;
            }
        }
        if idx == before || idx >= args.len() || used_positional {
            break;
        }
    }
    out
}

/// The text `echo`, `printf` or `yes` writes, in every reading a shell might
/// give it (escapes decoded or not, either octal form). Nothing for other
/// commands.
pub(super) fn echo_printf_texts(eff: &[String], texts: &mut Vec<String>, m: &mut ComputeBudget) {
    let Some(first) = eff.first() else {
        return;
    };
    match &*base(first, m) {
        "echo" => {
            let mut j = 1;
            while j < eff.len() {
                let w = eff[j].as_str();
                if spent(m, w.len()) {
                    return;
                }
                if w.starts_with('-')
                    && w.len() > 1
                    && w[1..].chars().all(|c| matches!(c, 'n' | 'e' | 'E'))
                {
                    j += 1;
                } else {
                    break;
                }
            }
            if j < eff.len() {
                let bytes = strings_bytes(&eff[j..]);
                if spent_alloc(m, bytes) {
                    return;
                }
                let joined = eff[j..].join(" ");
                for octal0 in [true, false] {
                    let mut unesc = String::new();
                    unescape_to(&joined, octal0, &mut unesc, m);
                    if spent(m, joined.len()) {
                        return;
                    }
                    if unesc != joined {
                        texts.push(unesc);
                    }
                }
                texts.push(joined);
            }
        }
        "printf" => {
            let mut j = 1;
            while j < eff.len() {
                if spent(m, 1) {
                    return;
                }
                let w = eff[j].as_str();
                if w == "--" {
                    j += 1;
                    break;
                } else if w == "-v" {
                    j += 2;
                } else {
                    break;
                }
            }
            if j < eff.len() {
                let rest = &eff[j..];
                for b_octal0 in [true, false] {
                    let t = format_printf(&rest[0], &rest[1..], b_octal0, m);
                    texts.push(t);
                }
                if rest.len() > 1 {
                    if spent_alloc(m, strings_bytes(&rest[1..])) {
                        return;
                    }
                    texts.push(rest[1..].join(" "));
                }
            }
        }
        "yes" => {
            let t = if eff.len() > 1 {
                if spent_alloc(m, strings_bytes(&eff[1..])) {
                    return;
                }
                eff[1..].join(" ")
            } else {
                "y".to_string()
            };
            texts.push(t);
        }
        _ => {}
    }
}

/// What the commands in `body` write to stdout, as far as the engine can read
/// it (`echo`, `printf`, `yes`, here-docs and here-strings), for a `$(…)`
/// whose output is run as code (`sh -c "$(…)"`, `eval $(…)`, `$(…)` as the
/// command word).
fn output_texts(body: &str, depth: u8, cache: &mut LexCache, m: &mut ComputeBudget) -> Vec<String> {
    let l = lex_depth_cached(body, depth + 1, cache, m);
    let mut texts = own_vec(&l.stdin_texts, m);
    for u in &l.units {
        echo_printf_texts(&u.eff, &mut texts, m);
    }
    texts
}

/// The strings a shell or `eval` will run: a shell's `-c` string, fish's
/// `-C`/`--init-command`, `eval`'s arguments. Options that take a value
/// (`--rcfile F`, `--emulate sh`, `-o pipefail`) are skipped.
fn payloads_of(eff: &[String], m: &mut ComputeBudget) -> Vec<String> {
    let mut out = vec![];
    let Some(f) = eff.first() else {
        return out;
    };
    let first = base(f, m);
    if maybe_shell(f, m) {
        let mut has_c = false;
        let mut j = 1;
        while j < eff.len() {
            let w = &eff[j];
            if spent(m, w.len()) {
                return out;
            }
            if w == "--" {
                j += 1;
                break;
            }
            // `w` starts with the one-byte `-`, so `w[1..]` is a char boundary
            if (w.starts_with('-') && !w.starts_with("--") && w[1..].contains('c'))
                || w == "--command"
            {
                has_c = true;
                j += 1;
                continue;
            }
            if let Some(rest) = w
                .strip_prefix("--command=")
                .or_else(|| w.strip_prefix("--init-command="))
            {
                out.push(own(rest, m));
                j += 1;
                continue;
            }
            if matches!(w.as_str(), "-C" | "--init-command") {
                out.extend(eff.get(j + 1).map(|v| own(v, m)));
                j += 2;
                continue;
            }
            if matches!(
                w.as_str(),
                "-o" | "+o" | "-O" | "+O" | "--rcfile" | "--init-file" | "--emulate"
            ) {
                j += 2;
                continue;
            }
            if w.starts_with('-') || w.starts_with('+') {
                j += 1;
                continue;
            }
            break;
        }
        if has_c {
            out.extend(eff.get(j).map(|v| own(v, m)));
        }
        // and as the shell reads its options (`-eo pipefail -c CODE`: K3)
        for code in shell_c_codes(eff, m) {
            if !contains_str(&out, &code, m) {
                out.push(code);
            }
        }
    } else if first == "eval" {
        let args = if eff.get(1).map(String::as_str) == Some("--") {
            &eff[2..]
        } else {
            &eff[1..]
        };
        if !args.is_empty() && !spent_alloc(m, strings_bytes(args)) {
            out.push(args.join(" "));
        }
    }
    out
}

/// `env -S 'TEXT'` and `env -C DIR CMD…`: the command line `env` runs, as
/// text (`cd DIR && CMD…` for `-C`), so its words are checked as paths too.
/// GNU `env`'s long options, by name or unambiguous prefix (`--chd` is
/// `--chdir`), keeping a `=value`; `None` for one it doesn't know.
fn env_long(w: &str, m: &mut ComputeBudget) -> Option<String> {
    const LONGS: &[&str] = &[
        "--ignore-environment",
        "--null",
        "--unset",
        "--chdir",
        "--argv0",
        "--split-string",
        "--debug",
        "--block-signal",
        "--default-signal",
        "--ignore-signal",
        "--list-signal-handling",
        "--help",
        "--version",
    ];
    if spent(m, w.len().saturating_mul(LONGS.len())) || spent_alloc(m, w.len() + 24) {
        return None;
    }
    let (name, val) = match w.split_once('=') {
        Some((n, v)) => (n, Some(v)),
        None => (w, None),
    };
    if name.len() <= 2 {
        return None;
    }
    let full = if LONGS.contains(&name) {
        name
    } else {
        let mut hits = LONGS.iter().filter(|n| n.starts_with(name));
        let first = hits.next()?;
        if hits.next().is_some() {
            return None;
        }
        first
    };
    Some(match val {
        Some(v) => format!("{full}={v}"),
        None => full.to_string(),
    })
}

struct EnvScan {
    chdir: Option<String>,
    split_texts: Vec<String>,
    cmd_index: usize,
    unbounded: bool,
}

/// Scans `env` options starting at `start`, reading unknown long and short
/// options both as flags and as taking a value (controlled by `mask`/`choices`)
/// and splicing `-S`/`--split-string` words into `a` (M1-18, K1).
#[allow(clippy::too_many_arguments)]
fn scan_env(
    a: &mut Vec<String>,
    start: usize,
    mask: u32,
    choices: &mut u32,
    unknown: &mut bool,
    depth: u8,
    cache: &mut LexCache,
    m: &mut ComputeBudget,
) -> EnvScan {
    let mut pick = || {
        let bit = *choices < 32 && (mask >> *choices) & 1 == 1;
        *choices += 1;
        bit
    };
    let mut chdir: Option<String> = None;
    let mut split_texts: Vec<String> = vec![];
    let mut splices = 0usize;
    let mut unbounded = false;
    let mut j = start;
    while j < a.len() {
        if spent(m, 1) {
            break;
        }
        // `--chd`, `--spl`, `--arg`: GNU prefixes (round 8 blocker 1)
        if a[j].starts_with("--")
            && let Some(full) = env_long(&a[j], m)
        {
            a[j] = full;
        }
        let w = a[j].as_str();
        if spent(m, w.len()) {
            break;
        }
        if w == "--" {
            j += 1;
            break;
        }
        let cluster = env_cluster(w, m);
        if matches!(w, "--unset" | "--chdir" | "--argv0") {
            if w == "--chdir" {
                chdir = a.get(j + 1).map(|v| own(v, m));
            }
            j += 2;
        } else if let Some(d) = w.strip_prefix("--chdir=") {
            chdir = Some(own(d, m));
            j += 1;
        } else if w == "-" {
            // `env -`: the same as `-i`
            j += 1;
        } else if w == "--split-string"
            || w.starts_with("--split-string=")
            || matches!(cluster, Some(('S', _)))
        {
            if cluster.is_some() && !env_flags_ok(w) {
                *unknown = true;
                if pick() {
                    j += 1;
                    continue;
                }
            }
            // a command line: splice its words in, split like a shell
            // (`-S`, `-S'…'`, `-iS '…'`)
            let after_s = match cluster {
                Some((_, rest)) => rest,
                None => String::new(),
            };
            let (text, width) =
                if w == "--split-string" || (!w.starts_with("--") && after_s.is_empty()) {
                    (a.get(j + 1).map(|v| own(v, m)), 2)
                } else if let Some(v) = w.strip_prefix("--split-string=") {
                    (Some(own(v, m)), 1)
                } else {
                    (Some(after_s), 1)
                };
            if let Some(text) = text {
                split_texts.push(own(&text, m));
                if splices < 16 {
                    splices += 1;
                    let (words, depth_exceeded) = split_words(&text, depth + 1, cache, m);
                    if depth_exceeded {
                        *unknown = true;
                        unbounded = true;
                    }
                    let end = (j + width).min(a.len());
                    if spent(m, a.len() + words.len()) {
                        break;
                    }
                    a.splice(j..end, words);
                } else {
                    *unknown = true;
                    unbounded = true;
                    j += width;
                }
            } else {
                j += 1;
            }
        } else if let Some((letter, rest)) = cluster {
            // `-u NAME`, `-iu PATH`, `-iCproj` (round 5 blocker 4)
            let ok = env_flags_ok(w);
            if !ok {
                *unknown = true;
            }
            if !ok && !rest.is_empty() && pick() {
                j += 1;
                continue;
            }
            let take_two = if !ok && rest.is_empty() {
                !pick()
            } else {
                rest.is_empty()
            };
            if letter == 'C' {
                if rest.is_empty() {
                    if take_two {
                        chdir = a.get(j + 1).map(|v| own(v, m));
                    }
                } else {
                    chdir = Some(rest);
                }
            }
            j += if take_two { 2 } else { 1 };
        } else if w.starts_with("--") {
            let name = w.split_once('=').map_or(w, |(n, _)| n);
            let known_no_val = matches!(
                name,
                "--ignore-environment"
                    | "--null"
                    | "--debug"
                    | "--list-signal-handling"
                    | "--help"
                    | "--version"
            );
            let known_opt_val = matches!(
                name,
                "--block-signal" | "--default-signal" | "--ignore-signal"
            );
            let known_val = matches!(name, "--unset" | "--chdir" | "--argv0");
            if (known_no_val && w.contains('=')) || (!known_no_val && !known_opt_val && !known_val)
            {
                *unknown = true;
                // its value may be the next word (round 8 blocker 5)
                if !w.contains('=') && pick() {
                    j += 1;
                }
            }
            j += 1;
        } else if is_option(w) {
            if !env_flags_ok(w) {
                *unknown = true;
                if pick() {
                    j += 1;
                }
            }
            j += 1;
        } else if is_assignment_word(w) {
            j += 1;
        } else {
            break;
        }
    }
    EnvScan {
        chdir,
        split_texts,
        cmd_index: j,
        unbounded,
    }
}

/// Keeps `val` in `out`, up to `MAX_UNKNOWN_EMIT`; one more is noted in
/// `unbounded`. An empty reading (a wrapper with no command, `nohup`) runs
/// nothing: it takes no place from one that does, and isn't one left out.
fn push_bounded_vec(
    out: &mut Vec<Vec<String>>,
    val: Vec<String>,
    unbounded: &mut bool,
    m: &mut ComputeBudget,
) {
    if val.is_empty() || contains_vec(out, &val, m) {
        return;
    }
    if out.len() < MAX_UNKNOWN_EMIT {
        out.push(val);
    } else {
        *unbounded = true;
    }
}

/// [`push_bounded_vec`] for a text, given as the `parts` it joins: they are
/// compared in place, and copied only when the text is kept.
fn push_bounded_parts(
    out: &mut Vec<String>,
    parts: &[&str],
    unbounded: &mut bool,
    m: &mut ComputeBudget,
) {
    let len: usize = parts.iter().map(|p| p.len()).sum();
    for kept in out.iter() {
        // a text of another length is told apart without reading it
        if spent(m, if kept.len() == len { len } else { 1 }) {
            return;
        }
        let mut rest = (kept.len() == len).then_some(kept.as_str());
        for p in parts {
            rest = rest.and_then(|r| r.strip_prefix(p));
        }
        if rest.is_some() {
            return;
        }
    }
    if out.len() >= MAX_UNKNOWN_EMIT {
        *unbounded = true;
    } else if !spent_alloc(m, len) {
        out.push(parts.concat());
    }
}

/// Whether `out` holds the words `val`. Words of different lengths are told
/// apart without reading them. `true` too once the budget is spent.
fn holds_words<S: AsRef<str>>(out: &[Vec<String>], val: &[S], m: &mut ComputeBudget) -> bool {
    for kept in out {
        if spent(m, 1) {
            return true;
        }
        let mut same = kept.len() == val.len();
        for (k, w) in kept.iter().zip(val) {
            let w = w.as_ref();
            if !same {
                break;
            }
            if spent(m, if k.len() == w.len() { w.len() } else { 1 }) {
                return true;
            }
            same = k == w;
        }
        if same {
            return true;
        }
    }
    false
}

/// [`push_bounded_vec`] of borrowed words, compared in place and copied only
/// when they are kept.
fn push_bounded_words(
    out: &mut Vec<Vec<String>>,
    val: &[&str],
    unbounded: &mut bool,
    m: &mut ComputeBudget,
) {
    if val.is_empty() || holds_words(out, val, m) {
        return;
    }
    if out.len() >= MAX_UNKNOWN_EMIT {
        *unbounded = true;
    } else if let Some(c) = own_words(val, m) {
        out.push(c);
    }
}

/// Charges and copies borrowed words (§8); `None` when the budget is spent.
fn own_words(v: &[&str], m: &mut ComputeBudget) -> Option<Vec<String>> {
    let bytes = v
        .iter()
        .map(|w| w.len() + std::mem::size_of::<String>())
        .sum();
    (!spent_alloc(m, bytes)).then(|| v.iter().map(|w| w.to_string()).collect())
}

/// Pushes `x`, the list's growth charged first (§8). `true` once the budget is
/// spent: nothing is pushed.
fn push_grown<T>(v: &mut Vec<T>, x: T, m: &mut ComputeBudget) -> bool {
    if grow(v, m) {
        return true;
    }
    v.push(x);
    false
}

/// Room for `n` borrowed words, charged first (§8); `None` when the budget
/// is spent.
fn word_refs<'a>(n: usize, m: &mut ComputeBudget) -> Option<Vec<&'a str>> {
    (!spent_alloc(m, n.saturating_mul(std::mem::size_of::<&str>()))).then(|| Vec::with_capacity(n))
}

/// The words of a command from one of them on, quoted and joined once: the
/// text from any later word on is the end of it.
struct QuotedTail {
    text: String,
    /// The index of the first word in `text`.
    from: usize,
    /// Where each word starts in `text`.
    at: Vec<usize>,
}

impl QuotedTail {
    /// `None` when the budget is spent.
    fn new(a: &[&str], from: usize, m: &mut ComputeBudget) -> Option<Self> {
        let words: Vec<String> = a.iter().skip(from).map(|w| quote(w, m)).collect();
        if spent_alloc(
            m,
            strings_bytes(&words) + words.len() * std::mem::size_of::<usize>(),
        ) {
            return None;
        }
        let mut next = 0;
        let at = words
            .iter()
            .map(|w| {
                let at = next;
                next += w.len() + 1;
                at
            })
            .collect();
        Some(Self {
            text: words.join(" "),
            from,
            at,
        })
    }

    /// The words from index `i` on; `None` when there are none.
    fn after(&self, i: usize) -> Option<&str> {
        let at = *self.at.get(i.checked_sub(self.from)?)?;
        self.text.get(at..)
    }
}

/// Fail-closed expansion for an unknown `env` or `command` invocation:
/// treats every remaining non-option word as a possible start of the payload
/// and collects every `-C`/`--chdir` and `-S`/`--split-string` value.
#[allow(clippy::too_many_arguments)]
pub(super) fn expand_unknown_env_cmd(
    a: &[String],
    is_env: bool,
    depth: u8,
    cache: &mut LexCache,
    readings: Option<&mut Vec<Vec<String>>>,
    payloads: Option<&mut Vec<String>>,
    unbounded: &mut bool,
    m: &mut ComputeBudget,
) {
    if a.len() > MAX_UNKNOWN_STARTS {
        *unbounded = true;
        return;
    }
    let Some(mut words) = word_refs(a.len(), m) else {
        return;
    };
    words.extend(a.iter().map(String::as_str));
    expand_unknown_words(
        &words, is_env, depth, cache, readings, payloads, unbounded, 0, m,
    );
}

/// [`expand_unknown_env_cmd`] on borrowed words. Every `S` of a short-option
/// word is a reading of its own with the same words after it, so nothing here
/// copies those words but a reading that is kept (`MAX_UNKNOWN_EMIT` at
/// most), and the expansion ends once no reading could change anything
/// (issue 48).
#[allow(clippy::too_many_arguments)]
fn expand_unknown_words(
    a: &[&str],
    is_env: bool,
    depth: u8,
    cache: &mut LexCache,
    mut readings: Option<&mut Vec<Vec<String>>>,
    mut payloads: Option<&mut Vec<String>>,
    unbounded: &mut bool,
    rec_depth: u8,
    m: &mut ComputeBudget,
) {
    if rec_depth > 4 || a.len() > MAX_UNKNOWN_STARTS {
        *unbounded = true;
        return;
    }
    if m.is_exhausted() {
        return;
    }
    // Every list asked for is full and one more reading was left out: the
    // rest can only leave more out.
    macro_rules! settled {
        () => {
            *unbounded
                && readings
                    .as_ref()
                    .is_none_or(|r| r.len() >= MAX_UNKNOWN_EMIT)
                && payloads
                    .as_ref()
                    .is_none_or(|p| p.len() >= MAX_UNKNOWN_EMIT)
        };
    }
    let mut split_vals: Vec<(usize, &str)> = vec![];
    let mut chdir_vals: Vec<(usize, &str)> = vec![];
    if is_env {
        for mi in 1..a.len() {
            let w = a[mi];
            if spent(m, w.len()) {
                return;
            }
            let long = if w.starts_with("--") {
                env_long(w, m)
            } else {
                None
            };
            let lw = long.as_deref().unwrap_or(w);
            // the value after `=` ends `w` too (`env_long` keeps it)
            let value = |v: &str| &w[w.len() - v.len()..];
            let next = a.get(mi + 1).copied();
            if lw == "--split-string" {
                if let Some(v) = next
                    && push_grown(&mut split_vals, (mi + 2, v), m)
                {
                    return;
                }
            } else if let Some(v) = lw.strip_prefix("--split-string=") {
                if push_grown(&mut split_vals, (mi + 1, value(v)), m) {
                    return;
                }
            } else if lw == "--chdir" {
                if let Some(v) = next
                    && push_grown(&mut chdir_vals, (mi, v), m)
                {
                    return;
                }
            } else if let Some(v) = lw.strip_prefix("--chdir=") {
                if push_grown(&mut chdir_vals, (mi, value(v)), m) {
                    return;
                }
            } else if w.starts_with('-') && !w.starts_with("--") {
                // `w` starts with the one-byte `-`; `pos` is the byte index
                // of a one-byte `S`/`C`, so every slice is at a char boundary
                for (pos, _) in w[1..].match_indices('S') {
                    let after = &w[1 + pos + 1..];
                    let v = if after.is_empty() {
                        next.map(|v| (mi + 2, v))
                    } else {
                        Some((mi + 1, after))
                    };
                    if let Some(v) = v
                        && push_grown(&mut split_vals, v, m)
                    {
                        return;
                    }
                }
                for (pos, _) in w[1..].match_indices('C') {
                    let after = &w[1 + pos + 1..];
                    let v = if after.is_empty() { next } else { Some(after) };
                    if let Some(v) = v
                        && push_grown(&mut chdir_vals, (mi, v), m)
                    {
                        return;
                    }
                }
            }
        }
    }

    // whether the payload may start at `w`
    let starts = |w: &str| !(w == "--" || is_assignment_word(w) || is_option(w));
    // every payload below ends in the words from some index on: the first
    // such index (both lists are in the words' order). A `-C` value is used
    // only before a word the payload may start at, so the words skipped on
    // the way there are not quoted, and none is when no such word follows.
    let first = split_vals
        .first()
        .map(|v| v.0)
        .into_iter()
        .chain(
            chdir_vals
                .first()
                .and_then(|c| (c.0 + 1..a.len()).find(|&i| starts(a[i]))),
        )
        .min();
    let quoted = match first {
        Some(from) if payloads.is_some() => {
            let Some(q) = QuotedTail::new(a, from, m) else {
                return;
            };
            Some(q)
        }
        _ => None,
    };
    let after = |i: usize| quoted.as_ref().and_then(|q| q.after(i));

    for &(tail, s) in &split_vals {
        if m.is_exhausted() || settled!() {
            return;
        }
        if let Some(p) = payloads.as_deref_mut() {
            match after(tail) {
                Some(rest) => push_bounded_parts(p, &[s, " ", rest], unbounded, m),
                None => push_bounded_parts(p, &[s], unbounded, m),
            }
        }
        let (sw, depth_exceeded) = split_words(s, depth + 1, cache, m);
        if depth_exceeded {
            *unbounded = true;
        }
        let rest = &a[tail.min(a.len())..];
        if sw.len() + rest.len() > MAX_UNKNOWN_STARTS {
            *unbounded = true;
            continue;
        }
        // (one more, for the `env` put in front below)
        let Some(mut wrapped) = word_refs(1 + sw.len() + rest.len(), m) else {
            return;
        };
        wrapped.push("env");
        wrapped.extend(sw.iter().map(String::as_str));
        wrapped.extend(rest);
        let sp = &wrapped[1..];
        let Some(&w0) = sp.first() else {
            continue;
        };
        if let Some(r) = readings.as_deref_mut() {
            push_bounded_words(r, sp, unbounded, m);
        }
        if w0.starts_with('-') || is_assignment_word(w0) {
            expand_unknown_words(
                &wrapped,
                true,
                depth,
                cache,
                readings.as_deref_mut(),
                payloads.as_deref_mut(),
                unbounded,
                rec_depth + 1,
                m,
            );
        } else {
            expand_unknown_wrapper(
                sp,
                depth,
                cache,
                readings.as_deref_mut(),
                payloads.as_deref_mut(),
                unbounded,
                rec_depth,
                m,
            );
        }
    }

    let is_script_or_flock = a
        .first()
        .is_some_and(|s| matches!(&*base(s, m), "script" | "flock"));
    if is_script_or_flock && let Some(r) = readings.as_deref_mut() {
        for mi in 1..a.len() {
            let w = a[mi];
            if spent(m, w.len()) {
                return;
            }
            let next = a.get(mi + 1).copied();
            let cmd = if w == "-c"
                || (w.starts_with("--")
                    && !w.contains('=')
                    && w.len() >= 3
                    && "--command".starts_with(w))
            {
                next
            } else if let Some((name, val)) = w.split_once('=') {
                (name.len() >= 3 && "--command".starts_with(name)).then_some(val)
            } else if w.starts_with('-') && !w.starts_with("--") && w.ends_with('c') {
                next
            } else {
                None
            };
            if let Some(c) = cmd {
                push_bounded_words(r, &["sh", "-c", c], unbounded, m);
            }
        }
    }

    for i in 1..a.len() {
        if m.is_exhausted() || settled!() {
            return;
        }
        let w = a[i];
        if !starts(w) {
            continue;
        }
        let cand = &a[i..];
        let name = if has_command_substitution(w, m) {
            substituted_program_at(w, depth, cache, m)
        } else {
            None
        };
        let Some(mut resolved) = word_refs(cand.len(), m) else {
            return;
        };
        resolved.push(name.as_deref().unwrap_or(w));
        resolved.extend(&cand[1..]);
        if let Some(r) = readings.as_deref_mut() {
            push_bounded_words(r, &resolved, unbounded, m);
        }
        expand_unknown_wrapper(
            &resolved,
            depth,
            cache,
            readings.as_deref_mut(),
            payloads.as_deref_mut(),
            unbounded,
            rec_depth,
            m,
        );
        if is_env && let Some(p) = payloads.as_deref_mut() {
            for &(mi, d) in &chdir_vals {
                if mi < i
                    && let Some(rest) = after(i)
                {
                    if m.is_exhausted() || (*unbounded && p.len() >= MAX_UNKNOWN_EMIT) {
                        break;
                    }
                    let qd = quote(d, m);
                    push_bounded_parts(p, &["cd ", &qd, " && ", rest], unbounded, m);
                }
            }
        }
    }

    if is_env && let Some(p) = payloads {
        for &(_, d) in &chdir_vals {
            if m.is_exhausted() || (*unbounded && p.len() >= MAX_UNKNOWN_EMIT) {
                return;
            }
            let qd = quote(d, m);
            for &(tail, s) in &split_vals {
                if m.is_exhausted() || (*unbounded && p.len() >= MAX_UNKNOWN_EMIT) {
                    return;
                }
                match after(tail) {
                    Some(rest) => {
                        let parts = ["cd ", &qd, " && ", s, " ", rest];
                        push_bounded_parts(p, &parts, unbounded, m);
                    }
                    None => push_bounded_parts(p, &["cd ", &qd, " && ", s], unbounded, m),
                }
            }
        }
    }
}

/// The readings of `words` when they run `env`, `command` or another wrapper
/// themselves, for [`expand_unknown_words`].
#[allow(clippy::too_many_arguments)]
fn expand_unknown_wrapper(
    words: &[&str],
    depth: u8,
    cache: &mut LexCache,
    mut readings: Option<&mut Vec<Vec<String>>>,
    payloads: Option<&mut Vec<String>>,
    unbounded: &mut bool,
    rec_depth: u8,
    m: &mut ComputeBudget,
) {
    let Some(w0) = words.first() else {
        return;
    };
    let b0 = base(w0, m).into_owned();
    if b0 == "env" || b0 == "command" {
        expand_unknown_words(
            words,
            b0 == "env",
            depth,
            cache,
            readings,
            payloads,
            unbounded,
            rec_depth + 1,
            m,
        );
    } else if wrapper_opts(&b0).is_some() || b0 == "arch" {
        let Some(words) = own_words(words, m) else {
            return;
        };
        let mut local_unbounded = vec![];
        for r_sub in unwrap_readings_bounded(&words, depth, cache, false, &mut local_unbounded, m) {
            if let Some(r) = readings.as_deref_mut() {
                push_bounded_vec(r, r_sub, unbounded, m);
            }
        }
        if !local_unbounded.is_empty() {
            *unbounded = true;
        }
    }
}

fn env_payloads_bounded(
    argv: &[String],
    depth: u8,
    cache: &mut LexCache,
    piped: bool,
    unbounded_words: &mut Vec<UnboundedUnknown>,
    m: &mut ComputeBudget,
) -> Vec<String> {
    let mut out: Vec<String> = vec![];
    let Some(k) = argv.iter().position(|w| base(w, m) == "env") else {
        return out;
    };
    let mut choices = 0u32;
    let mut mask = 0u32;
    let mut any_unknown = false;
    let mut unbounded = false;
    let run_mask = |mk: u32,
                    out: &mut Vec<String>,
                    any_unknown: &mut bool,
                    unbounded: &mut bool,
                    cache: &mut LexCache,
                    m: &mut ComputeBudget|
     -> u32 {
        let mut a = own_vec(&argv[k..], m);
        let mut cur_choices = 0u32;
        let mut unknown = false;
        let res = scan_env(
            &mut a,
            1,
            mk,
            &mut cur_choices,
            &mut unknown,
            depth,
            cache,
            m,
        );
        *any_unknown |= unknown;
        *unbounded |= res.unbounded;
        for t in res.split_texts {
            if !contains_str(out, &t, m) {
                out.push(t);
            }
        }
        if let Some(d) = res.chdir {
            let rest: Vec<String> = a[res.cmd_index.min(a.len())..]
                .iter()
                .map(|w| quote(w, m))
                .collect();
            let qd = quote(&d, m);
            if spent_alloc(m, qd.len() + strings_bytes(&rest) + 8) {
                return cur_choices;
            }
            let p = format!("cd {} && {}", qd, rest.join(" "));
            if !contains_str(out, &p, m) {
                out.push(p);
            }
        }
        cur_choices
    };
    loop {
        if m.is_exhausted() {
            return out;
        }
        let cur_choices = run_mask(mask, &mut out, &mut any_unknown, &mut unbounded, cache, m);
        choices = choices.max(cur_choices);
        mask += 1;
        if mask >= (1u32 << choices.min(MAX_CHOICES)) {
            break;
        }
    }
    if choices > MAX_CHOICES {
        run_mask(
            u32::MAX,
            &mut out,
            &mut any_unknown,
            &mut unbounded,
            cache,
            m,
        );
    }
    if any_unknown || unbounded {
        expand_unknown_env_cmd(
            &argv[k..],
            true,
            depth,
            cache,
            None,
            Some(&mut out),
            &mut unbounded,
            m,
        );
        if unbounded {
            let entry = UnboundedUnknown {
                words: own_vec(&argv[k..], m),
                piped,
            };
            if !unbounded_words.contains(&entry) {
                unbounded_words.push(entry);
            }
        }
    }
    out
}

/// Single-quotes a word for re-lexing.
fn quote(w: &str, m: &mut ComputeBudget) -> String {
    if spent(m, w.len()) || spent_alloc(m, w.len().saturating_mul(4) + 2) {
        return String::new();
    }
    format!("'{}'", w.replace('\'', "'\\''"))
}

/// The directories `find` walks and the index where its expression starts.
/// Skips the leading options with a table (round 6 item 2): GNU `-H -L -P`,
/// `-O<n>`, `-D <debug>`; BSD `-E -X -d -s -x` and `-f PATH` (a root).
/// Without a root `find` walks `.`.
pub(super) fn find_roots(eff: &[String], m: &mut ComputeBudget) -> (Vec<String>, usize) {
    let (roots, j, _) = find_roots_explicit(eff, m);
    (roots, j)
}

/// [`find_roots`], and whether a root was written (`false`: it walks `.`,
/// the directory it runs in).
pub(super) fn find_roots_explicit(
    eff: &[String],
    m: &mut ComputeBudget,
) -> (Vec<String>, usize, bool) {
    let mut roots = vec![];
    let mut j = 1;
    while j < eff.len() {
        let w = eff[j].as_str();
        if spent(m, w.len()) {
            return (roots, eff.len(), true);
        }
        if w == "--" {
            j += 1;
            break;
        }
        if w == "-D" {
            j += 2;
        } else if w == "-f" {
            if let Some(r) = eff.get(j + 1) {
                roots.push(own(r, m));
            }
            j += 2;
        } else if (w.starts_with("-O") && w.len() > 2 && w[2..].chars().all(|c| c.is_ascii_digit()))
            || (w.len() > 1
                && w.starts_with('-')
                && !w.starts_with("--")
                && w[1..].chars().all(|c| "HLPEXdsx".contains(c)))
        {
            j += 1;
        } else {
            break;
        }
    }
    while j < eff.len() {
        let w = eff[j].as_str();
        if (w.starts_with('-') && w != "-") || w == "!" || w == "(" {
            break;
        }
        roots.push(own(&eff[j], m));
        j += 1;
    }
    let explicit = !roots.is_empty();
    if roots.is_empty() {
        roots.push(".".into());
    }
    (roots, j.min(eff.len()), explicit)
}

/// `find … -exec CMD … ;` becomes its own unit so hard-deny sees `CMD`, in
/// every reading of its wrappers; what `CMD` runs as code (`sh -c …`,
/// `env -C DIR …`, `eval`, a substitution) becomes units too, read the same
/// way as for a command written on the line (M1-18, K4), and a `find` it
/// runs is read again. `marks`: the tilde marks of `eff`'s words, by index
/// in `eff` (round 19), which the command's words keep.
fn find_exec_units(
    eff: &[String],
    marks: &[(usize, TildeLit)],
    out: &mut Lexed,
    level: u8,
    cache: &mut LexCache,
    m: &mut ComputeBudget,
) {
    let (roots, j) = find_roots(eff, m);
    let mut k = j;
    while k < eff.len() {
        if spent(m, 1) {
            return;
        }
        if matches!(eff[k].as_str(), "-exec" | "-execdir" | "-ok" | "-okdir") {
            let mut argv = vec![];
            let mut mi = k + 1;
            while mi < eff.len() && eff[mi] != ";" && eff[mi] != "+" {
                argv.push(own(&eff[mi], m));
                mi += 1;
            }
            let first = k + 1;
            k = mi + 1;
            if argv.is_empty() {
                continue;
            }
            // (split only now: a `;` in an `env -S` text ends nothing here)
            let left_out = &mut out.unbounded_unknown_words;
            let split = read_env_argv(&argv, Runs::Unclear, level, cache, false, left_out, m);
            let as_written = split.is_none();
            let (argv, moved) = split.unwrap_or((argv, false));
            // the command's words' marks, by index in its argv (each mark
            // read once per command; the copy charged first)
            let mut tilde: TildeMarks = vec![];
            if as_written && !marks.is_empty() {
                if spent(m, marks.len()) {
                    return;
                }
                for &(idx, lit) in marks {
                    if (first..mi).contains(&idx) {
                        if grow(&mut tilde, m) {
                            return;
                        }
                        tilde.push((TildeAt::Argv(idx - first), lit));
                    }
                }
            }
            // every reading of its wrappers and substituted words (`-exec
            // $(which sudo) id`: round 8 blocker 4)
            let mut effs = vec![unwrap_checked_at(&argv, level, cache, m).0];
            for r in unwrap_readings_bounded(
                &argv,
                level,
                cache,
                false,
                &mut out.unbounded_unknown_words,
                m,
            ) {
                if !r.is_empty() && !contains_vec(&effs, &r, m) {
                    effs.push(r);
                }
            }
            let payloads = code_texts_bounded(
                &argv,
                &effs,
                &[],
                level,
                cache,
                false,
                &mut out.unbounded_unknown_words,
                m,
            );
            for (k, e) in effs.iter().enumerate() {
                if spent(m, 1)
                    || spent_alloc(
                        m,
                        std::mem::size_of::<Unit>()
                            + strings_bytes(&argv)
                            + strings_bytes(e)
                            + strings_bytes(&roots)
                            + tilde_bytes(&tilde),
                    )
                {
                    return;
                }
                let unit = Unit {
                    seg: Segment {
                        assignments: vec![],
                        argv: argv.clone(),
                        redirects: vec![],
                        piped: false,
                    },
                    eff: e.clone(),
                    subs: vec![],
                    proc_sub: false,
                    grouped: true,
                    exec_roots: Some(roots.clone()),
                    derived: true,
                    pipe: 0,
                    join: Join::Seq,
                    ctx: CTX_IDS.fetch_add(1, Ordering::Relaxed),
                    level,
                    same_shell: false,
                    background: false,
                    compound: vec![],
                    close_join: None,
                    shell_union: false,
                    alt: vec![],
                    origin: None,
                    tilde: tilde.clone(),
                    moved: moved && k == 0,
                };
                let nested = level < MAX_DEPTH && e.first().is_some_and(|f| base(f, m) == "find");
                let inner = if nested { unit.eff_marks(e, m) } else { vec![] };
                out.units.push(unit);
                if nested {
                    find_exec_units(e, &inner, out, level + 1, cache, m);
                }
            }
            // `find` runs it in a child: nothing it runs moves this shell
            for p in &payloads {
                let l = lex_depth_fresh(p, level + 1, cache, m);
                out.overflow |= l.overflow;
                extend_unbounded(
                    &mut out.unbounded_unknown_words,
                    &l.unbounded_unknown_words,
                    m,
                );
                for mut u in l.units {
                    if spent_alloc(m, std::mem::size_of::<Unit>()) {
                        return;
                    }
                    u.derived = true;
                    u.origin = None;
                    out.units.push(u);
                }
            }
            if out.units.len() > MAX_UNITS {
                out.overflow = true;
                return;
            }
            continue;
        }
        k += 1;
    }
}
