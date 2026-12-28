//! `dev`'s hard-deny matching (`policy/deny.rs` at `5c4d154f`: `analyze`,
//! `hard_deny` and what they need), restored for the §2 best-effort pass
//! (D-178): pure matching over what a call names, on every command unit
//! (through assignments and wrappers), inside substitutions and payloads, and
//! on the raw text, plus the probe matching for shell globs and search
//! filters.
//!
//! The logic is `dev`'s. The changes (each listed in the handoff):
//! - the §8 charges (see `dev/mod.rs`); a hit is recorded only while the
//!   budget is not spent;
//! - `Sensitive` is built from rev 4's `ProtectedSet` (home, Atrium's data
//!   and protected paths) and its tables (`v4/paths/sensitive.rs`), and
//!   paths are folded by rev 4's listed fold (`fold_path_listed`) where `dev`
//!   lowercased them; the matching itself is `dev`'s;
//! - paths are resolved lexically (`dev`'s engine); the gate's filesystem
//!   resolutions (`resolved_paths`, `aligned`) are P2's now (§5);
//! - `unbounded_unknown_dangerous`, `reasons` and the CR-12 store checks
//!   (`ask_hit`, `ask_search_glob_hit`) are not restored: they never made a
//!   hard deny (stores are P2's §5 store probes).

use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;

use atrium_protocol::agent::ToolKind;
use atrium_protocol::policy::HARD_DENY_DEFAULTS;
use globset::GlobBuilder;

use crate::policy::RedirectOp;
use crate::policy::model::{ComputeBudget, FoldRules, ProtectedSet, TildeAt, UnitOrigin};
use crate::policy::v4::paths::sensitive::{
    ASK_FILES, ASK_NAME_PREFIXES, ASK_TREES, BROWSER_FILES, BROWSER_ROOTS, CRED_FILES, CRED_TREES,
    SSH_PROBES, fold_path_listed,
};

use super::shell::{self, EnvRead, Unit, base, own};
use super::words::{self, CwdState, Role, Use, Walk, WalkOpts, Words, lexical_resolve};
use super::{spent, spent_alloc, strings_bytes};

pub(super) const MAX_BYTES: usize = 128 * 1024;
use super::shell::MAX_UNITS;

/// What the engine knows about a call, computed once.
#[derive(Default)]
pub(super) struct Analysis {
    pub(super) units: Vec<Unit>,
    pub(super) uses: Vec<Use>,
    /// `(unit, word)` → indexes into `uses`.
    pub(super) use_index: HashMap<(usize, String), Vec<usize>>,
    pub(super) unit_cwd: Vec<CwdState>,
    pub(super) cwd_unknown: bool,
    /// Bigger than the checker takes on (line bytes, commands, words, paths).
    pub(super) overflow: bool,
    /// The overflow is `dev`'s structural "too large" (more than `MAX_USES`
    /// uses or `MAX_PATHS` paths; `Walk::structural`), not an expansion it
    /// couldn't bound.
    pub(super) structural: bool,
    /// Text the raw-string checks run on.
    pub(super) raw: Vec<String>,
    /// The starting directory of a command.
    pub(super) start: PathBuf,
    /// Cached `glob_escape` result for `ToolSubject::Paths`.
    pub(super) glob_escape: Option<GlobEscape>,
    /// Cached `(variants, unbounded)` for `search_glob_hit`.
    pub(super) glob_search: Option<(Vec<String>, bool)>,
    /// Built from P1's units (`WalkOpts::fixed_cwd`): a word or delete
    /// target whose resolution depends on the working directory is left to
    /// the raw text's analysis.
    pub(super) fixed_cwd: bool,
    /// An unknown wrapper invocation whose readings could not be bounded
    /// and whose words may be dangerous (M1-18, K1 fail-closed).
    pub(super) unbounded_unknown_dangerous: bool,
    /// The roots of a search, resolved (`analyze_search`).
    pub(super) search_roots: Vec<PathBuf>,
    /// D-218/D-219, on an analysis `analyze_line_kept` emptied: whether
    /// the units `dev`'s lexer produced (decoded payloads included) change
    /// directory, read before they were dropped (M1-57 round 2, review
    /// round 1, finding 2).
    pub(super) units_change_dir: bool,
    /// How the texts of `env -S` were read, and the reading that must follow
    /// this one, if an unknown variable may change a command (issue 109).
    pub(super) env: EnvRead,
    pub(super) env_next: Option<EnvRead>,
}

/// The call facts `dev`'s checks read from its `PolicyInput`.
pub(super) struct CallFacts<'a> {
    pub(super) kind: ToolKind,
    /// The session's directory (`PolicyInput::cwd`): `delete_blocked`'s
    /// "outside the folder".
    pub(super) cwd: &'a Path,
    pub(super) home: &'a Path,
    /// `Some((roots, glob, recursive))` for a `Paths` subject with a glob.
    pub(super) search: Option<(&'a [String], &'a str, bool)>,
    /// The rev 4 facts the restored matching keeps (P5 round 4).
    pub(super) hooks: &'a Hooks<'a>,
}

/// Rev 4 facts the restored `dev` matching is run with (P5 rounds 4 and 5;
/// review 3, findings 2–4; review 4, findings 3–6). Each comes from the
/// exact model and is tied to one unit and one argv word of it (review 4,
/// finding 3), and a use takes those of the argv word it came from. A unit
/// or word the exact model has no facts for keeps `dev`'s own reading.
///
/// M1-52 round 17: a `dev` unit is matched to an exact unit by where both
/// were written (`UnitOrigin`), never by argv text and occurrence counts,
/// which P1 and `dev` may read differently (a here-doc delimiter, quotes in
/// `"${x:-"…"}"`, `'2'<in`, an assignment). Only the unit at the same
/// origin, whose words agree, lends the facts that may remove a hit
/// (`quoted`, `tilde_literal`, `non_path`, `expanded`) and its cwds, which
/// also resolve its redirect targets. Any other `dev` unit takes only the
/// facts that add hard denies, merged over the exact units with its
/// effective argv (`by_eff`).
///
/// D-209 (round 18): `by_origin` is empty on a line P1 didn't read in full
/// (`command_hooks`), so there `dev` keeps its own reading plus `by_eff`.
#[derive(Default)]
pub(crate) struct Hooks<'f> {
    /// The exact model's units by origin, each with its argv as written
    /// (wrapper words first) and one entry per word of it.
    pub(crate) by_origin: HashMap<UnitOrigin, ExactUnit>,
    /// The exact model's units by their effective argv as text
    /// (`CommandUnit::argv`), merged: only the facts that add hard denies
    /// per effective argv word (`WordHook::additive`) and the union of their
    /// cwds (round 17, finding 2: `find -delete`'s implicit `.`), for a
    /// `dev` unit no exact unit is matched to.
    pub(crate) by_eff: HashMap<Vec<String>, UnitHooks>,
    /// P2's canonical paths for each operand word, over the whole call, each
    /// once (round 11, finding 5): used only for a target that is not a
    /// word of its own unit (`find … -exec rm -rf {} +`, whose `{}` stands
    /// for `find`'s roots). Never redirect targets (round 11, finding 3).
    pub(crate) by_word: HashMap<String, HashSet<PathBuf>>,
    /// P2's canonical paths for every write redirect target of the call
    /// (`>`, `>>`, `2>`, `2>>`; §3 redirects, §5 links followed), at the
    /// unit's cwd or its last known one (D-206), each once, by a hash set
    /// whose hashing is charged (round 14, finding 2). A write to a device
    /// is a disk-wipe whatever the command, so the set is checked once per
    /// call, not matched to a `dev` unit by argv text (round 13, finding 1:
    /// `X=1 echo hi > devlink`, `(echo hi) > devlink`). Read redirects never
    /// enter it.
    pub(crate) write_redirect_paths: HashSet<PathBuf>,
    /// P2's glob expansion on the call's resolver, for a glob the exact
    /// model has no reading of (a word with braces or a variable, a value
    /// read out of a flag): `dev`'s gate expanded those on disk too
    /// (`expand_glob`) before `in_trees` (review 4, finding 6). `None` runs
    /// the pass without it.
    pub(crate) expand: Option<&'f dyn GlobExpand>,
    /// The whole call is read in full: P1 read the line in full and no
    /// stage left a part Unread or Exhausted (D-213; M1-52 round 22). D-212
    /// (round 21): there `dev` adds no literal reading of a `~` of its own
    /// (the exact model's reading decides); on any other call it reads a
    /// `~` with quoting near it both ways, and no lookup by text removes a
    /// reading or P2's canonical paths for the text (`Ctx::literal`).
    pub(crate) read_in_full: bool,
    /// D-210 (§6, §11 item 9): the text of every argv word P3 reads as a
    /// pattern (a pattern operand, a flag's pattern value, or a flag word
    /// with one attached: `-e.npmrc`), each once per word, filled only on a
    /// line P1 read in full (as `by_origin`, D-209). On a call read in full
    /// (`read_in_full`), the raw-text matcher doesn't count a form found
    /// only inside these words (`grep '~/.npmrc' f`): every path operand
    /// of such a call is checked by P2 exactly.
    pub(crate) pattern_words: Vec<String>,
}

/// Expands an absolute shell glob, written unquoted, on the filesystem, as
/// P2 does (§5): the established matches, not the literal no-match
/// fallback. Empty once the budget is spent.
pub(crate) trait GlobExpand {
    fn matches(&self, pattern: &Path, m: &mut ComputeBudget) -> Vec<PathBuf>;
}

/// The exact model's facts for one argv word of one unit.
#[derive(Debug, Default, Clone)]
pub(crate) struct WordHook {
    /// P3 reads the word as a pattern, text, ref or archive member, or as a
    /// flag whose attached value P3's table reads as one of those (§11 item
    /// 9, §6; review 4, finding 4): `grep .npmrc README.md`,
    /// `grep --regexp=.npmrc`, `grep -e.npmrc`, `grep -ie.npmrc` read no
    /// `~/.npmrc`. An attached path value (`grep -f.npmrc`) has the role
    /// `Path`, and a destination, program file or code value keeps `dev`'s
    /// reading.
    pub(crate) non_path: bool,
    /// Per byte of the word (`literal_bytes`): written quoted or escaped
    /// (§3 provenance), so a use takes the reading of the bytes it came
    /// from (review 5, findings 2 and 3; [`glob_reading`]).
    pub(crate) quoted: Vec<bool>,
    /// P2's canonical paths for the word (§5), fed into `dev`'s
    /// command-specific checks as `dev`'s gate fed its resolutions
    /// (`aligned`, `all_paths`): `rm -rf link/subdir` with `link` outside
    /// the folder is a recursive delete outside it.
    pub(crate) canonical: Vec<PathBuf>,
    /// P2's established filesystem matches of the word as a shell glob (§5;
    /// review 4, finding 6): what `dev`'s gate expanded on disk
    /// (`expand_glob`) before `in_trees`. The literal no-match fallback is
    /// not a match.
    pub(crate) matches: Vec<PathBuf>,
    /// P2 expanded the word as a glob (it has targets from it, the literal
    /// fallback included), so `matches` is its whole answer. Otherwise
    /// (a word P2 didn't read: a variable, a substitution) the pass expands
    /// it through P2 itself (`Hooks::expand`).
    pub(crate) expanded: bool,
    /// The exact model reads the word's leading unquoted `~` as a literal
    /// byte (§3; M1-52 B1): `''~/x`, `""~/x`, `~''/x` name `./~/x`, while
    /// `dev`'s cooked text `~/x` would read as the home folder.
    pub(crate) tilde_literal: bool,
    /// P2's canonical paths for the value of this word read as `of=value`,
    /// resolved at the unit's cwd (§5; M1-52 B2): `dd of=link` with `link
    /// -> /dev/sda` writes the device. The key is the word's, or for a glob
    /// the key of each match as the shell spells it (round 11, findings 1
    /// and 4: `dd of*` matching `of=devlink`; `dd if=a* of=a*` keeps `if=`'s
    /// value off the `of=` check).
    pub(crate) value_of: Vec<PathBuf>,
    /// The same for a value read as `--flag=value` / `-o=value` (a key
    /// starting with `-`, longer than one byte): `patch --output=link`.
    pub(crate) value_flag: Vec<PathBuf>,
    /// The index (in the unit's words) of an earlier word identical to this
    /// one (same text, quoting, `~` reading and role) whose facts stand for
    /// it: P2 expands a repeated glob operand once (round 10 verification)
    /// and records nothing for the repeat, so the repeat reads the first's
    /// facts, `expanded` and matches included (round 11, finding 2: `cat
    /// ../secret* ../secret*` after `cd dir/link`). Shared, not copied.
    pub(crate) same_as: Option<usize>,
}

/// The key a value was read under, from the word or from a glob match's
/// spelling (round 11, findings 1 and 4): `dd`'s `of=` check reads only `Of`
/// values, a writer's flag check only `Flag` values.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ValueKey {
    /// `of`.
    Of,
    /// Starts with `-` and is longer than one byte (`--output`, `-o`).
    Flag,
    /// Any other key (`if`, `x`): its value is checked by P2's records only.
    Other,
}

impl ValueKey {
    /// The kind of `key`, the bytes before the first `=`.
    pub(crate) fn of_key(key: &[u8]) -> Self {
        if key == b"of" {
            Self::Of
        } else if key.len() > 1 && key.starts_with(b"-") {
            Self::Flag
        } else {
            Self::Other
        }
    }
}

/// The exact model's facts for one unit as a whole (M1-52 round 9, D-207):
/// what P2 resolved for it that is no argv word, for `dev`'s `disk-wipe` and
/// `recursive-delete-outside-cwd` checks, which only add hard denies.
#[derive(Debug, Default, Clone)]
pub(crate) struct UnitPaths {
    /// P2's cwd for the unit (§5: the real folder, links followed) when it
    /// knows it, and the last cwd it knew when it doesn't (D-206): a
    /// relative word of the unit, and the implicit root `.` of a `find`
    /// that names none, are also resolved there (`cd link_outside && find
    /// -delete`; `env cd sub && find -delete`, whose `cd` runs in a child).
    /// Each once. Additive: a fallback merges them (`UnitHooks`), but only
    /// the exact unit's own resolve its redirect targets (round 17, finding
    /// 2; `Ctx::target_paths_in`).
    pub(crate) cwds: BTreeSet<PathBuf>,
}

impl UnitPaths {
    /// Heap bytes a deep copy of the facts takes.
    pub(crate) fn deep_bytes(&self) -> usize {
        let path = |p: &PathBuf| p.as_os_str().len() + std::mem::size_of::<PathBuf>();
        std::mem::size_of::<Self>() + self.cwds.iter().map(path).sum::<usize>()
    }

    /// The union of two units' facts (`UnitHooks::merged_paths`), each cwd
    /// once (round 10, finding 3). Each lookup is charged, and only what is
    /// new is copied, charged first (round 10 verification). `true` once the
    /// budget is spent.
    fn merge(&mut self, other: &UnitPaths, m: &mut ComputeBudget) -> bool {
        let path = |p: &PathBuf| p.as_os_str().len() + std::mem::size_of::<PathBuf>() + 32;
        for c in &other.cwds {
            if spent(m, c.as_os_str().len() + 1) {
                return true;
            }
            if !self.cwds.contains(c) {
                if spent_alloc(m, path(c)) {
                    return true;
                }
                self.cwds.insert(c.clone());
            }
        }
        false
    }
}

/// One exact unit, found by its origin (M1-52 round 17).
#[derive(Debug, Default, Clone)]
pub(crate) struct ExactUnit {
    /// Its argv as written, as text: the §4 wrapper words P1 stripped, then
    /// `CommandUnit::argv`.
    pub(crate) argv: Vec<String>,
    /// One per word of `argv` (a wrapper word's: its quoting and `~`
    /// reading only); `same_as` indexes this list.
    pub(crate) words: Vec<WordHook>,
    /// Its facts as a whole.
    pub(crate) paths: UnitPaths,
}

/// The exact units with one effective argv, merged (P5 round 6; round 17):
/// for a `dev` unit no exact unit is matched to by origin.
#[derive(Debug, Default, Clone)]
pub(crate) struct UnitHooks {
    /// Per effective argv word, the facts of all of them merged
    /// (`WordHook::merge`), only those that add hard denies
    /// (`WordHook::additive`): such a `dev` unit may be one the exact model
    /// never produced (P1 leaves `eval` and `| sh` text Unread) or one it
    /// read otherwise, and another unit's reading must never remove its hit
    /// (rounds 16 and 17). `same_as` indexes this list.
    pub(crate) merged: Vec<WordHook>,
    /// The union of their cwds: additive too (round 17, finding 2: the
    /// implicit `.` of `find -delete` read at P2's cwd).
    pub(crate) merged_paths: UnitPaths,
    /// Per word of `merged`, the paths of its four lists, so a merge adds
    /// each path once (round 10 verification).
    merged_seen: Vec<[HashSet<PathBuf>; 4]>,
    /// How many exact units were merged.
    count: usize,
}

impl UnitHooks {
    /// Merges one exact unit's effective argv words (`same_as` indexing
    /// them) and unit facts, which the caller made and charged. What is
    /// copied here is charged first (round 10 verification): the additive
    /// facts and the cwds of the first unit of an argv are copied (with the
    /// word path sets), and a later one adds only the paths that are new to
    /// the merge, so 240 units with one argv cost their own words, not 240
    /// copies of the merge. `false` once the budget is spent: nothing more
    /// is added.
    pub(crate) fn push_with(
        &mut self,
        words: &[WordHook],
        paths: &UnitPaths,
        m: &mut ComputeBudget,
    ) -> bool {
        if self.count == 0 {
            // the additive copy into `merged` (at most `deep_bytes`), its
            // path sets (hashed: a second read), and the cwds
            let bytes = words.iter().map(WordHook::deep_bytes).sum::<usize>();
            let cwds = paths.deep_bytes();
            if spent(m, bytes + cwds) || spent_alloc(m, bytes.saturating_mul(2) + cwds) {
                return false;
            }
            self.merged_seen = words.iter().map(WordHook::path_sets).collect();
            self.merged = words.iter().map(WordHook::additive).collect();
            self.merged_paths = paths.clone();
        } else {
            for ((h, seen), w) in self
                .merged
                .iter_mut()
                .zip(self.merged_seen.iter_mut())
                .zip(words)
            {
                if h.merge(w, seen, m) {
                    return false;
                }
            }
            if self.merged_paths.merge(paths, m) {
                return false;
            }
        }
        self.count += 1;
        true
    }
}

/// §3 provenance of the bytes a use came from (review 4, finding 5;
/// review 5, findings 2 and 3).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum WordGlob {
    /// `dev`'s own test on the text: no special character written quoted.
    Text,
    /// No glob character unquoted: a literal name.
    Literal,
    /// Some written quoted, some glob characters not: the pattern with each
    /// special character written quoted escaped, so only the unquoted ones
    /// act (`'.npmr?'*` is `.npmr\?*`, `.npmr[a\-z]` keeps its `-`).
    Mixed(String),
}

/// Characters a glob reads specially: the wildcards, a class's brackets,
/// range `-` and negation `!`/`^`, and the escape itself.
fn glob_special(b: u8) -> bool {
    matches!(b, b'*' | b'?' | b'[' | b']' | b'-' | b'!' | b'^' | b'\\')
}

/// The reading of `text`, the bytes of a word from `off` on, whose quoting
/// is `quoted[off..]` (one flag per byte of the whole word). `None` when the
/// flags don't line up with the text (then `dev`'s text test applies).
pub(crate) fn glob_reading(
    text: &str,
    quoted: &[bool],
    off: usize,
    m: &mut ComputeBudget,
) -> Option<WordGlob> {
    let q = quoted.get(off..)?;
    // two scans of the text below
    if q.len() != text.len() || spent(m, 2 * text.len()) {
        return None;
    }
    let bytes = text.as_bytes();
    let quoted_special = bytes.iter().zip(q).any(|(&b, &q)| q && glob_special(b));
    let unquoted_glob = bytes
        .iter()
        .zip(q)
        .any(|(&b, &q)| !q && matches!(b, b'*' | b'?' | b'['));
    Some(match (quoted_special, unquoted_glob) {
        (false, _) => WordGlob::Text,
        (true, false) => WordGlob::Literal,
        (true, true) => {
            // the charged vector becomes the string (no second buffer;
            // review 7, finding 2): `text` is UTF-8 and only ASCII
            // backslashes and bytes of it are written
            WordGlob::Mixed(String::from_utf8(mixed_pattern(bytes, q, m)?).ok()?)
        }
    })
}

/// Marks `lo..=hi` in `set`, charged by its width first (review 9,
/// finding 2). `None` once the budget is spent, or for a reversed range.
fn fill_range(set: &mut [bool; 128], lo: u8, hi: u8, m: &mut ComputeBudget) -> Option<()> {
    if hi < lo || spent(m, usize::from(hi - lo) + 1) {
        return None;
    }
    for x in lo..=hi {
        set[usize::from(x)] = true;
    }
    Some(())
}

/// The ASCII characters the written class selects, as the shell reads it
/// with its quoting (`item(k)`: the k-th byte between `[` and its closing
/// `]`, and whether it was written quoted): an unquoted `!`/`^` first
/// negates; the first member after it is a plain member even when it is
/// `]` or `-`; `x-y` with an unquoted `-` and unquoted ends is a range
/// (ASCII order: bash 5's default `globasciiranges`); a `-` last is a plain
/// member; quoted bytes are plain members. `None` (the caller doesn't
/// translate) for what isn't modelled faithfully: a non-ASCII byte, an
/// unquoted `]` after the first member (the class would close there), a
/// `[` followed by `.`, `=` or `:` (collating symbols, equivalence and
/// character classes; review 10), a range with a quoted end, a reversed
/// range, and a chained range (`a-b-d`: the shell and `globset` read it
/// differently; review 9, finding 1). Each range is charged by its width
/// before it is filled.
fn shell_class_set(
    len: usize,
    item: impl Fn(usize) -> (u8, bool),
    m: &mut ComputeBudget,
) -> Option<[bool; 128]> {
    let mut set = [false; 128];
    let mut k = 0;
    let negated = len > 0 && matches!(item(0), (b'!' | b'^', false));
    if negated {
        k = 1;
    }
    let first = k;
    for j in 0..len {
        let (c, cq) = item(j);
        // a `[` followed by `.`, `=` or `:` may open a collating symbol
        // (`[.x.]`), an equivalence class (`[=x=]`) or a character class
        // (`[:x:]`), whichever way either is quoted: not modelled, so not
        // translated (review 10)
        if !c.is_ascii()
            || (c == b']' && !cq && j > first)
            || (c == b'[' && j + 1 < len && matches!(item(j + 1).0, b'.' | b'=' | b':'))
        {
            return None;
        }
    }
    while k < len {
        let (c, cq) = item(k);
        if k + 2 < len && item(k + 1) == (b'-', false) {
            // a quoted endpoint: not established how the shell reads it
            if cq || item(k + 2).1 {
                return None;
            }
            fill_range(&mut set, c, item(k + 2).0, m)?;
            k += 3;
            // another unquoted `-` before the end chains the range
            if k + 1 < len && item(k) == (b'-', false) {
                return None;
            }
        } else {
            set[usize::from(c)] = true;
            k += 1;
        }
    }
    if negated {
        for s in &mut set {
            *s = !*s;
        }
    }
    Some(set)
}

/// The ASCII characters the emitted class `class` (contents between `[`
/// and the closing `]`, all unquoted) selects, read the way `globset`
/// 0.4.21's parser reads it (`glob.rs`, `Parser::parse_class`): `!`/`^`
/// first negates; the first character after that is a literal even when it
/// is `]` or `-`; a `-` makes the next character the end of the last range
/// pushed (so `a-b-d` is one range `a..d`, and a chained end may shrink it);
/// a `-` right after a pending `-` ends the range at `-`; a pending `-` at
/// the end is a literal; a reversed range is an error; no escapes inside.
/// `None` for an error, a `]` after the first character (it would close
/// the class), a non-ASCII byte, or a spent budget. Each range is charged
/// by its width before it is filled.
fn globset_class_set(class: &[u8], m: &mut ComputeBudget) -> Option<[bool; 128]> {
    if spent_alloc(m, class.len() * 2 + 16) {
        return None;
    }
    let mut ranges: Vec<(u8, u8)> = Vec::with_capacity(class.len() + 1);
    let mut rest = class;
    let negated = matches!(rest.first(), Some(b'!' | b'^'));
    if negated {
        rest = &rest[1..];
    }
    let mut first = true;
    let mut in_range = false;
    for &c in rest {
        if !c.is_ascii() {
            return None;
        }
        match c {
            b']' if first => ranges.push((b']', b']')),
            b']' => return None,
            b'-' if first => ranges.push((b'-', b'-')),
            b'-' if in_range => {
                let r = ranges.last_mut()?;
                r.1 = b'-';
                if r.1 < r.0 {
                    return None;
                }
                in_range = false;
            }
            b'-' => in_range = true,
            c => {
                if in_range {
                    let r = ranges.last_mut()?;
                    r.1 = c;
                    if r.1 < r.0 {
                        return None;
                    }
                } else {
                    ranges.push((c, c));
                }
                in_range = false;
            }
        }
        first = false;
    }
    if in_range {
        ranges.push((b'-', b'-'));
    }
    let mut set = [false; 128];
    for (lo, hi) in ranges {
        fill_range(&mut set, lo, hi, m)?;
    }
    if negated {
        for s in &mut set {
            *s = !*s;
        }
    }
    Some(set)
}

/// The glob for bytes some of which were written quoted: outside a bracket
/// class each quoted special character is backslash-escaped; inside one
/// (`globset` doesn't read `\` there) a quoted `-` goes last, a quoted `]`
/// first, and a quoted `!`/`^` anywhere but first, where each is a plain
/// member. `None` (then `dev`'s text test applies, so nothing is relaxed)
/// whenever that move could change what the class matches (review 6,
/// finding 3): a moved member next to an unquoted `-` (it may be a range's
/// endpoint, and taking it out may join two others into a new range: `[a-'-'z]`
/// is not `[a-z-]`), a quoted backslash, or a quoted `]` before a negation.
///
/// Linear (review 6, finding 4): each class's closing `]` comes from one
/// backward pass, every byte is visited once more, and the scratch is
/// allocated once. All of it is charged first.
fn mixed_pattern(bytes: &[u8], q: &[bool], m: &mut ComputeBudget) -> Option<Vec<u8>> {
    let n = bytes.len();
    // the backward pass, the forward pass, and the moved members' two
    // passes
    if spent(m, 4 * n + 1)
        || spent_alloc(
            m,
            (n + 1) * std::mem::size_of::<usize>() + 2 * n + 3 * n + 16,
        )
    {
        return None;
    }
    // close[k]: the first unquoted `]` at or after k (n: none)
    let mut close = vec![n; n + 1];
    for k in (0..n).rev() {
        close[k] = if bytes[k] == b']' && !q[k] {
            k
        } else {
            close[k + 1]
        };
    }
    let mut out = Vec::with_capacity(2 * n);
    let (mut first, mut members, mut last): (Vec<u8>, Vec<u8>, Vec<u8>) = (
        Vec::with_capacity(n),
        Vec::with_capacity(n),
        Vec::with_capacity(n),
    );
    let unquoted_dash = |k: usize| bytes[k] == b'-' && !q[k];
    let mut i = 0;
    while i < n {
        let (b, quoted) = (bytes[i], q[i]);
        // a class: its closing `]` (one right after the `[`, or after the
        // `[!`/`[^` of a negated class, is a member; review 8's generated
        // check found the negated case)
        let negates = i + 1 < n && matches!(bytes[i + 1], b'!' | b'^') && !q[i + 1];
        let from = i + 2 + usize::from(negates);
        let end = if b == b'[' && !quoted && from <= n {
            close[from]
        } else {
            n
        };
        if b == b'[' && !quoted && end < n {
            first.clear();
            members.clear();
            last.clear();
            for p in i + 1..end {
                let (c, cq) = (bytes[p], q[p]);
                let moved = cq && matches!(c, b'-' | b']' | b'!' | b'^');
                if moved
                    && ((p > i + 1 && unquoted_dash(p - 1))
                        || (p + 1 < end && unquoted_dash(p + 1)))
                {
                    return None;
                }
                match (c, cq) {
                    (b'\\', true) => return None,
                    (b'-', true) => last.push(b'-'),
                    (b']', true) => first.push(b']'),
                    (b'!' | b'^', true) => last.push(c),
                    _ => members.push(c),
                }
            }
            // The class must mean what it meant (review 7, finding 1). With
            // ranges kept by the adjacency rule above, the other things a
            // move can change are the positional ones; any of them, and the
            // pass falls back to `dev`'s reading:
            // - negation: only an unquoted `!`/`^` first negates; a negated
            //   class isn't translated at all, and the translation mustn't
            //   start with `!`/`^` (`['-'!a]` is not `[!a-]`);
            // - a leading `]` or `-` is a plain member only while it is
            //   first, so nothing moves in front of one;
            // - a trailing `-` is a plain member only while it is last, so
            //   nothing moves after one.
            let moved = !first.is_empty() || !last.is_empty();
            let negated = matches!(bytes[i + 1], b'!' | b'^') && !q[i + 1];
            // the translation's first member (moved `-`s go last of all)
            let lead = first
                .first()
                .or(members.first())
                .or(last.iter().find(|&&c| c != b'-'))
                .or(last.first());
            if moved
                && (negated
                    || matches!(lead, Some(b'!' | b'^'))
                    || (!first.is_empty() && matches!(members.first(), Some(b']' | b'-')))
                    || (!last.is_empty() && members.last() == Some(&b'-')))
            {
                return None;
            }
            let start = out.len();
            out.push(b'[');
            out.extend_from_slice(&first);
            out.extend_from_slice(&members);
            // `!`/`^` before `-`, which goes last of all
            out.extend(last.iter().filter(|&&c| c != b'-'));
            out.extend(last.iter().filter(|&&c| c == b'-'));
            out.push(b']');
            // Whatever the rules above allowed, the class emitted must
            // select exactly what the class written selected, or the pass
            // falls back to `dev`'s reading (review 8): the two are read
            // over ASCII, the written one with its quoting (the shell's
            // reading), the emitted one as `globset` reads it, and they must
            // agree on every character and close at the same `]`. That
            // covers duplicates of `]`, `-`, `!`/`^` and `[` together
            // (`[a']'']']` is not `[]]a]`). Charged first; the work is
            // bounded by the class's length plus the ASCII table.
            let len = end - i - 1;
            if spent(m, 4 * (len + 128)) {
                return None;
            }
            let emitted = &out[start + 1..out.len() - 1];
            let written = shell_class_set(len, |k| (bytes[i + 1 + k], q[i + 1 + k]), m)?;
            let read = globset_class_set(emitted, m)?;
            if written != read {
                return None;
            }
            i = end + 1;
            continue;
        }
        if b == b'[' && !quoted {
            // not a class: the shell reads the `[` literally
            out.extend_from_slice(b"\\[");
            i += 1;
            continue;
        }
        if quoted && glob_special(b) {
            out.push(b'\\');
        }
        out.push(b);
        i += 1;
    }
    Some(out)
}

impl WordHook {
    /// Heap bytes a deep copy of the facts takes (its vectors and paths).
    pub(crate) fn deep_bytes(&self) -> usize {
        let paths = |v: &[PathBuf]| {
            v.iter()
                .map(|p| p.as_os_str().len() + std::mem::size_of::<PathBuf>())
                .sum::<usize>()
        };
        std::mem::size_of::<Self>()
            + self.quoted.len()
            + paths(&self.canonical)
            + paths(&self.matches)
            + paths(&self.value_of)
            + paths(&self.value_flag)
    }

    /// Only the facts that add hard denies (round 15, finding 1; round 16):
    /// P2's paths for the word (`canonical`, `matches`, `value_of`,
    /// `value_flag`) and `same_as`. The readings that remove one (`quoted`,
    /// `tilde_literal`, `non_path`, `expanded`) stay at their defaults,
    /// which are `dev`'s own reading: the text test, the home reading of a
    /// leading `~`, a path, and the pass's own expansion. This is what a
    /// `dev` unit borrows from an exact unit it isn't matched to by origin
    /// (`UnitHooks::merged`, round 17). The caller charges the copy (at most
    /// `deep_bytes`).
    pub(crate) fn additive(&self) -> WordHook {
        WordHook {
            canonical: self.canonical.clone(),
            matches: self.matches.clone(),
            value_of: self.value_of.clone(),
            value_flag: self.value_flag.clone(),
            same_as: self.same_as,
            ..WordHook::default()
        }
    }

    /// Facts for the same argv read by two exact units, for `dev` units
    /// that can't be matched to one of them (`UnitHooks::merged`): only
    /// facts that add hard denies (round 16). The paths are the union, each
    /// path once (`seen` holds those of `self`'s four lists: round 10
    /// verification, 240 units with the same argv merged one path 240
    /// times). A word stands for an earlier one (`same_as`) only if both
    /// units say so. No reading that removes a hit is merged: `self` holds
    /// none (`additive`), and `other`'s are not read. Each lookup is
    /// charged, and a new path's two copies (list and set) before they are
    /// made. `true` once the budget is spent.
    pub(crate) fn merge(
        &mut self,
        other: &WordHook,
        seen: &mut [HashSet<PathBuf>; 4],
        m: &mut ComputeBudget,
    ) -> bool {
        if spent(m, 1) {
            return true;
        }
        let union = |into: &mut Vec<PathBuf>,
                     from: &[PathBuf],
                     seen: &mut HashSet<PathBuf>,
                     m: &mut ComputeBudget| {
            for p in from {
                let n = p.as_os_str().len();
                if spent(m, n + 1) {
                    return true;
                }
                if !seen.contains(p) {
                    if spent_alloc(m, 2 * (n + std::mem::size_of::<PathBuf>()) + 16) {
                        return true;
                    }
                    seen.insert(p.clone());
                    into.push(p.clone());
                }
            }
            false
        };
        let [c, mt, vo, vf] = seen;
        if union(&mut self.canonical, &other.canonical, c, m)
            || union(&mut self.matches, &other.matches, mt, m)
            || union(&mut self.value_of, &other.value_of, vo, m)
            || union(&mut self.value_flag, &other.value_flag, vf, m)
        {
            return true;
        }
        if self.same_as != other.same_as {
            self.same_as = None;
        }
        false
    }

    /// The paths of the four lists as sets, for `merge`.
    fn path_sets(&self) -> [HashSet<PathBuf>; 4] {
        let set = |v: &[PathBuf]| v.iter().cloned().collect::<HashSet<PathBuf>>();
        [
            set(&self.canonical),
            set(&self.matches),
            set(&self.value_of),
            set(&self.value_flag),
        ]
    }
}

fn unknown_tok_dangerous(
    tok: &str,
    cwd: &Path,
    home: &Path,
    s: &Sensitive,
    piped: bool,
    m: &mut ComputeBudget,
) -> bool {
    if tok.is_empty() {
        return false;
    }
    if spent(m, tok.len().saturating_mul(4)) {
        return false;
    }
    if tok.contains(['$', '`', '*', '?', '[', '{', ';', '|', '&', '\n'])
        || tok.starts_with(['/', '~'])
        || tok.contains("..")
        || tok.contains("<(")
        || tok.contains(">(")
    {
        return true;
    }
    if !tok.starts_with('-') {
        let p = lexical_resolve(tok, cwd, home, m);
        if !p.starts_with(cwd)
            || s.hit(&p, Role::Write, m).is_some()
            || s.ask_hit(&p, m).is_some()
            || s.is_or_contains(&p, m)
        {
            return true;
        }
    }
    if shell::maybe_shell(tok, m) || (piped && is_interpreter(tok, m)) {
        return true;
    }
    let b = base(tok, m);
    // (issue 109: with a pipe before them, those that run what it holds)
    if piped && shell::STDIN_SCRIPTS.contains(&&*b) {
        return true;
    }
    matches!(
        &*b,
        "eval"
            | "source"
            | "."
            | "exec"
            | "command"
            | "env"
            | "xargs"
            | "find"
            | "osascript"
            | "crontab"
            | "security"
            | "secret-tool"
            | "rm"
            | "dd"
            | "shred"
            | "wipefs"
            | "blkdiscard"
            | "mke2fs"
            | "diskutil"
            | "curl"
            | "wget"
            | "fetch"
            | "git"
    ) || PRIV.contains(&&*b)
        || b.starts_with("mkfs")
        || b.starts_with("newfs")
        || words::is_known_writer(&[shell::own(tok, m)], m)
}

/// `dev`'s `unknown_words_could_be_dangerous` (M1-18, K1 fail-closed):
/// an unknown `env`/`command` invocation whose readings could not be bounded
/// and whose words may be dangerous. `dev` asked everywhere for it; §2 keeps
/// that ("Exhausted asks everywhere, as on `dev` for … K9"), so the
/// best-effort pass records it as an Exhausted part (P5 round 4).
///
/// A reading was left out, so its words are judged here as they are written,
/// and a word that a reading could turn into another one is dangerous
/// whatever it spells (issue 48, review round 2: `"sudo id"` behind many
/// `-S`; `could_hide_a_command`). `dev`'s names are then looked for in words
/// that every reading sees whole.
fn unknown_words_could_be_dangerous(
    invocations: &[shell::UnboundedUnknown],
    cwd: &Path,
    home: &Path,
    s: &Sensitive,
    m: &mut ComputeBudget,
) -> bool {
    invocations.iter().any(|inv| {
        inv.words.iter().skip(1).any(|w| {
            // (a spent budget asks anyway)
            !spent(m, w.len())
                && (could_hide_a_command(w)
                    || unknown_tok_dangerous(w, cwd, home, s, inv.piped, m)
                    || w.split_once('=').is_some_and(|(_, val)| {
                        unknown_tok_dangerous(val, cwd, home, s, inv.piped, m)
                    }))
        })
    })
}

/// Whether a reading of a wrapper's words could make another word of `w`, so
/// that `w` as written doesn't show the command (issue 48, review round 2).
/// A reading splits, unquotes or expands a text (`env -S`, `script -c`), or
/// takes a value out of an option:
/// - anything but letters, digits and the punctuation of plain names and
///   paths may do something to a shell or to `env -S`: spaces, quotes, `\`
///   (`\_`, `\t` and `\c` too), `$`, `#`, operators, globs;
/// - `env` reads what `-S` and `-C` give it again, once for each of them, so
///   those options count by themselves, in any cluster and by any prefix of
///   their long names;
/// - so does a short option with more than digits behind its letter: that may
///   be its value (`-csudo`, `-f.npmrc`);
/// - what follows the `=` of a long option may be an option of its own
///   (`Opt::Split`: `script --quiet=-csudo f`), so the last two points hold
///   for it too, and a long option with a `=` there counts by itself
///   (`--quiet=--command=sudo`). The value of an assignment (`CFLAGS=-Wall`)
///   is never read as an option.
///
/// The caller looks for `dev`'s names in what follows a `=`.
fn could_hide_a_command(w: &str) -> bool {
    w.contains(|c: char| !(c.is_alphanumeric() || "-_./:,=+@%".contains(c)))
        || option_could_hide_a_command(w)
}

/// The part of [`could_hide_a_command`] about options.
fn option_could_hide_a_command(w: &str) -> bool {
    if let Some(long) = w.strip_prefix("--") {
        let (name, val) = long.split_once('=').unwrap_or((long, ""));
        return (!name.is_empty()
            && ["split-string", "chdir"]
                .iter()
                .any(|n| n.starts_with(name)))
            // (so this looks behind one `=` at most)
            || (val.starts_with("--") && val.contains('='))
            || option_could_hide_a_command(val);
    }
    w.strip_prefix('-').is_some_and(|flags| {
        flags.contains(['S', 'C']) || flags.chars().skip(1).any(|c| !c.is_ascii_digit())
    })
}

/// A string that looks like a single path (no whitespace, bounded).
pub(super) fn path_like(s: &str) -> bool {
    !s.is_empty()
        && s.len() < 4096
        && !s.contains(char::is_whitespace)
        && !s.contains('\0')
        && (s.starts_with('/')
            || s.starts_with('~')
            || s.starts_with('$')
            || s.contains('/')
            || s.starts_with('.'))
}

fn resolve(word: &str, cwd: &Path, home: &Path, m: &mut ComputeBudget) -> PathBuf {
    lexical_resolve(word, cwd, home, m)
}

/// `dev`'s `analyze_with` for a command line (`ToolSubject::Command`, and
/// each string of `ToolSubject::Unknown`), resolved lexically. `literal`:
/// the call is not read in full (D-213), so `dev` also reads a `~` with
/// quoting near it literally (D-212, `WalkOpts::literal_tilde`); otherwise
/// its units keep no marks (`Unit::tilde`). `env`: how it reads the texts of
/// `env -S` (issue 109).
pub(super) fn analyze_line(
    line: &str,
    start: &Path,
    home: &Path,
    s: &Sensitive,
    literal: bool,
    env: EnvRead,
    m: &mut ComputeBudget,
) -> Analysis {
    let a = lex_line_as(line, start, Some((home, s)), literal, env, m);
    if a.overflow {
        return a;
    }
    let opts = WalkOpts {
        fixed_cwd: false,
        literal_tilde: literal,
        words: Words::All,
    };
    let walk: Walk = words::walk(&a.units, start, home, &resolve, opts, m);
    finish(a, walk, m)
}

/// [`analyze_line`]'s units and raw text, before any word is read or any
/// directory followed. `unknown`: what the unknown wrappers' words are
/// checked against (`Analysis::unbounded_unknown_dangerous`), if they are.
pub(super) fn lex_line(
    line: &str,
    start: &Path,
    unknown: Option<(&Path, &Sensitive)>,
    literal: bool,
    m: &mut ComputeBudget,
) -> Analysis {
    lex_line_as(line, start, unknown, literal, EnvRead::AsBefore, m)
}

/// [`lex_line`] with the texts of `env -S` read as `env` says (issue 109).
/// Any reading but `dev`'s own comes after it, so it leaves out the raw
/// text, which that one has read.
pub(super) fn lex_line_as(
    line: &str,
    start: &Path,
    unknown: Option<(&Path, &Sensitive)>,
    literal: bool,
    env: EnvRead,
    m: &mut ComputeBudget,
) -> Analysis {
    let mut a = Analysis {
        start: start.to_path_buf(),
        env,
        ..Analysis::default()
    };
    if env == EnvRead::AsBefore {
        a.raw.push(own(line, m));
    }
    if line.len() > MAX_BYTES {
        a.overflow = true;
        return a;
    }
    let (l, env_next) = shell::lex_as(line, env, m);
    a.env_next = env_next;
    if let Some((home, s)) = unknown
        && !l.unbounded_unknown_words.is_empty()
    {
        a.unbounded_unknown_dangerous =
            unknown_words_could_be_dangerous(&l.unbounded_unknown_words, start, home, s, m);
    }
    a.units = l.units;
    if l.overflow || a.units.len() > MAX_UNITS {
        a.overflow = true;
        return a;
    }
    if !literal {
        drop_marks(&mut a.units, m);
    }
    a
}

/// D-212 (M1-52 round 21): on a call read in full, `dev` adds no
/// literal reading of a `~` of its own, so its units keep no marks (each
/// cleared in place, one unit charged per unit).
fn drop_marks(units: &mut [Unit], m: &mut ComputeBudget) {
    for u in units {
        let _ = spent(m, 1);
        u.tilde.clear();
    }
}

impl Analysis {
    /// Whether a walk that followed the `cd`s placed every unit (M1-67).
    pub(super) fn is_placed(&self) -> bool {
        !self.fixed_cwd && self.unit_cwd.len() == self.units.len()
    }
}

/// Raw texts alone, with no units and no words (M1-67).
pub(super) fn raw_only(raw: Vec<String>, start: &Path) -> Analysis {
    Analysis {
        raw,
        start: start.to_path_buf(),
        ..Analysis::default()
    }
}

/// How [`read_again`] reads the units of a text (M1-67).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Reading {
    /// The commands alone, following no `cd`: what they do wherever they
    /// run.
    Commands,
    /// The commands, each where the text's `cd`s leave it.
    CommandsInPlace,
    /// Their words as paths, but not the values inside a short-option
    /// cluster: only a word that names the same path wherever it is read.
    Words,
    /// Those words, each where `CommandsInPlace` found its command.
    WordsInPlace,
}

/// The units of `a` read again as `r` says, without lexing them or following
/// their `cd`s again, and without the raw text (M1-67). `WordsInPlace` is
/// only for a whole `CommandsInPlace` (`Analysis::is_placed`).
pub(super) fn read_again(
    a: Analysis,
    home: &Path,
    literal: bool,
    r: Reading,
    m: &mut ComputeBudget,
) -> Analysis {
    let (unit_cwd, unknown) = (a.unit_cwd, a.cwd_unknown);
    let mut a = Analysis {
        units: a.units,
        start: a.start,
        env: a.env,
        env_next: a.env_next,
        ..Analysis::default()
    };
    a.fixed_cwd = matches!(r, Reading::Commands | Reading::Words);
    let opts = WalkOpts {
        fixed_cwd: a.fixed_cwd,
        literal_tilde: literal && !a.fixed_cwd,
        words: if matches!(r, Reading::Words | Reading::WordsInPlace) {
            Words::NoClusters
        } else {
            Words::Skip
        },
    };
    let walk = if r == Reading::WordsInPlace {
        words::walk_words(&a.units, unit_cwd, unknown, home, &resolve, opts, m)
    } else {
        words::walk(&a.units, &a.start, home, &resolve, opts, m)
    };
    finish(a, walk, m)
}

/// The same analysis over units given by the caller (P1's tolerant units,
/// converted), with no raw text: see `WalkOpts::fixed_cwd`. (On a call read
/// in full the caller dropped the units' marks, D-212, D-213.)
pub(super) fn analyze_units(
    units: Vec<Unit>,
    start: &Path,
    home: &Path,
    words: Words,
    m: &mut ComputeBudget,
) -> Analysis {
    let mut a = Analysis {
        start: start.to_path_buf(),
        units,
        ..Analysis::default()
    };
    if a.units.len() > MAX_UNITS {
        a.overflow = true;
        return a;
    }
    a.fixed_cwd = true;
    // (the fixed-cwd walk reads only a word's home reading: a literal `~`
    // depends on the folder)
    let opts = WalkOpts {
        fixed_cwd: true,
        literal_tilde: false,
        words,
    };
    let walk: Walk = words::walk(&a.units, start, home, &resolve, opts, m);
    finish(a, walk, m)
}

/// `dev`'s `analyze_with` for path strings named outside a command line: a
/// `file://` fetch, and the `path_like` strings of an MCP call's input
/// (`deny.rs:296`), each a pseudo-use from the session's directory: read for
/// a fetch, written for an MCP call, which may write any path it is given
/// (M1 gate round 2, Neon finding 4), so the write-only hard denies
/// (`~/.ssh/authorized_keys`, `~/.ssh/config`, Atrium's own paths) apply.
pub(super) fn analyze_path_strings(
    strings: &[&str],
    kind: ToolKind,
    cwd: &Path,
    home: &Path,
    m: &mut ComputeBudget,
) -> Analysis {
    let role = if kind == ToolKind::Mcp {
        Role::Write
    } else {
        Role::Read
    };
    let mut a = Analysis {
        start: cwd.to_path_buf(),
        ..Analysis::default()
    };
    if strings.len() > words::MAX_USES {
        a.overflow = true;
    }
    for s in strings.iter().take(words::MAX_USES) {
        if spent_alloc(m, s.len() + std::mem::size_of::<Use>()) {
            return a;
        }
        let paths = vec![resolve(s, cwd, home, m)];
        a.uses.push(Use {
            word: (*s).to_string(),
            role,
            unit: usize::MAX,
            paths,
            src: words::Src::Other,
        });
    }
    index_uses(&mut a, m);
    a
}

/// `dev`'s `analyze_with` for a `Paths` subject with a glob: the search
/// variants and the expansions that leave the roots (M1-18, P1; D-100).
pub(super) fn analyze_search(
    roots: &[String],
    glob: &str,
    cwd: &Path,
    home: &Path,
    m: &mut ComputeBudget,
) -> Analysis {
    let mut a = Analysis {
        start: cwd.to_path_buf(),
        ..Analysis::default()
    };
    let resolved: Vec<PathBuf> = if roots.is_empty() {
        vec![cwd.to_path_buf()]
    } else {
        roots
            .iter()
            .take(words::MAX_USES)
            .map(|p| lexical_resolve(p, cwd, home, m))
            .collect()
    };
    let cands = expand_glob_candidates(glob, cwd, home, m);
    a.glob_search = Some(search_variants_from_cands(&resolved, cwd, home, &cands, m));
    a.glob_escape = Some(escape_from_cands(&resolved, cwd, home, &cands, m));
    a.search_roots = resolved;
    a
}

fn finish(mut a: Analysis, walk: Walk, m: &mut ComputeBudget) -> Analysis {
    a.overflow |= walk.overflow;
    a.structural |= walk.structural;
    a.unit_cwd = walk.unit_cwd;
    a.cwd_unknown = walk.unknown;
    a.uses = walk.uses;
    index_uses(&mut a, m);
    a
}

fn index_uses(a: &mut Analysis, m: &mut ComputeBudget) {
    for (idx, u) in a.uses.iter().enumerate() {
        if spent(m, u.word.len()) || spent_alloc(m, u.word.len() + 48) {
            return;
        }
        a.use_index
            .entry((u.unit, u.word.clone()))
            .or_default()
            .push(idx);
    }
}

// ---------------------------------------------------------------------------
// Sensitive paths
// ---------------------------------------------------------------------------

/// `dev`'s `lower`: the path folded for comparison. The seam: rev 4's listed
/// fold (`fold_path_listed`: `to_lowercase`, `ſ` → `s`, `K` → `k`, the
/// `/System/Volumes/Data` firmlink stripped, trailing `/` removed), where
/// `dev` did `to_lowercase().replace('ſ', "s")` and trimmed the `/`.
fn lower(p: &Path, m: &mut ComputeBudget) -> String {
    match fold_path_listed(p.as_os_str().as_encoded_bytes(), FoldRules::REV4, m) {
        Ok(v) => {
            if spent_alloc(m, v.len()) {
                return String::new();
            }
            String::from_utf8_lossy(&v).into_owned()
        }
        Err(_) => String::new(),
    }
}

/// `Some(rest)` when `p` is `base` or below it (`rest` is "" for equal).
fn under<'a>(p: &'a str, base: &str) -> Option<&'a str> {
    if p == base {
        return Some("");
    }
    let b = if base == "/" { "" } else { base };
    p.strip_prefix(b).and_then(|r| r.strip_prefix('/'))
}

/// `dev`'s `Sensitive` for one call: the call-independent [`Core`] it reads,
/// and what it builds during the call.
pub(super) struct Sensitive {
    core: Rc<Core>,
    /// `is_or_contains`'s list, built once per call on first use.
    ancestors: std::cell::OnceCell<Vec<String>>,
}

impl std::ops::Deref for Sensitive {
    type Target = Core;
    fn deref(&self) -> &Core {
        &self.core
    }
}

/// What `dev`'s `Sensitive` holds, a pure function of the protected set's
/// home, Atrium paths and linked folders, and what is derived from it (P5
/// round 6, timing). It is kept per thread and shared by the calls with the
/// same protected set, under one rule (`Reuse`): a call reuses a result only
/// when its budget can pay everything computing it charged, and is then
/// charged exactly that; otherwise it computes it as before. Computing never
/// charges more than those totals, so it would have run to the end with the
/// same result, and a call's charges, and where it runs out, don't depend
/// on what the cache holds. Every lookup charges reading its key, and the
/// copy of the key a miss stores, before it runs, hit or miss.
pub(super) struct Core {
    home: String,
    data: Vec<String>,
    protected: Vec<String>,
    /// Folders linked from `~/.ssh` (rev 4's `ssh_linked_dirs`, canonical,
    /// folded): `dev`'s gate hard-denied what reaches them
    /// (`reaches_linked_ssh_dir`), and §11 item 17 protects them for reads
    /// too (P5 round 4).
    ssh_linked: Vec<String>,
    raw_forms: Vec<(String, &'static str)>,
    /// `dev`'s gate trees (`trees_of`) as folded paths, for
    /// [`Sensitive::tree_match_hit`].
    trees: Vec<Tree>,
    /// The probe list with each probe's hit, and what building it charged.
    probes: std::cell::RefCell<Option<Reuse<Probes>>>,
    /// `glob_hit`'s answer (literal prefix and probes) per folded pattern,
    /// by role (`Read`, `Write`, `MaybeWrite`).
    globs: std::cell::RefCell<GlobAnswers>,
    /// A raw text's analysis (`analyze_line_kept`) per text and starting
    /// folder.
    analyses: std::cell::RefCell<KeptAnalyses>,
}

/// The probe list, each probe with the entry reading it hits.
type Probes = Rc<Vec<(String, Option<&'static str>)>>;

/// `glob_hit` answers by folded pattern, one slot per role.
type GlobAnswers = HashMap<String, [Option<Reuse<Option<&'static str>>>; 3]>;

/// A text's analyses from one starting folder, indexed by `literal`
/// (`analyze_line`; D-212).
type ByLiteral = [Option<Reuse<Rc<Analysis>>>; 2];

/// Raw-text analyses indexed by the whole key, text then starting folder
/// (review 6, finding 5) then whether `dev` reads literal tildes (D-212),
/// with how many are kept and the storage they took (what building them
/// charged for allocation).
#[derive(Default)]
struct KeptAnalyses {
    by_text: HashMap<String, HashMap<PathBuf, ByLiteral>>,
    entries: usize,
    bytes: usize,
}

/// Raw-text analyses kept per core, `(text, folder)` pairs in all, before
/// they are all dropped.
const ANALYSES: usize = 4096;

/// The storage the kept analyses may take (by their allocation charges)
/// before they are all dropped.
const ANALYSES_BYTES: usize = 64 << 20;

/// `dev`'s analysis of a raw text, as the best-effort pass reads it: an
/// analysis bigger than `dev` takes on keeps only its raw text (`dev`
/// returned "too large" before its hard-deny list; rev 4's size caps are
/// P1's, §1 step 1), and its unbounded-unknown flag. Kept in the core under
/// its rule (P5 round 6, timing): the analysis is a pure function of the
/// text, the starting folder, the home, the core (its unknown-word check)
/// and `literal` (`analyze_line`; D-212), its key.
pub(super) fn analyze_line_kept(
    line: &str,
    start: &Path,
    home: &Path,
    s: &Sensitive,
    literal: bool,
    m: &mut ComputeBudget,
) -> Rc<Analysis> {
    let key = line.len() + start.as_os_str().len();
    // the lookup hashes and compares the whole key once per level; a miss
    // stores a copy of it
    if spent(m, 2 * key + 1) || spent_alloc(m, key + 256) {
        return Rc::default();
    }
    let kept = s
        .core
        .analyses
        .borrow()
        .by_text
        .get(line)
        .and_then(|by_start| by_start.get(start))
        .and_then(|by_literal| by_literal[usize::from(literal)].clone());
    if let Some(a) = kept.and_then(|k| k.take(m)) {
        return a;
    }
    let (units0, alloc0) = (m.remaining_units(), m.remaining_alloc_bytes());
    let a = analyze_line(line, start, home, s, literal, EnvRead::AsBefore, m);
    let a = if a.overflow {
        let units_change_dir = shell::changes_dir(&a.units, m);
        Analysis {
            units_change_dir,
            raw: a.raw,
            start: a.start,
            unbounded_unknown_dangerous: a.unbounded_unknown_dangerous,
            structural: a.structural,
            // M1-57 round 4 (review round 3, finding 1.1): kept, so the
            // pass reads it as Exhausted (`dev/mod.rs`)
            overflow: true,
            ..Analysis::default()
        }
    } else {
        a
    };
    let a = Rc::new(a);
    if !m.is_exhausted() {
        let (units, alloc) = charged_since(m, units0, alloc0);
        let mut kept = s.core.analyses.borrow_mut();
        if kept.entries >= ANALYSES || kept.bytes.saturating_add(alloc) > ANALYSES_BYTES {
            *kept = KeptAnalyses::default();
        }
        let by_literal = kept
            .by_text
            .entry(line.to_owned())
            .or_default()
            .entry(start.to_path_buf())
            .or_default();
        let fresh = by_literal[usize::from(literal)]
            .replace(Reuse {
                value: a.clone(),
                units,
                alloc,
            })
            .is_none();
        if fresh {
            kept.entries += 1;
            kept.bytes = kept.bytes.saturating_add(alloc + key + 256);
        }
    }
    a
}

/// A result kept with what computing it charged.
#[derive(Clone)]
struct Reuse<T> {
    value: T,
    units: u64,
    alloc: usize,
}

impl<T: Clone> Reuse<T> {
    /// The value, charged exactly what computing it charged, when `m` can
    /// pay all of it; `None` (nothing charged) otherwise.
    fn take(&self, m: &mut ComputeBudget) -> Option<T> {
        (m.remaining_units() >= self.units
            && m.remaining_alloc_bytes() >= self.alloc
            && m.charge(self.units).is_ok()
            && m.charge_alloc(self.alloc).is_ok())
        .then(|| self.value.clone())
    }
}

/// What `m` was charged since `(units0, alloc0)`.
fn charged_since(m: &ComputeBudget, units0: u64, alloc0: usize) -> (u64, usize) {
    (
        units0 - m.remaining_units(),
        alloc0 - m.remaining_alloc_bytes(),
    )
}

fn role_slot(role: Role) -> usize {
    match role {
        Role::Read => 0,
        Role::Write => 1,
        Role::MaybeWrite => 2,
    }
}

/// `glob_hit` answers kept per core before they are dropped (a bound on
/// memory).
const GLOB_ANSWERS: usize = 8192;

/// A core kept per thread with the protected-set fields it was built from
/// and what building it charged.
struct CoreEntry {
    home: Vec<u8>,
    data: Vec<Vec<u8>>,
    protected: Vec<Vec<u8>>,
    ssh_linked: Vec<Vec<u8>>,
    core: Reuse<Rc<Core>>,
}

/// Cores kept per thread (sessions with different homes).
const CORE_ENTRIES: usize = 8;

/// Empties this thread's caches (`Core`s and compiled globs), for the
/// cold/warm budget tests.
#[cfg(test)]
pub(super) fn clear_caches() {
    CORES.with(|c| c.borrow_mut().clear());
    GLOB_CACHE.with(|c| c.borrow_mut().iter_mut().for_each(HashMap::clear));
}

std::thread_local! {
    static CORES: std::cell::RefCell<Vec<CoreEntry>> =
        const { std::cell::RefCell::new(Vec::new()) };
}

/// One of `dev`'s gate trees (`Tree`, `trees_of`), folded.
struct Tree {
    path: String,
    id: &'static str,
    /// Reading counts, not only writing.
    read: bool,
    /// A walking reader given a folder that holds it reaches it.
    held: bool,
    /// A credential file: the entry itself counts (`dev`: `!real.is_dir()`).
    file: bool,
}

impl Sensitive {
    /// `dev`'s `Sensitive::new`, from rev 4's protected set (the seam):
    /// `home`, `atrium_data_paths` and `atrium_protected_paths`, folded.
    pub(super) fn new(protected: &ProtectedSet, m: &mut ComputeBudget) -> Self {
        let sensitive = |core| Self {
            core,
            ancestors: std::cell::OnceCell::new(),
        };
        let p = protected;
        let key_bytes = p.home.len()
            + p.atrium_data_paths.iter().map(Vec::len).sum::<usize>()
            + p.atrium_protected_paths.iter().map(Vec::len).sum::<usize>()
            + p.ssh_linked_dirs.iter().map(Vec::len).sum::<usize>();
        let entries =
            p.atrium_data_paths.len() + p.atrium_protected_paths.len() + p.ssh_linked_dirs.len();
        // the lookup reads the key; a miss stores a copy of it
        if spent(m, key_bytes)
            || spent_alloc(
                m,
                key_bytes + entries * std::mem::size_of::<Vec<u8>>() + 256,
            )
        {
            return sensitive(Rc::new(Core::build(p, m)));
        }
        let kept = CORES.with(|c| {
            c.borrow()
                .iter()
                .find(|e| {
                    e.home == p.home
                        && e.data == p.atrium_data_paths
                        && e.protected == p.atrium_protected_paths
                        && e.ssh_linked == p.ssh_linked_dirs
                })
                .map(|e| e.core.clone())
        });
        if let Some(core) = kept.and_then(|k| k.take(m)) {
            return sensitive(core);
        }
        let (units0, alloc0) = (m.remaining_units(), m.remaining_alloc_bytes());
        let core = Rc::new(Core::build(p, m));
        if !m.is_exhausted() {
            let (units, alloc) = charged_since(m, units0, alloc0);
            CORES.with(|c| {
                let mut c = c.borrow_mut();
                if c.len() >= CORE_ENTRIES {
                    c.remove(0);
                }
                c.push(CoreEntry {
                    home: p.home.clone(),
                    data: p.atrium_data_paths.clone(),
                    protected: p.atrium_protected_paths.clone(),
                    ssh_linked: p.ssh_linked_dirs.clone(),
                    core: Reuse {
                        value: core.clone(),
                        units,
                        alloc,
                    },
                });
            });
        }
        sensitive(core)
    }
}

impl Core {
    /// `dev`'s `Sensitive::new`, from rev 4's protected set (the seam):
    /// `home`, `atrium_data_paths` and `atrium_protected_paths`, folded.
    fn build(protected: &ProtectedSet, m: &mut ComputeBudget) -> Self {
        let home = lower(Path::new(&*String::from_utf8_lossy(&protected.home)), m);
        let fold_all = |v: &[Vec<u8>], m: &mut ComputeBudget| -> Vec<String> {
            v.iter()
                .map(|p| lower(Path::new(&*String::from_utf8_lossy(p)), m))
                .collect()
        };
        let data = fold_all(&protected.atrium_data_paths, m);
        let ssh_linked = fold_all(&protected.ssh_linked_dirs, m);
        let protected = fold_all(&protected.atrium_protected_paths, m);
        let mut raw_forms = vec![];
        for rel in CRED_FILES.iter().chain(CRED_TREES.iter()) {
            if spent_alloc(m, 4 * (rel.len() + home.len() + 16)) {
                break;
            }
            for anchor in ["~/", "$home/", "${home}/"] {
                raw_forms.push((format!("{anchor}{rel}"), "credential-read"));
            }
            raw_forms.push((format!("{home}/{rel}"), "credential-read"));
        }
        for d in &data {
            if spent_alloc(m, d.len() + 32) {
                break;
            }
            raw_forms.push((d.clone(), "atrium-self"));
        }
        // `dev`'s gate trees: credential files and trees (read), Atrium's
        // data (read), Atrium's protected paths (write only), and the
        // folders linked from `~/.ssh` (read; §11 item 17)
        let mut trees = vec![];
        let count =
            data.len() + protected.len() + ssh_linked.len() + CRED_FILES.len() + CRED_TREES.len();
        if !spent_alloc(
            m,
            count.saturating_mul(home.len() + 48 + std::mem::size_of::<Tree>()),
        ) {
            let tree = |path: String, id, read, held, file| Tree {
                path,
                id,
                read,
                held,
                file,
            };
            for d in &data {
                trees.push(tree(d.clone(), "atrium-self", true, false, false));
            }
            for d in &protected {
                trees.push(tree(d.clone(), "atrium-self", false, false, false));
            }
            for d in &ssh_linked {
                trees.push(tree(d.clone(), "credential-read", true, true, false));
            }
            for f in CRED_FILES {
                trees.push(tree(
                    format!("{home}/{f}"),
                    "credential-read",
                    true,
                    true,
                    true,
                ));
            }
            for t in CRED_TREES {
                trees.push(tree(
                    format!("{home}/{t}"),
                    "credential-read",
                    true,
                    true,
                    false,
                ));
            }
        }
        Self {
            home,
            data,
            protected,
            ssh_linked,
            raw_forms,
            trees,
            probes: std::cell::RefCell::new(None),
            globs: std::cell::RefCell::new(HashMap::new()),
            analyses: std::cell::RefCell::new(KeptAnalyses::default()),
        }
    }
}

impl Sensitive {
    /// Whether `pl` (folded) is inside, or is, a folder linked from `~/.ssh`
    /// (`inside`), or holds one (`holds`).
    fn ssh_linked_reach(&self, pl: &str, m: &mut ComputeBudget) -> (bool, bool) {
        if spent(m, pl.len().saturating_mul(2 * self.ssh_linked.len() + 1)) {
            return (false, false);
        }
        let inside = self.ssh_linked.iter().any(|d| under(pl, d).is_some());
        let holds = self.ssh_linked.iter().any(|d| under(d, pl).is_some());
        (inside, holds)
    }

    /// `dev`'s gate `in_trees` over a glob's established filesystem matches
    /// (P5 round 5; review 4, finding 6): `dev` expanded the glob on disk
    /// (`expand_glob`) and asked whether a match is in a tree (a tree's own
    /// folder only for a walking reader, `names_dir`), or, for a walking
    /// reader, holds a credential tree. The matches are P2's (§5), so a glob
    /// whose leading components only look like a tree's
    /// (`~/.local/sh?re/atrium/missing`) is no hit. `dev`'s probe matching
    /// stays in [`Sensitive::glob_hit`].
    fn tree_match_hit(
        &self,
        matches: &[PathBuf],
        role: Role,
        names_dir: bool,
        m: &mut ComputeBudget,
    ) -> Option<&'static str> {
        let write = role != Role::Read;
        for p in matches {
            let real = lower(p, m);
            if spent(m, real.len().saturating_mul(2 * self.trees.len() + 1)) {
                return None;
            }
            let found = self.trees.iter().find(|t| {
                (t.read || write)
                    && ((under(&real, &t.path).is_some() && (real != t.path || t.file))
                        || (names_dir
                            && (t.path == real || (t.held && under(&t.path, &real).is_some()))))
            });
            if let Some(t) = found {
                return Some(t.id);
            }
        }
        None
    }

    /// The hard-deny entry hit by reading (or, for `Write`, writing) `p`.
    pub(super) fn hit(&self, p: &Path, role: Role, m: &mut ComputeBudget) -> Option<&'static str> {
        let pl = lower(p, m);
        self.hit_folded(&pl, role, m)
    }

    /// [`Sensitive::hit`] on a path already folded by `lower` (P5 round 5,
    /// timing: a use's path is folded once for every check).
    fn hit_folded(&self, pl: &str, role: Role, m: &mut ComputeBudget) -> Option<&'static str> {
        // D-208: a path that no entry can name ends here, for a charge
        // that doesn't multiply its length by the tables: Atrium's own
        // folders and the folders linked from `~/.ssh` are each compared
        // once (up to the entry's bytes), then the path's first component
        // under home with the tables' first components. Only a path that
        // passes gets the full reading below, charged as before. Same
        // answers: every entry below is one of these folders, or under
        // home with one of these first components.
        let own: usize = self
            .data
            .iter()
            .chain(&self.protected)
            .chain(&self.ssh_linked)
            .map(|d| d.len() + 1)
            .sum();
        if spent(m, own + self.home.len() + pl.len() + 1) {
            return None;
        }
        let in_own = self
            .data
            .iter()
            .chain(&self.protected)
            .chain(&self.ssh_linked)
            .any(|d| under(pl, d).is_some());
        if !in_own {
            let rest = under(pl, &self.home)?;
            let first = rest.split('/').next().unwrap_or(rest);
            let tables = CRED_FILES.len() + CRED_TREES.len() + BROWSER_ROOTS.len() + 1;
            if spent(m, tables.saturating_mul(first.len() + 1)) {
                return None;
            }
            let listed = first == ".ssh"
                || CRED_FILES
                    .iter()
                    .chain(CRED_TREES)
                    .chain(BROWSER_ROOTS)
                    .any(|t| t.split('/').next() == Some(first));
            if !listed {
                return None;
            }
        }
        // every comparison below reads `pl` at most once per entry
        if spent(
            m,
            pl.len().saturating_mul(
                self.data.len()
                    + self.protected.len()
                    + CRED_FILES.len()
                    + CRED_TREES.len()
                    + BROWSER_ROOTS.len()
                    + BROWSER_FILES.len()
                    + 4,
            ),
        ) {
            return None;
        }
        for d in &self.data {
            if under(pl, d).is_some() {
                return Some("atrium-self");
            }
        }
        if role != Role::Read {
            for d in &self.protected {
                if under(pl, d).is_some() {
                    return Some("atrium-self");
                }
            }
        }
        // §11 item 17 / `dev`'s `reaches_linked_ssh_dir` (seam, P5 round 4)
        if self.ssh_linked.iter().any(|d| under(pl, d).is_some()) {
            return Some("credential-read");
        }
        let rest = under(pl, &self.home)?;
        if CRED_FILES.contains(&rest) || CRED_TREES.iter().any(|t| under(rest, t).is_some()) {
            return Some("credential-read");
        }
        if let Some(r) = under(rest, ".ssh")
            && !r.is_empty()
        {
            let name = r.rsplit('/').next().unwrap_or(r);
            let public = name.ends_with(".pub") || name.starts_with("known_hosts");
            let readable_config = r == "config" || r == "authorized_keys";
            if !(public || (readable_config && role != Role::Write)) {
                return Some("credential-read");
            }
        }
        for b in BROWSER_ROOTS {
            if let Some(r) = under(rest, b) {
                let name = r.rsplit('/').next().unwrap_or(r);
                if BROWSER_FILES.contains(&name) {
                    return Some("credential-read");
                }
            }
        }
        None
    }

    /// Representative sensitive paths a glob could be hitting, each with the
    /// entry reading it hits (`hit(probe, Read)`). Every use is charged what
    /// building the list charges (`Core`'s rule); the list itself is built
    /// once per core. Empty once the budget is spent.
    fn probes(&self, m: &mut ComputeBudget) -> Probes {
        let kept = self.core.probes.borrow().clone();
        if let Some(v) = kept.and_then(|k| k.take(m)) {
            return v;
        }
        let (units0, alloc0) = (m.remaining_units(), m.remaining_alloc_bytes());
        let built = self.build_probes(m);
        let mut v = Vec::new();
        if spent_alloc(
            m,
            built.len() * std::mem::size_of::<(String, Option<&'static str>)>(),
        ) {
            return Rc::default();
        }
        v.reserve_exact(built.len());
        for p in built {
            let h = self.hit(Path::new(&p), Role::Read, m);
            v.push((p, h));
        }
        if m.is_exhausted() {
            return Rc::default();
        }
        let (units, alloc) = charged_since(m, units0, alloc0);
        let v = Rc::new(v);
        *self.core.probes.borrow_mut() = Some(Reuse {
            value: v.clone(),
            units,
            alloc,
        });
        v
    }

    fn build_probes(&self, m: &mut ComputeBudget) -> Vec<String> {
        let count = CRED_FILES.len()
            + 2 * CRED_TREES.len()
            + SSH_PROBES.len()
            + 8 * BROWSER_ROOTS.len()
            + 2 * self.data.len();
        let base_len = self
            .data
            .iter()
            .map(String::len)
            .chain(std::iter::once(self.home.len()))
            .max()
            .unwrap_or(0);
        if spent(m, count.saturating_mul(base_len + 80))
            || spent_alloc(m, count.saturating_mul(2 * (base_len + 80)))
        {
            return vec![];
        }
        let abs = |rel: &str| format!("{}/{rel}", self.home);
        let mut v = vec![];
        for f in CRED_FILES {
            v.push(abs(f));
        }
        for t in CRED_TREES {
            v.push(abs(t));
            v.push(format!("{}/x", abs(t)));
        }
        for n in SSH_PROBES {
            v.push(abs(&format!(".ssh/{n}")));
        }
        for b in BROWSER_ROOTS {
            for f in ["cookies", "login data", "cookies.sqlite", "logins.json"] {
                v.push(format!("{}/{f}", abs(b)));
                v.push(format!("{}/default/{f}", abs(b)));
            }
        }
        for d in &self.data {
            v.push(d.clone());
            v.push(format!("{d}/x"));
        }
        v
    }

    /// A word with glob characters: does the pattern reach a sensitive path?
    fn glob_hit(&self, pattern: &Path, role: Role, m: &mut ComputeBudget) -> Option<&'static str> {
        let pl = lower(pattern, m);
        self.glob_hit_folded(&pl, role, m)
    }

    /// [`Sensitive::glob_hit`] on a folded pattern: its literal directory
    /// prefix, then `dev`'s probes. The answer is a function of `(pl, role)`
    /// and the fields of `self`, so it is kept per call and reused when the
    /// same pattern comes again (P5 round 5, timing); an answer cut short by
    /// the budget is not kept.
    fn glob_hit_folded(&self, pl: &str, role: Role, m: &mut ComputeBudget) -> Option<&'static str> {
        // `Core`'s rule: the lookup (by borrowed key) and the copy of the
        // key a miss stores are charged first, hit or miss, so nothing is
        // charged after the answer is known: an answer and the hit it
        // carries are never lost to the cache's own work (review 5,
        // findings 6 and 7)
        if spent(m, pl.len()) || spent_alloc(m, pl.len() + 64) {
            return None;
        }
        let slot = role_slot(role);
        let kept = self
            .core
            .globs
            .borrow()
            .get(pl)
            .and_then(|a| a[slot].clone());
        if let Some(h) = kept.and_then(|k| k.take(m)) {
            return h;
        }
        let (units0, alloc0) = (m.remaining_units(), m.remaining_alloc_bytes());
        let h = self.glob_hit_uncached(pl, role, m);
        if !m.is_exhausted() {
            let (units, alloc) = charged_since(m, units0, alloc0);
            let mut globs = self.core.globs.borrow_mut();
            if globs.len() >= GLOB_ANSWERS {
                globs.clear();
            }
            globs.entry(pl.to_owned()).or_default()[slot] = Some(Reuse {
                value: h,
                units,
                alloc,
            });
        }
        h
    }

    fn glob_hit_uncached(
        &self,
        pl: &str,
        role: Role,
        m: &mut ComputeBudget,
    ) -> Option<&'static str> {
        // literal directory prefix
        if spent(m, pl.len()) || spent_alloc(m, pl.len() + 8) {
            return None;
        }
        let mut prefix = PathBuf::new();
        for c in Path::new(pl).components() {
            let s = c.as_os_str().to_string_lossy();
            if s.contains(['*', '?', '[']) {
                break;
            }
            prefix.push(c.as_os_str());
        }
        if let Some(h) = self.hit(&prefix, role, m)
            && prefix.as_os_str() != "/"
        {
            return Some(h);
        }
        let glob = ShellGlob::new(pl, m);
        let probes = self.probes(m);
        for (probe, h) in probes.iter() {
            if let Some(h) = *h
                && glob.is_match(probe, m)
            {
                return Some(h);
            }
        }
        None
    }

    pub(super) fn is_ssh_dir(&self, p: &Path, m: &mut ComputeBudget) -> bool {
        let pl = lower(p, m);
        self.is_ssh_dir_folded(&pl, m)
    }

    fn is_ssh_dir_folded(&self, pl: &str, m: &mut ComputeBudget) -> bool {
        if spent(m, pl.len()) {
            return false;
        }
        pl.strip_prefix(self.home.as_str()) == Some("/.ssh")
    }

    /// `dev`'s `ask_hit`: a credential store that asks (CR-12, CR-17), or a
    /// path inside one of its folders. Tables from `v4/paths/sensitive.rs`.
    fn ask_hit(&self, p: &Path, m: &mut ComputeBudget) -> Option<&'static str> {
        let pl = lower(p, m);
        if spent(
            m,
            pl.len()
                .saturating_mul(ASK_FILES.len() + ASK_TREES.len() + ASK_NAME_PREFIXES.len() + 1),
        ) {
            return None;
        }
        let rest = under(&pl, &self.home)?;
        if let Some(&(_, family)) = ASK_FILES.iter().find(|(f, _)| *f == rest) {
            return Some(family);
        }
        if let Some(&(_, family)) = ASK_TREES.iter().find(|(t, _)| under(rest, t).is_some()) {
            return Some(family);
        }
        ASK_NAME_PREFIXES.iter().find_map(|(dir, pre, family)| {
            under(rest, dir)
                .is_some_and(|r| !r.contains('/') && r.starts_with(pre))
                .then_some(*family)
        })
    }

    /// `dev`'s `is_or_contains`: `p` is a sensitive location or one of its
    /// ancestors (a recursive search from here could read it).
    fn is_or_contains(&self, p: &Path, m: &mut ComputeBudget) -> bool {
        let pl = lower(p, m);
        let n = self.data.len()
            + self.protected.len()
            + CRED_FILES.len()
            + CRED_TREES.len()
            + BROWSER_ROOTS.len()
            + ASK_FILES.len()
            + ASK_TREES.len()
            + ASK_NAME_PREFIXES.len()
            + 1;
        if spent(m, n.saturating_mul(pl.len() + self.home.len() + 40)) {
            return false;
        }
        let all = match self.ancestors.get() {
            Some(all) => all,
            None => {
                // built once per call (P5 round 5, timing)
                if spent_alloc(m, n.saturating_mul(self.home.len() + 48)) {
                    return false;
                }
                let abs = |rel: &str| format!("{}/{rel}", self.home);
                let mut all: Vec<String> = self.data.clone();
                all.extend(self.protected.iter().cloned());
                for r in CRED_FILES.iter().chain(CRED_TREES).chain(BROWSER_ROOTS) {
                    all.push(abs(r));
                }
                all.push(abs(".ssh"));
                for (r, _) in ASK_FILES.iter().chain(ASK_TREES) {
                    all.push(abs(r));
                }
                for (dir, pre, _) in ASK_NAME_PREFIXES {
                    all.push(abs(&format!("{dir}/{pre}")));
                }
                let _ = self.ancestors.set(all);
                match self.ancestors.get() {
                    Some(all) => all,
                    None => return false,
                }
            }
        };
        all.iter().any(|s| under(s, &pl).is_some())
    }

    /// `dev`'s `ask_probes`: representative paths of the stores that ask,
    /// with their family.
    fn ask_probes(&self, m: &mut ComputeBudget) -> Vec<(String, &'static str)> {
        let count = ASK_FILES.len() + 2 * ASK_TREES.len() + 2 * ASK_NAME_PREFIXES.len();
        if spent(m, count.saturating_mul(self.home.len() + 64))
            || spent_alloc(m, count.saturating_mul(self.home.len() + 96))
        {
            return vec![];
        }
        let abs = |rel: &str| format!("{}/{rel}", self.home);
        let mut v: Vec<(String, &'static str)> =
            ASK_FILES.iter().map(|(f, fam)| (abs(f), *fam)).collect();
        for (t, fam) in ASK_TREES {
            v.push((abs(t), fam));
            v.push((format!("{}/x.json", abs(t)), fam));
        }
        for (dir, pre, fam) in ASK_NAME_PREFIXES {
            v.push((abs(&format!("{dir}/{pre}json")), fam));
            v.push((abs(&format!("{dir}/{pre}bin")), fam));
        }
        v
    }

    /// `dev`'s `ask_search_glob_hit`: a search over `roots` scoped by `glob`
    /// that can reach a credential store that asks. Returns the store's
    /// family (`dev` returned a bool), for §1's store-probe exception: a
    /// Store hit, as on `dev` (P5 round 4).
    pub(super) fn ask_search_glob_hit(
        &self,
        roots: &[PathBuf],
        glob: &str,
        cached: Option<&(Vec<String>, bool)>,
        m: &mut ComputeBudget,
    ) -> Option<&'static str> {
        let owned;
        let (variants, unbounded) = match cached {
            Some((v, u)) => (v.as_slice(), *u),
            None => {
                let home_path = PathBuf::from(&self.home);
                owned = glob_search_variants(roots, glob, &home_path, &home_path, m);
                (owned.0.as_slice(), owned.1)
            }
        };
        // `dev` answered `true` here; with no store named, the unbounded
        // search is left to the caller's Exhausted part
        if unbounded {
            return None;
        }
        let mut matchers = Vec::with_capacity(variants.len());
        for norm in variants {
            match compile_glob(norm, false, m) {
                Some(Ok(g)) => matchers.push(g),
                Some(Err(())) => return Some("search-glob"),
                None => return None,
            }
        }
        let root_lowers: Vec<String> = roots.iter().map(|r| lower(r, m)).collect();
        for (probe, family) in self.ask_probes(m) {
            let name = probe.rsplit('/').next().unwrap_or(&probe).to_string();
            for rl in &root_lowers {
                let Some(rel) = under(&probe, rl) else {
                    continue;
                };
                if spent(
                    m,
                    matchers
                        .len()
                        .saturating_mul(name.len() + probe.len() + rel.len()),
                ) {
                    return None;
                }
                if matchers.iter().any(|g| {
                    g.is_match(&name) || g.is_match(&probe) || (!rel.is_empty() && g.is_match(rel))
                }) {
                    return Some(family);
                }
            }
        }
        // Any search of an ASK_TREE with a filename filter (`.zsh_sessions/*.session`).
        let mut tree_targets: Vec<(String, String, &'static str)> = vec![];
        for (t, fam) in ASK_TREES {
            let t_abs = format!("{}/{t}", self.home);
            for rl in &root_lowers {
                if under(rl, &t_abs).is_some() {
                    return Some(fam);
                }
                if let Some(tree_rel) = under(&t_abs, rl) {
                    tree_targets.push((tree_rel.to_string(), t_abs.clone(), fam));
                }
            }
        }
        if !tree_targets.is_empty() {
            for norm in variants {
                for (idx, _) in norm.match_indices('/') {
                    if idx == 0 {
                        continue;
                    }
                    // `idx` is the one-byte `/`
                    let dir_pat = &norm[..idx];
                    let Some(Ok(mt)) = compile_glob(dir_pat, true, m) else {
                        return None;
                    };
                    if spent(m, tree_targets.len().saturating_mul(dir_pat.len() * 2)) {
                        return None;
                    }
                    if let Some((_, _, fam)) = tree_targets
                        .iter()
                        .find(|(tree_rel, t_abs, _)| mt.is_match(tree_rel) || mt.is_match(t_abs))
                    {
                        return Some(fam);
                    }
                }
            }
        }
        None
    }

    /// Raw-text check: home-anchored credential paths and Atrium's data.
    fn raw_hit(&self, text: &str, m: &mut ComputeBudget) -> Option<&'static str> {
        if spent(m, text.len().saturating_mul(2)) || spent_alloc(m, text.len().saturating_mul(3)) {
            return None;
        }
        let t: String = text
            .to_lowercase()
            .chars()
            .filter(|c| !matches!(c, '"' | '\'' | '\\'))
            .collect();
        for (form, id) in &self.raw_forms {
            // `contains` is linear in the text, with a bounded factor for the
            // form (two-way search)
            if spent(m, t.len() + form.len()) {
                return None;
            }
            if t.contains(form.as_str()) {
                return Some(id);
            }
        }
        if spent_alloc(m, self.home.len() + 6) {
            return None;
        }
        let home_ssh = format!("{}/.ssh/", self.home);
        for anchor in ["~/.ssh/", "$home/.ssh/", "${home}/.ssh/", home_ssh.as_str()] {
            if Self::raw_ssh_names(&t, anchor, true, m)? > 0 {
                return Some("credential-read");
            }
        }
        None
    }

    /// `raw_hit`'s text as it reads it: lowercased, with no quote
    /// characters or backslashes. Charged first; `None` once spent.
    fn raw_normal(text: &str, m: &mut ComputeBudget) -> Option<String> {
        if spent(m, text.len().saturating_mul(2)) || spent_alloc(m, text.len().saturating_mul(3)) {
            return None;
        }
        Some(
            text.to_lowercase()
                .chars()
                .filter(|c| !matches!(c, '"' | '\'' | '\\'))
                .collect(),
        )
    }

    /// The `~/.ssh/` names after `anchor` in `t` (already normal), counted:
    /// a private key's name, not a public or readable file. With `first` it
    /// stops at the first one. `None` once the budget is spent.
    ///
    /// The text is read once for all its names (issue 48): the look for
    /// `anchor` is charged first, the bytes after the first name (the rest
    /// of the look, and where each name ends) when that name isn't enough,
    /// and each name after that by itself.
    fn raw_ssh_names(t: &str, anchor: &str, first: bool, m: &mut ComputeBudget) -> Option<usize> {
        if spent(m, 2 * t.len() + anchor.len()) {
            return None;
        }
        let mut n = 0;
        let mut from = 0;
        let mut ends = [0; 2];
        let mut rest_charged = false;
        while let Some(i) = t[from..].find(anchor) {
            // `i` is where `anchor` starts and `anchor` is whole chars, so
            // `from` is a char boundary
            from += i + anchor.len();
            if Self::ssh_private_at(t, from, &mut ends) {
                n += 1;
                if first {
                    return Some(n);
                }
            }
            let rest = if rest_charged {
                0
            } else {
                2 * (t.len() - from)
            };
            rest_charged = true;
            if spent(m, rest + anchor.len()) {
                return None;
            }
        }
        Some(n)
    }

    /// Whether the name at `start` in `t` (just after a `~/.ssh/` anchor) is
    /// a private key's, not a public or readable file. The name is read
    /// twice, ending at a blank or ``; | & ) ` `` and also at `< > (` (M1-57
    /// round 2, review round 1, finding 4: `id_rsa<.pub` is `id_rsa` read
    /// from `.pub`), and either private reading counts, so the second
    /// reading only adds hits (`~/.ssh/(id_rsa)` stays one). Allocates
    /// nothing; the caller charges reading it.
    ///
    /// `ends` holds where each reading of the name before this one ended
    /// (zeros at first). A name that starts inside that one ends where it
    /// did, so names read in the text's order read each byte once.
    fn ssh_private_at(t: &str, start: usize, ends: &mut [usize; 2]) -> bool {
        let private = |name: &str| {
            !name.is_empty()
                && !(name.ends_with(".pub")
                    || name.starts_with("known_hosts")
                    || name == "config"
                    || name == "authorized_keys")
        };
        [false, true].into_iter().zip(ends).any(|(more, end)| {
            if *end < start {
                *end = t[start..]
                    .find(|c: char| {
                        c.is_whitespace()
                            || matches!(c, ';' | '|' | '&' | ')' | '`')
                            || (more && matches!(c, '<' | '>' | '('))
                    })
                    .map_or(t.len(), |i| start + i);
            }
            private(&t[start..*end])
        })
    }

    /// D-210 (§6, §11 item 9): `raw_hit` on a call read in full, where a
    /// form found only inside the call's pattern words (`patterns`,
    /// `Hooks::pattern_words`) is no hit: `grep '~/.npmrc' f`. Each form
    /// (and each `~/.ssh/` private name) is counted in the text and in the
    /// pattern words; the text hits when it holds more of them than the
    /// patterns do, so a path operand with the same text as a pattern
    /// (`grep '~/.npmrc' ~/.npmrc`) still hits here, as P2 also finds it.
    /// Charged as it runs (§8). M1-57 round 3 (review round 2, finding 5):
    /// the text's hits are counted first, and with none the patterns are
    /// not read at all (`grep` with 2,000 `-e a` read each against the
    /// whole text); otherwise only a pattern word holding a hitting form
    /// or anchor is read further, and each distinct one is looked for in
    /// the text once, its count kept.
    pub(super) fn raw_hit_outside(
        &self,
        text: &str,
        patterns: &[String],
        m: &mut ComputeBudget,
    ) -> Option<&'static str> {
        if patterns.is_empty() {
            return self.raw_hit(text, m);
        }
        let t = Self::raw_normal(text, m)?;
        // the text's hits: (form, id, count), then (anchor, count)
        let mut forms: Vec<(&str, &'static str, usize)> = vec![];
        for (form, id) in &self.raw_forms {
            if spent(m, t.len() + form.len()) {
                return None;
            }
            let n = t.matches(form.as_str()).count();
            if n > 0 {
                if super::grow(&mut forms, m) {
                    return None;
                }
                forms.push((form.as_str(), id, n));
            }
        }
        if spent_alloc(m, self.home.len() + 6) {
            return None;
        }
        let home_ssh = format!("{}/.ssh/", self.home);
        let mut anchors: Vec<(&str, usize)> = vec![];
        for anchor in ["~/.ssh/", "$home/.ssh/", "${home}/.ssh/", home_ssh.as_str()] {
            let n = Self::raw_ssh_names(&t, anchor, false, m)?;
            if n > 0 {
                if super::grow(&mut anchors, m) {
                    return None;
                }
                anchors.push((anchor, n));
            }
        }
        if forms.is_empty() && anchors.is_empty() {
            return None;
        }
        // the pattern words that hold a hitting form or anchor, in the
        // line's order. A pattern is credited only where the text holds it
        // as written (`$'~/.npm\x72c'` reads differently in the text, so it
        // covers no form there), each at its own place: one cursor goes
        // through the text once (round 4, review round 3, finding 5: one
        // look through the whole text per distinct pattern was quadratic,
        // and spent the budget before `dev`'s checks of the units). A
        // pattern the text doesn't hold after the cursor ends the crediting
        // there: the patterns after it are not credited, so their forms
        // stay hits (it errs toward the hit, never toward Allow).
        let keys = forms.len() + anchors.len();
        let mut ps: Vec<(String, usize)> = vec![];
        let mut pos = 0usize;
        if spent(m, t.len() + 1) {
            return None;
        }
        for p in patterns {
            let q = Self::raw_normal(p, m)?;
            if spent(m, keys.saturating_mul(q.len() + 1)) {
                return None;
            }
            let holds = forms.iter().any(|(f, _, _)| q.contains(f))
                || anchors.iter().any(|(a, _)| q.contains(a));
            if !holds {
                continue;
            }
            // the look from the cursor (the text's bytes are charged once,
            // above), the pattern's own bytes here
            if spent(m, 2 * q.len() + 1) {
                return None;
            }
            let Some(at) = t[pos..].find(q.as_str()) else {
                break;
            };
            pos += at + q.len();
            if super::grow(&mut ps, m) {
                return None;
            }
            ps.push((q, 1));
        }
        let p_bytes: usize = ps.iter().map(|(q, _)| q.len()).sum();
        for (form, id, n) in forms {
            if spent(m, p_bytes + (ps.len() + 1).saturating_mul(form.len())) {
                return None;
            }
            let covered: usize = ps
                .iter()
                .map(|(q, k)| k.saturating_mul(q.matches(form).count()))
                .fold(0, usize::saturating_add);
            if n > covered {
                return Some(id);
            }
        }
        for (anchor, n) in anchors {
            let mut covered = 0usize;
            for (q, k) in &ps {
                let names = Self::raw_ssh_names(q, anchor, false, m)?;
                covered = covered.saturating_add(k.saturating_mul(names));
            }
            if n > covered {
                return Some("credential-read");
            }
        }
        None
    }
}

/// Shell globbing: `*` and `?` don't cross `/` and don't match a leading dot.
struct ShellGlob {
    whole: Option<globset::GlobMatcher>,
    parts: Vec<(bool, Option<globset::GlobMatcher>)>,
}

/// Compiles one pattern, charged by size first (globset's own work is
/// linear in the pattern, with a bounded factor).
fn compile_glob(
    p: &str,
    literal_separator: bool,
    m: &mut ComputeBudget,
) -> Option<Result<globset::GlobMatcher, ()>> {
    if spent(m, p.len().saturating_mul(8).max(8))
        || spent_alloc(m, p.len().saturating_mul(16).max(64))
    {
        return None;
    }
    // A compiled matcher is a pure function of `(p, literal_separator)`, so
    // it is kept per thread and reused (P5 round 6, timing: compiling was
    // most of the best-effort pass). The charge above is the same whether
    // it is compiled or reused, so budgets and exhaustion don't change.
    GLOB_CACHE.with(|c| {
        let mut c = c.borrow_mut();
        let map = &mut c[usize::from(literal_separator)];
        if let Some(g) = map.get(p) {
            return Some(g.clone());
        }
        let g = GlobBuilder::new(p)
            .literal_separator(literal_separator)
            .build()
            .map(|g| g.compile_matcher())
            .map_err(|_| ());
        if map.len() >= GLOB_CACHE_ENTRIES {
            map.clear();
        }
        map.insert(p.to_owned(), g.clone());
        Some(g)
    })
}

/// Entries kept per map of [`GLOB_CACHE`] before it is emptied (a bound on
/// memory; the cache holds no call's state).
const GLOB_CACHE_ENTRIES: usize = 4096;

type GlobMap = HashMap<String, Result<globset::GlobMatcher, ()>>;

std::thread_local! {
    /// Compiled matchers by pattern, `[literal_separator = false, true]`.
    static GLOB_CACHE: std::cell::RefCell<[GlobMap; 2]> =
        std::cell::RefCell::new([HashMap::new(), HashMap::new()]);
}

impl ShellGlob {
    fn new(pattern: &str, m: &mut ComputeBudget) -> Self {
        let compile = |p: &str, m: &mut ComputeBudget| match compile_glob(p, true, m) {
            Some(Ok(g)) => Some(g),
            _ => None,
        };
        if pattern.contains("**") {
            return Self {
                whole: compile(pattern, m),
                parts: vec![],
            };
        }
        Self {
            whole: None,
            parts: pattern
                .split('/')
                .map(|c| (c.starts_with('.'), compile(c, m)))
                .collect(),
        }
    }

    fn is_match(&self, probe: &str, m: &mut ComputeBudget) -> bool {
        if spent(m, probe.len().saturating_mul(4)) {
            return false;
        }
        if let Some(w) = &self.whole {
            return w.is_match(probe);
        }
        if self.parts.is_empty() {
            return false;
        }
        // the component count first, with no allocation (P5 round 6,
        // timing): the same answer as comparing the collected components
        probe.split('/').count() == self.parts.len()
            && self
                .parts
                .iter()
                .zip(probe.split('/'))
                .all(|((dot, g), q)| {
                    (*dot || !q.starts_with('.')) && g.as_ref().is_some_and(|g| g.is_match(q))
                })
    }
}

// ---------------------------------------------------------------------------
// The checks
// ---------------------------------------------------------------------------

pub(super) const DOWNLOADERS: &[&str] = &["curl", "wget", "fetch"];
pub(super) const PRIV: &[&str] = &["sudo", "sudoedit", "su", "doas", "pkexec", "run0"];

/// `cmd` is the word as written: `is_shell` folds its name itself and
/// matches `$SHELL`-style words as written (P5 round 4: passing the folded
/// name lost `curl x | $SHELL`).
fn is_interpreter(cmd: &str, m: &mut ComputeBudget) -> bool {
    let b = base(cmd, m);
    shell::is_shell(cmd, m)
        || b.starts_with("python")
        || matches!(
            &*b,
            "perl" | "ruby" | "node" | "deno" | "bun" | "php" | "lua" | "osascript" | "pwsh"
        )
}

/// `env`: how the texts of `env -S` in its code are read (issue 109).
pub(super) fn reads_stdin_as_code(eff: &[String], env: EnvRead, m: &mut ComputeBudget) -> bool {
    reads_stdin_as_code_at(eff, 0, env, m)
}

fn reads_stdin_as_code_at(eff: &[String], depth: u8, env: EnvRead, m: &mut ComputeBudget) -> bool {
    let Some(first) = eff.first() else {
        return false;
    };
    if depth > 4 {
        return true;
    }
    if spent(m, strings_bytes(eff)) {
        return false;
    }
    let b = base(first, m);
    let args = &eff[1..];
    if shell::reads_stdin_as_script(eff, m) {
        return true;
    }
    if matches!(&*b, "source" | ".") {
        return args
            .first()
            .is_some_and(|a| matches!(a.as_str(), "/dev/stdin" | "/dev/fd/0" | "-"));
    }
    // `| s$(echo h)`: a word built by running something may name a shell;
    // `| $X -s`: a command named by a variable, told to read a script
    // a word built by a substitution that names a program plainly is read
    // as that program (`$(which python3)`: an interpreter, round 6 item 6)
    if !is_interpreter(first, m) && shell::has_command_substitution(first, m) {
        return match shell::substituted_program(first, m) {
            None => true,
            Some(name) => {
                // then the wrappers in front of what it names (`$(which env)
                // sh`, `$(which timeout) 5 bash`: round 7 item 5)
                let mut e = shell::own_vec(eff, m);
                if e.is_empty() {
                    return false;
                }
                e[0] = name;
                let (u, unknown) = shell::unwrap_checked(&e, m);
                unknown
                    || (!u.is_empty()
                        && !spent(m, strings_bytes(&u))
                        && u != eff
                        && reads_stdin_as_code_at(&u, depth + 1, env, m))
            }
        };
    }
    if !is_interpreter(first, m) && shell::maybe_shell(first, m) {
        return args.iter().any(|a| a == "-" || a == "-s");
    }
    if b == "eval" || !is_interpreter(first, m) {
        return false;
    }
    if args.iter().any(|a| a == "-" || a == "-s") {
        return true;
    }
    // For a shell only `-c` means code follows; `-e`, `-E`, `-m` are options.
    let shell = shell::is_shell(first, m);
    let code_flag = args.iter().any(|a| {
        // `a` starts with the one-byte `-`, so `a[1..]` is a char boundary
        a.starts_with('-')
            && !a.starts_with("--")
            && a.len() > 1
            && a[1..]
                .chars()
                .any(|c| c == 'c' || (!shell && matches!(c, 'e' | 'E' | 'm')))
            || (!shell && matches!(a.as_str(), "--eval" | "--command" | "--print"))
    });
    if code_flag {
        // `sh -c bash`, `script -c bash f`, `flock -c bash l` (unwrapped to
        // `sh -c …`): the code given may itself read the script on stdin
        // (round 8 blocker 3)
        if !shell {
            return false;
        }
        for code in shell::shell_c_codes(eff, m) {
            let (l, _) = shell::lex_as(&code, env, m);
            for u in &l.units {
                for e in u.readings() {
                    if reads_stdin_as_code_at(e, depth + 1, env, m) {
                        return true;
                    }
                }
            }
        }
        return false;
    }
    // `bash -o pipefail`: the option's value isn't a script
    let mut positional = false;
    let mut k = 0;
    while k < args.len() {
        let a = args[k].as_str();
        if shell && matches!(a, "-o" | "+o" | "-O" | "+O") {
            k += 2;
            continue;
        }
        if !a.starts_with('-') && !a.starts_with('+') {
            positional = true;
        }
        k += 1;
    }
    !positional
}

/// `dev`'s gate `recursive_reader`: commands that read every file below a
/// folder they are given. `grep` counts when a recursive flag is present or
/// its options can't be read (`dev` used its Home parser, which returned
/// `None` for those; this reads the recursive spellings directly).
fn recursive_reader(eff: &[String], m: &mut ComputeBudget) -> bool {
    let Some(first) = eff.first() else {
        return false;
    };
    if spent(m, strings_bytes(eff)) {
        return false;
    }
    match &*base(first, m) {
        "rg" | "ag" | "ack" | "rgrep" | "find" => true,
        // `dev`'s `engine::search_roots(false, …).is_none_or(|s| s.recursive)`
        // (P5 round 6; review 5, finding 5): options read with grep's table,
        // so `--` and option values end the options (`grep -- -r vault`,
        // `grep -e -r vault` search nothing recursively); an option it
        // doesn't know counts as recursive
        "grep" | "egrep" | "fgrep" | "zgrep" | "ggrep" => {
            grep_recursive(&eff[1..]).is_none_or(|r| r)
        }
        _ => false,
    }
}

/// `dev`'s grep option tables (`engine.rs` at `5c4d154f`).
const GREP_BOOL_S: &str = "ivnclLoqswxhHEFGPaIrRzZbTUy0123456789";
const GREP_VAL_S: &str = "emABCdD";
const GREP_BOOL_L: &[&str] = &[
    "ignore-case",
    "no-ignore-case",
    "invert-match",
    "line-number",
    "count",
    "files-with-matches",
    "files-without-match",
    "only-matching",
    "quiet",
    "silent",
    "no-messages",
    "word-regexp",
    "line-regexp",
    "no-filename",
    "with-filename",
    "extended-regexp",
    "fixed-strings",
    "basic-regexp",
    "perl-regexp",
    "text",
    "null-data",
    "null",
    "byte-offset",
    "initial-tab",
    "recursive",
    "dereference-recursive",
    "no-group-separator",
    // `--color[=WHEN]`: a bare one takes no next word (M2S1-06 round 7,
    // finding 2; `dev` listed it with the value options)
    "color",
    "colour",
];
const GREP_VAL_L: &[&str] = &[
    "regexp",
    "max-count",
    "after-context",
    "before-context",
    // only GNU `grep`'s takes the next word ([`grep_recursive`])
    "context",
    "directories",
    "devices",
    "include",
    "exclude",
    "exclude-dir",
    "label",
    "binary-files",
    "group-separator",
];

/// `dev`'s `engine::roots_of(false, false, args)`, its `recursive` answer
/// only: `Some(recursive)`, or `None` for an option the table doesn't know,
/// `-`, or `-R`/`--dereference-recursive` (which `dev` returned as `None`
/// too). The caller (`recursive_reader`) bounds the work: `args` were
/// charged by size.
///
/// macOS `grep` takes `--context[=NUM]`, GNU `--context NUM` (issue 28), so
/// a line with a bare one is read as GNU reads it, as `dev` did, and then as
/// macOS does: it searches recursively if either reading does. Two readings
/// at most, each linear in the size charged.
fn grep_recursive(args: &[String]) -> Option<bool> {
    match grep_recursive_as(args, true)? {
        (false, true) => grep_recursive_as(args, false).map(|(recursive, _)| recursive),
        (recursive, _) => Some(recursive),
    }
}

/// [`grep_recursive`] in one build's reading: whether a bare `--context`
/// takes the next word. The second answer is whether one was read.
fn grep_recursive_as(args: &[String], context_takes_next: bool) -> Option<(bool, bool)> {
    let mut recursive = false;
    let mut bare_context = false;
    let mut i = 0;
    let mut dd = false;
    while i < args.len() {
        let a = &args[i];
        i += 1;
        if dd || !a.starts_with('-') || a == "-" {
            if a == "-" {
                return None;
            }
            continue;
        }
        if a == "--" {
            dd = true;
        } else if let Some(rest) = a.strip_prefix("--") {
            let (name, has_val) = match rest.split_once('=') {
                Some((n, _)) => (n, true),
                None => (rest, false),
            };
            if name.len() >= 3 && "dereference-recursive".starts_with(name) {
                return None;
            }
            if matches!(name, "recursive" | "dereference-recursive" | "directories")
                || (name.len() >= 3
                    && ("recursive".starts_with(name)
                        || "dereference-recursive".starts_with(name)
                        || "directories".starts_with(name))
                    && !GREP_BOOL_L.contains(&name)
                    && !GREP_VAL_L.contains(&name))
            {
                recursive = true;
            }
            if GREP_VAL_L.contains(&name) {
                let bare = !has_val && name == "context";
                bare_context |= bare;
                if !has_val && (!bare || context_takes_next) {
                    i += 1;
                }
            } else if !GREP_BOOL_L.contains(&name) {
                return None;
            }
        } else {
            // `a` starts with the one-byte `-`; no allocation (`dev`
            // collected the chars)
            let cluster = &a[1..];
            for (k, c) in cluster.char_indices() {
                if c == 'R' {
                    return None;
                }
                if matches!(c, 'r' | 'd') {
                    recursive = true;
                }
                if GREP_VAL_S.contains(c) {
                    if k + c.len_utf8() == cluster.len() {
                        i += 1;
                    }
                    break;
                } else if !GREP_BOOL_S.contains(c) {
                    return None;
                }
            }
        }
    }
    Some((recursive, bare_context))
}

/// `dev`'s gate `tree_walker`: commands that copy or archive whole trees.
fn tree_walker(eff: &[String], m: &mut ComputeBudget) -> bool {
    let Some(first) = eff.first() else {
        return false;
    };
    let args = &eff[1..];
    if spent(m, strings_bytes(args).saturating_mul(2)) {
        return false;
    }
    let short = |letters: &[char]| {
        args.iter().any(|a| {
            // `a` starts with the one-byte `-`
            a.starts_with('-')
                && !a.starts_with("--")
                && a[1..].chars().any(|c| letters.contains(&c))
        })
    };
    let long = |names: &[&str]| {
        args.iter().any(|a| {
            names
                .iter()
                .any(|n| a == n || a.strip_prefix(n).is_some_and(|r| r.starts_with('=')))
        })
    };
    match &*base(first, m) {
        "rsync" | "tar" | "bsdtar" | "gtar" | "mv" | "ditto" | "pax" | "cpio" | "7z" | "7za"
        | "rclone" => true,
        "cp" | "gcp" | "scp" => short(&['r', 'R', 'a']) || long(&["--recursive", "--archive"]),
        "rm" | "grm" => short(&['r', 'R']) || long(&["--recursive"]),
        "zip" => short(&['r', 'R']) || long(&["--recurse-paths"]),
        _ => false,
    }
}

fn is_executor(eff: &[String], m: &mut ComputeBudget) -> bool {
    eff.first().is_some_and(|f| {
        let b = base(f, m);
        is_interpreter(f, m) || matches!(&*b, "eval" | "source" | ".")
    })
}

fn contains_downloader(body: &str, env: EnvRead, m: &mut ComputeBudget) -> bool {
    let (l, _) = shell::lex_as(body, env, m);
    l.units.iter().any(|u| {
        u.eff
            .first()
            .is_some_and(|f| DOWNLOADERS.contains(&&*base(f, m)))
    })
}

fn force_push(eff: &[String], m: &mut ComputeBudget) -> bool {
    use crate::policy::v4::tools::options::{self, Lists, WordRead};
    // D-231 (M1-59 round 3, finding 3): one reader. git's global options,
    // its subcommand and `push`'s options are read as P3 reads them
    // (`options.rs`, `GIT_GLOBAL_OPTIONS` and `GIT_PUSH_OPTIONS`: their
    // abbreviations, clusters and values), the program named in any case.
    // Exhaustion is spent budget: the caller stops. Only git is read (§8:
    // no allocation for the other listed tools, D-233's `cat x`).
    let Some(first) = eff.first() else {
        return false;
    };
    if !matches!(options::lists_of(first.as_bytes(), m), Ok(Some(Lists::Git))) {
        return false;
    }
    let Ok(Some((read, Lists::Git))) = options::read_strings(eff, m) else {
        return false;
    };
    let Some(at) = read.git_sub else {
        return false;
    };
    if !eff[at].eq_ignore_ascii_case("push") {
        return false;
    }
    // every word is read a bounded number of times below
    if spent(m, strings_bytes(eff).saturating_mul(4))
        || spent_alloc(m, eff.len().saturating_mul(2 * std::mem::size_of::<&str>()))
    {
        return false;
    }
    let mut force = read.has_any(&[
        "--force",
        "--force-with-lease",
        "--force-if-includes",
        "--mirror",
    ]);
    let mut implicit = read.has_any(&["--all", "--tags", "--branches", "--prune", "--mirror"]);
    let mut repo = read.has_any(&["--repo"]);
    // The operands, and those that are surely not the value of an unlisted
    // option that takes the next word (`--receive-pack <program>`,
    // `--exec <program>`, as before D-231): a refspec is checked in either
    // reading, so the doubt only adds hits.
    let mut positional: Vec<&str> = vec![];
    let mut surely: Vec<&str> = vec![];
    let mut after_unknown = false;
    for (j, (r, _)) in read.words.iter().enumerate().skip(at + 1) {
        let w = eff[j].as_str();
        match r {
            WordRead::Operand => {
                positional.push(w);
                // M1 gate round 3, finding 7: the word after a bare
                // `--recurse-submodules` is its value in git 2.56 and an
                // operand in older git: read both ways
                if !after_unknown && !read.doubt_next.contains(&j) {
                    surely.push(w);
                }
                after_unknown = false;
            }
            WordRead::Unknown => {
                // what an unlisted option may be, as before D-231: a short
                // cluster with `f`, a prefix of a forcing, implicit or
                // `--repo` option (`--for`, `--mirr`), or one that takes
                // the next word
                after_unknown = false;
                if let Some(name) = w.strip_prefix("--") {
                    let (name, joined) = match name.split_once('=') {
                        Some((n, _)) => (n, true),
                        None => (name, false),
                    };
                    let pfx = |full: &str| name.len() >= 2 && full.starts_with(name);
                    force |= ["force", "force-with-lease", "force-if-includes", "mirror"]
                        .iter()
                        .any(|f| pfx(f));
                    implicit |= ["all", "tags", "branches", "prune", "mirror"]
                        .iter()
                        .any(|f| pfx(f));
                    repo |= name.len() >= 3 && "repo".starts_with(name);
                    after_unknown = !joined
                        && ((!name.is_empty() && "exec".starts_with(name))
                            || (name.len() >= 4 && "receive-pack".starts_with(name)));
                } else if w[1..].contains('f') {
                    // `w` starts with the one-byte `-`: `w[1..]` is a boundary
                    force = true;
                }
            }
            _ => after_unknown = false,
        }
    }
    // `--repo` names the remote, so every operand is a refspec (M1 gate
    // round 2, Neon finding 6); else the first one is the remote
    fn refspecs_of<'p, 's>(p: &'p [&'s str], repo: bool) -> &'p [&'s str] {
        if repo {
            p
        } else if p.len() > 1 {
            &p[1..]
        } else {
            &[]
        }
    }
    let refspecs = refspecs_of(&positional, repo);
    let sure = refspecs_of(&surely, repo);
    let check = |spec: &str| -> bool {
        // true = blocked
        let s = spec.strip_prefix('+').unwrap_or(spec);
        let dst = match s.split_once(':') {
            Some((_, d)) => d,
            None => s,
        };
        if dst.is_empty() || dst == "HEAD" || dst.contains(['*', '?', '[']) {
            return true;
        }
        let branch = match dst.strip_prefix("refs/heads/") {
            Some(b) => b,
            None if dst.starts_with("refs/") => return true,
            None => dst,
        };
        matches!(branch, "main" | "master" | "dev" | "develop" | "trunk")
            || branch.starts_with("release/")
    };
    if force {
        return implicit
            || refspecs.is_empty()
            || sure.is_empty()
            || refspecs.iter().any(|s| check(s));
    }
    refspecs.iter().any(|s| s.starts_with('+') && check(s))
}

fn rm_recursive(eff: &[String], m: &mut ComputeBudget) -> Option<Vec<String>> {
    if eff.first().map(|f| base(f, m)).as_deref() != Some("rm") {
        return None;
    }
    if spent(m, strings_bytes(eff).saturating_mul(2)) {
        return None;
    }
    let mut rec = false;
    let mut targets = vec![];
    let mut dd = false;
    for w in &eff[1..] {
        if dd || !w.starts_with('-') || w == "-" {
            targets.push(own(w, m));
        } else if w == "--" {
            dd = true;
        } else if (w.starts_with("--")
            && w.len() >= 3
            && "--recursive".starts_with(w.split('=').next().unwrap_or(w)))
            // `w` starts with the one-byte `-`, so `w[1..]` is a char boundary
            || (!w.starts_with("--") && w[1..].contains(['r', 'R']))
        {
            rec = true;
        }
    }
    rec.then_some(targets)
}

/// `find … -delete`: its roots, and whether the expression has any filter.
fn find_delete(eff: &[String], m: &mut ComputeBudget) -> Option<(Vec<String>, bool)> {
    if eff.first().map(|f| base(f, m)).as_deref() != Some("find") {
        return None;
    }
    if spent(m, strings_bytes(eff)) || !eff.iter().any(|a| a == "-delete") {
        return None;
    }
    let (roots, j) = shell::find_roots(eff, m);
    let mut filtered = false;
    let mut k = j;
    while k < eff.len() {
        match eff[k].as_str() {
            "-delete" | "-depth" => {}
            "-maxdepth" | "-mindepth" => k += 1,
            _ => filtered = true,
        }
        k += 1;
    }
    Some((roots, filtered))
}

struct Ctx<'a> {
    facts: &'a CallFacts<'a>,
    a: &'a Analysis,
    s: &'a Sensitive,
    /// One per unit of `a`, built once (P5 round 5).
    units: Vec<UnitFacts<'a>>,
    /// `real_cwds`: per unit, `dev`'s cwds as P2 resolves them on disk
    /// (empty on a call read in full).
    real: Vec<Rc<Vec<PathBuf>>>,
    /// `Ctx::through_links`'s resolutions, each path (and reading: as a
    /// literal or as a glob) once.
    linked: std::cell::RefCell<[HashMap<PathBuf, Rc<[PathBuf]>>; 2]>,
    /// The empty answer of `Ctx::through_links`, shared (one allocation).
    no_links: Rc<[PathBuf]>,
    /// `Ctx::at_start`: some unit of the text changes directory.
    moves: std::cell::OnceCell<bool>,
    /// `Ctx::positions`, per unit asked for.
    positions: std::cell::RefCell<HashMap<usize, Rc<Positions<'a>>>>,
}

/// Where each text stands among a unit's argv words.
type Positions<'a> = HashMap<&'a str, Rc<Vec<usize>>>;

/// D-217 sweep (M1-52 round 23; Neon round 22, finding 1): on a call not
/// read in full, P2 follows no `cd` it can't model (D-201), while `dev`'s
/// walk follows one lexically, so after `cd link` it names `proj/link/…`,
/// never the folder the link reaches. Each of `dev`'s cwds for a unit
/// (other than the starting folder) is also read as P2 resolves it on disk,
/// links followed: one more cwd for the unit's relative and `./~…`
/// readings (`target_paths_of`, as P2's own cwds, D-207), which only adds
/// paths. Each distinct folder is resolved once (a table, its hashing and
/// the escaped copy charged first; P2's resolution charges itself). Empty
/// on a call read in full, under `fixed_cwd`, and without P2's resolver.
fn real_cwds(facts: &CallFacts<'_>, a: &Analysis, m: &mut ComputeBudget) -> Vec<Rc<Vec<PathBuf>>> {
    let Some(x) = facts.hooks.expand else {
        return vec![];
    };
    if facts.hooks.read_in_full || a.fixed_cwd {
        return vec![];
    }
    // the units that run in the same directories share one list (M1-67):
    // each list is read once, here and below
    let key = |c: &CwdState| Rc::as_ptr(c.list());
    let set = 2 * std::mem::size_of::<*const words::DirList>() + 1;
    if spent(m, a.unit_cwd.len() + 1) || spent_alloc(m, a.unit_cwd.len() * set) {
        return vec![];
    }
    let mut lists = HashSet::with_capacity(a.unit_cwd.len());
    // nothing to read unless some unit may be in a folder other than the
    // start (Neon round 23, finding 5): each comparison with the start reads
    // up to the candidate's bytes, charged first (Neon round 24, finding 5)
    let mut elsewhere = false;
    for c in &a.unit_cwd {
        if !lists.insert(key(c)) {
            continue;
        }
        let bytes: usize = c.as_slice().iter().map(|p| p.as_os_str().len() + 1).sum();
        if spent(m, bytes + 1) {
            return vec![];
        }
        elsewhere = elsewhere || c.as_slice().iter().any(|p| *p != a.start);
    }
    if !elsewhere {
        return vec![];
    }
    let mut out: Vec<Rc<Vec<PathBuf>>> = vec![];
    let mut of_list: HashMap<*const words::DirList, Rc<Vec<PathBuf>>> = HashMap::new();
    let mut table: HashMap<&PathBuf, Vec<PathBuf>> = HashMap::new();
    for c in &a.unit_cwd {
        if super::grow(&mut out, m) {
            return out;
        }
        if let Some(v) = of_list.get(&key(c)) {
            out.push(Rc::clone(v));
            continue;
        }
        let mut v: Vec<PathBuf> = vec![];
        for p in c.as_slice() {
            let len = p.as_os_str().len();
            if spent(m, len + 1) {
                return out;
            }
            if *p == a.start {
                continue;
            }
            if !table.contains_key(p) {
                // the folder as a literal pattern: each glob-special
                // character escaped (`GlobExpand`'s reading of `\`)
                if spent_alloc(m, 2 * len + 2) {
                    return out;
                }
                let mut pat = String::with_capacity(2 * len);
                for ch in p.to_string_lossy().chars() {
                    if ch.is_ascii() && glob_special(ch as u8) {
                        pat.push('\\');
                    }
                    pat.push(ch);
                }
                let found = x.matches(Path::new(&pat), m);
                // the slot, and the table's growth that may copy it
                if spent_alloc(
                    m,
                    2 * (std::mem::size_of::<(&PathBuf, Vec<PathBuf>)>() + 16),
                ) {
                    return out;
                }
                table.insert(p, found);
            }
            for r in table.get(p).into_iter().flatten() {
                // each folder once per unit: the comparisons with `p` and
                // those kept, each up to `r`'s bytes, charged first (Neon
                // round 24, finding 5)
                let cmp = (v.len() + 1).saturating_mul(r.as_os_str().len() + 1);
                if spent(m, cmp) {
                    return out;
                }
                if *r == *p || v.contains(r) {
                    continue;
                }
                if super::grow(&mut v, m) || spent_alloc(m, r.as_os_str().len()) {
                    return out;
                }
                v.push(r.clone());
            }
        }
        if spent_alloc(m, 2 * set + 3 * std::mem::size_of::<Vec<PathBuf>>()) {
            return out;
        }
        let v = Rc::new(v);
        of_list.insert(key(c), Rc::clone(&v));
        out.push(v);
    }
    out
}

/// What `check` reads about a unit for each of its uses, computed once per
/// unit (P5 round 5, timing: `dev` recomputed the command name, and whether
/// the command walks trees, for every use of the unit).
struct UnitFacts<'a> {
    /// `dev`'s gate `recursive_reader || tree_walker`.
    walks: bool,
    /// Plain `ls` (not walking): `dev`'s gate skipped its globs in
    /// `in_trees` ("`ls proj/*` only names what it lists").
    lister: bool,
    /// The exact model's facts for the unit's argv words (review 4, finding
    /// 3): its own exact unit's, or the additive merge (round 17).
    hooks: Option<HookView<'a>>,
    /// The exact model's facts for the unit as a whole, with `hooks`
    /// (M1-52 round 9, D-207).
    paths: Option<&'a UnitPaths>,
    /// `hooks` and `paths` are those of the exact unit at the unit's origin
    /// (round 17): only then do they hold readings that remove a hit, and
    /// only then do `paths` resolve the unit's redirect targets.
    exact: bool,
    /// For a `find -exec` unit (`Unit::exec_roots`), which the exact model
    /// has no unit for: the facts of the `find` it came from, the closest
    /// `find` before it, whose cwds its `{}` roots are read at (D-207).
    exec_paths: Option<&'a UnitPaths>,
    /// For a `find -exec` unit: the index of that `find` unit, whose glob
    /// words' established matches it also reads (round 10, finding 4:
    /// `find vic*/dir -exec rm -rf {} +`, `find . -exec shred dev* \;`).
    exec_find: Option<usize>,
    /// The texts of the unit's marked argv words and redirect targets
    /// (`Unit::tilde`, M1-52 round 19): a leading `~` in them also reads
    /// literally (`marked`). Built once, only for a unit with a marked word
    /// (only on a call not read in full, D-212); `None` otherwise.
    /// A text in it only adds the literal reading (round 21).
    marked: Option<HashSet<String>>,
}

/// `UnitFacts::marked` for unit `x`. `Ok(None)` when no word is marked,
/// `Err` when the budget is spent (the caller stops); the scan, the copies
/// and the set are charged first (§8).
fn marked_texts(x: &Unit, m: &mut ComputeBudget) -> Result<Option<HashSet<String>>, ()> {
    if x.tilde.is_empty() {
        return Ok(None);
    }
    let text = |at: &TildeAt| match *at {
        TildeAt::Argv(k) => x.seg.argv.get(k).map(String::as_str),
        TildeAt::Redirect(k) => x.seg.redirects.get(k).map(|r| r.target.as_str()),
    };
    if spent(m, x.tilde.len() + 1) {
        return Err(());
    }
    let bytes: usize = x
        .tilde
        .iter()
        .filter_map(|(at, _)| text(at))
        .map(str::len)
        .sum();
    let slot = std::mem::size_of::<String>() + 16;
    if spent(m, bytes.saturating_mul(2))
        || spent_alloc(m, bytes + x.tilde.len().saturating_mul(2 * slot))
    {
        return Err(());
    }
    let mut set = HashSet::with_capacity(x.tilde.len());
    for (at, _) in &x.tilde {
        if let Some(w) = text(at) {
            set.insert(w.to_string());
        }
    }
    Ok(Some(set))
}

/// The exact model's word facts a `dev` unit reads (round 17): word `k` of
/// its `seg.argv`, for `k >= k0`, reads `words[skip + k - k0]`; `same_as`
/// indexes `words`.
#[derive(Clone, Copy)]
struct HookView<'a> {
    k0: usize,
    skip: usize,
    words: &'a [WordHook],
}

impl<'a> HookView<'a> {
    /// The facts for word `k` of the unit's `seg.argv`, as recorded.
    fn get(&self, k: usize) -> Option<&'a WordHook> {
        self.words
            .get(self.skip.checked_add(k.checked_sub(self.k0)?)?)
    }

    /// `get`, following a repeat to the word it repeats (`same_as`; round
    /// 11, findings 1, 2 and 4).
    fn resolved(&self, k: usize) -> Option<&'a WordHook> {
        let h = self.get(k)?;
        Some(h.same_as.and_then(|s| self.words.get(s)).unwrap_or(h))
    }

    /// The facts from word `start` (`>= k0`) of `seg.argv` on.
    fn tail_from(&self, start: usize) -> &'a [WordHook] {
        start
            .checked_sub(self.k0)
            .and_then(|d| self.words.get(self.skip.checked_add(d)?..))
            .unwrap_or_default()
    }
}

/// The exact unit `x` is matched to (M1-52 round 17): the one at its origin
/// (`Unit::origin`), whose words agree with `x`'s as text: `x`'s whole argv
/// is the end of the exact unit's argv as written (`X=1 rm`: P1 keeps the
/// assignment, `dev` doesn't; `env dd`: both keep the wrapper). Two
/// commands never start at one byte of one text, so the origin names one
/// command, whichever lexer read it, and the text check keeps a unit both
/// lexers place there but read otherwise from lending readings to it.
///
/// D-209 (round 18): `Hooks::by_origin` holds units only on a line P1 read
/// in full, where both lexers read every word alike; the round 17 rule for
/// wrapper words spelled otherwise (`"/usr/\<newline>bin/env"`) is gone, as
/// such a line is never read in full (Neon round 17, finding 1). Charged;
/// `None` when there is no such unit or the budget is spent.
fn exact_view<'a>(hooks: &'a Hooks<'_>, x: &Unit, m: &mut ComputeBudget) -> Option<ExactMatch<'a>> {
    let o = x.origin?;
    // the lookup's hashing (a fixed-size key) and the comparisons below,
    // each reading the argvs once
    if spent(m, 16 + strings_bytes(&x.seg.argv).saturating_mul(2)) {
        return None;
    }
    let e = hooks.by_origin.get(&o)?;
    let n = x.seg.argv.len();
    // the whole argv is the end of the exact unit's, after exactly the
    // leading assignments `dev` set apart (P1 keeps them in the argv)
    if let Some(skip) = e.argv.len().checked_sub(n)
        && skip == x.seg.assignments.len()
        && e.argv[skip..] == x.seg.argv[..]
    {
        return Some(ExactMatch {
            view: HookView {
                k0: 0,
                skip,
                words: &e.words,
            },
            paths: &e.paths,
        });
    }
    None
}

struct ExactMatch<'a> {
    view: HookView<'a>,
    paths: &'a UnitPaths,
}

fn unit_facts<'a>(
    hooks: &'a Hooks<'_>,
    units: &[Unit],
    m: &mut ComputeBudget,
) -> Option<Vec<UnitFacts<'a>>> {
    if spent_alloc(m, units.len() * std::mem::size_of::<UnitFacts<'_>>()) {
        return None;
    }
    let mut out = Vec::with_capacity(units.len());
    // the closest `find` so far at each text level (its level, index and
    // facts), for the `-exec` units `dev` lists after it (D-207). An exec
    // unit reads the closest one at its own level or above: a `find` that
    // an earlier `-exec` of the same `find` runs (`-exec sh -c 'find ~""'`)
    // is lexed one level deeper, so it never stands for the `find` whose
    // roots a later `-exec rm -rf {}` reads (round 21, Neon round 20,
    // finding 1). Levels strictly rise along the stack, so it holds at most
    // `MAX_DEPTH + 1` entries.
    let mut finds: Vec<(u8, usize, Option<&UnitPaths>)> = vec![];
    for (idx, x) in units.iter().enumerate() {
        let first = x.eff.first().map(|f| base(f, m));
        let walks = recursive_reader(&x.eff, m) || tree_walker(&x.eff, m);
        let lister = !walks && first.as_deref() == Some("ls");
        // hashing and comparing the argv reads each word a bounded number
        // of times
        if spent(m, strings_bytes(&x.eff).saturating_mul(3)) {
            return None;
        }
        // Round 17: every fact that removes a hit (`quoted`, `tilde_literal`,
        // `non_path`, `expanded`) comes only from the exact unit at the
        // unit's origin whose words agree (`exact_view`), never from argv
        // text and occurrence counts (round 16, finding 1: a here-doc
        // delimiter or `"${x:-"…"}"` P1 and `dev` split otherwise). Any other
        // unit (one P1 never produced: `eval`, `| sh`, `find -exec`, or one
        // read otherwise) takes only the additive merge of the exact units
        // with its effective argv, and their cwds (finding 2), which never
        // resolve its redirect targets (`target_paths_in`).
        let (found, paths, exact) = match exact_view(hooks, x, m) {
            Some(e) => (Some(e.view), Some(e.paths), true),
            None if m.is_exhausted() => return None,
            None => {
                // the lookup's hashing, charged first
                if spent(m, strings_bytes(&x.eff) + 1) {
                    return None;
                }
                match hooks.by_eff.get(x.eff.as_slice()) {
                    Some(u) => {
                        let k0 = x.seg.argv.len().checked_sub(x.eff.len());
                        match k0.filter(|&k0| x.seg.argv[k0..] == x.eff[..]) {
                            Some(k0) => (
                                Some(HookView {
                                    k0,
                                    skip: 0,
                                    words: &u.merged,
                                }),
                                Some(&u.merged_paths),
                                false,
                            ),
                            None => (None, None, false),
                        }
                    }
                    None => (None, None, false),
                }
            }
        };
        if spent(m, finds.len() + 1) {
            return None;
        }
        // a `find` deeper than this unit is done: `dev` lists a `find`'s
        // own units (an `-exec`'s payload) before the next unit at its
        // level, so a later `-exec` of the outer `find` never reads one
        // (round 22, Neon round 21, finding 2: `find . -exec sh -c 'find .'
        // \; -exec find lin*/dir -exec rm -rf {} + \;`)
        while finds.last().is_some_and(|f| f.0 > x.level) {
            finds.pop();
        }
        let (exec_paths, exec_find) = if x.exec_roots.is_some() {
            finds
                .iter()
                .rev()
                .find(|f| f.0 <= x.level)
                .map_or((None, None), |&(_, j, p)| (p, Some(j)))
        } else {
            if first.as_deref() == Some("find") {
                while finds.last().is_some_and(|f| f.0 >= x.level) {
                    finds.pop();
                }
                if super::grow(&mut finds, m) {
                    return None;
                }
                finds.push((x.level, idx, paths));
            }
            (None, None)
        };
        let Ok(marked) = marked_texts(x, m) else {
            return None;
        };
        out.push(UnitFacts {
            walks,
            lister,
            hooks: found,
            paths,
            exact,
            exec_paths,
            exec_find,
            marked,
        });
    }
    Some(out)
}

/// What a use takes from the exact model (`Ctx::use_hook`).
struct UseHook<'h> {
    hook: &'h WordHook,
    /// The argv word as written.
    written: &'h str,
    /// Where the use's text starts in `written`, when it is its rest.
    off: Option<usize>,
    /// The use is the whole word.
    whole: bool,
}

/// The hits found so far. A hit is recorded only while the budget is not
/// spent: exhaustion never creates a hit, and one found before it stands
/// (§8). Exhaustion is sticky, so a hit recorded while the budget still has
/// units came from work that ran to the end.
struct Hits {
    ids: Vec<&'static str>,
}

impl Hits {
    fn push(&mut self, id: &'static str, m: &ComputeBudget) {
        if !m.is_exhausted() && !self.ids.contains(&id) {
            self.ids.push(id);
        }
    }

    fn extend(&mut self, ids: impl IntoIterator<Item = &'static str>, m: &ComputeBudget) {
        for id in ids {
            self.push(id, m);
        }
    }
}

/// How a target string is read (round 20, Neon round 19, finding 1): by
/// which unit's words, hooks and cwds, and with which reading of a leading
/// `~`. D-212 (round 21): on a call not read in full, a lookup by
/// text only adds (the home reading always stays, `tilde_readings`, and
/// P2's canonical paths for the text are always read, `target_paths_of`).
#[derive(Clone, Copy)]
struct Target {
    /// The unit whose facts read the string.
    unit: usize,
    /// `target_paths_in`'s `call_wide`.
    call_wide: bool,
    /// The `(literal, home)` reading of a leading `~` the string came with;
    /// `None`: looked up by its text in `unit` (`tilde_readings`), as for
    /// a word of the unit.
    tilde: Option<(bool, bool)>,
    /// P2's canonical paths for the text over the call
    /// (`Hooks::by_word`) are read even when a word of `unit` has this text
    /// (a `{}` root: the `find` unit's own words include it).
    by_word: bool,
}

impl Target {
    /// A word of unit `i` (an argv word, a redirect target).
    fn word(i: usize, call_wide: bool) -> Self {
        Self {
            unit: i,
            call_wide,
            tilde: None,
            by_word: false,
        }
    }

    /// A value split out of a word of unit `i` (`of=`, `--flag=`, `-o=`):
    /// a `~` that is not the word's first byte may be literal to the shell,
    /// so with `literal` (a call not read in full, D-212) it reads
    /// both ways; otherwise it reads home only, as on `dev`. With
    /// `literal` it also reads P2's paths for its text over the call even
    /// when a word of the unit has the same text (round 22, Neon round 21,
    /// finding 3: `eval "patch --output=devlink devlink"`, whose unit has
    /// no facts of its own): a lookup by text never removes paths.
    fn split(i: usize, literal: bool) -> Self {
        Self {
            unit: i,
            call_wide: true,
            tilde: Some((literal, true)),
            by_word: literal,
        }
    }
}

impl<'a> Ctx<'a> {
    fn home(&self) -> &Path {
        self.facts.home
    }

    /// D-212 (M1-52 round 21): the call is not read in full (D-213), so
    /// `dev` reads a `~` with quoting near it both ways, and no lookup by
    /// text removes a reading or P2's canonical paths for the text.
    fn literal(&self) -> bool {
        !self.facts.hooks.read_in_full
    }

    /// M1-57 item 2 (M1-52 round 24's lines without a directory change):
    /// on a call not read in full, `dev`'s lexical path `p` as P2 resolves
    /// it on disk, links followed (`GlobExpand` on `p` as a literal
    /// pattern, each glob-special byte escaped, as `real_cwds` reads a
    /// folder). `dev` expands `$PWD`, `~+` and `$HOME` lexically and reads
    /// an `eval` payload's words with no P2 facts, so `cat $PWD/sshl/id_rsa`
    /// with `sshl` → `~/.ssh` named only `proj/sshl/id_rsa`. Only adds
    /// hits. Empty on a call read in full (P2's exact reading decides
    /// there), under `fixed_cwd` and without P2's resolver. Each path is
    /// resolved once per call (§8): the lookup and the insert hash it, its
    /// text is read (a non-UTF-8 byte may become three) and copied with
    /// escapes, the answer is copied into the table, all charged first;
    /// P2's resolution charges itself.
    fn through_links(&self, p: &Path, m: &mut ComputeBudget) -> Rc<[PathBuf]> {
        self.resolve_links(p, false, m)
    }

    /// `through_links` with `p` read as a glob (round 2, review round 1,
    /// finding 3: `eval 'rm -rf olink*/d'`, whose parent `olink*` names
    /// the link only as a pattern): its matches on disk, links followed.
    fn through_links_glob(&self, p: &Path, m: &mut ComputeBudget) -> Rc<[PathBuf]> {
        self.resolve_links(p, true, m)
    }

    /// Round 3 (review round 2, finding 4): for a delete target `t` written
    /// with a trailing `/`, `/.` or `/..` (any run of them), resolved
    /// lexically to `p`, the path the kernel follows before the trailing
    /// part, and how many `..` it then takes: `link/.` → (`p`, 0),
    /// `link/d/..` → (`p/d`, 1) (`lexical_resolve` dropped the `d/..`).
    /// `None` for a target with no such end, or whose `..` go past the
    /// names written before them. Charged first.
    fn through_target(p: &Path, t: &str, m: &mut ComputeBudget) -> Option<(PathBuf, usize)> {
        // the split of `t`, its look for a `/`, and the copy of `p` with
        // the names put back (round 4, review round 3, finding 6)
        if spent(m, p.as_os_str().len() + 2 * t.len() + 2) {
            return None;
        }
        let mut parts = t.rsplit('/');
        let mut ups = 0usize;
        let mut tail = 0usize;
        let mut first_name = None;
        for c in parts.by_ref() {
            match c {
                "" | "." => tail += 1,
                ".." => {
                    tail += 1;
                    ups += 1;
                }
                name => {
                    first_name = Some(name);
                    break;
                }
            }
        }
        // a trailing `/` (or `/.`, `/..`): the last part is one of them,
        // and a separator is in the text
        if tail == 0 || !t.contains('/') {
            return None;
        }
        // the names the `..` take back, nearest first
        let mut names: Vec<&str> = vec![];
        let mut next = first_name;
        while names.len() < ups {
            match next? {
                "" | "." => {}
                ".." => return None,
                name => {
                    if super::grow(&mut names, m) {
                        return None;
                    }
                    names.push(name);
                }
            }
            next = parts.next();
        }
        let cap = p.as_os_str().len() + t.len() + 2;
        if spent_alloc(m, cap) {
            return None;
        }
        let mut inner = PathBuf::with_capacity(cap);
        inner.push(p);
        for name in names.iter().rev() {
            inner.push(name);
        }
        Some((inner, ups))
    }

    fn resolve_links(&self, p: &Path, glob: bool, m: &mut ComputeBudget) -> Rc<[PathBuf]> {
        let none = || Rc::clone(&self.no_links);
        let Some(x) = self.facts.hooks.expand else {
            return none();
        };
        if !self.literal() || self.a.fixed_cwd {
            return none();
        }
        let len = p.as_os_str().len();
        // the lookup's and the insert's hashing
        if spent(m, 2 * len + 2) {
            return none();
        }
        if let Some(v) = self.linked.borrow()[usize::from(glob)].get(p) {
            return Rc::clone(v);
        }
        // reading the text, and the escaped copy
        if spent(m, 3 * len + 1) || spent_alloc(m, 9 * len + 6) {
            return none();
        }
        let text = p.to_string_lossy();
        let pat: std::borrow::Cow<'_, str> = if glob {
            text
        } else {
            let mut pat = String::with_capacity(2 * text.len() + 2);
            for ch in text.chars() {
                if ch.is_ascii() && glob_special(ch as u8) {
                    pat.push('\\');
                }
                pat.push(ch);
            }
            pat.into()
        };
        let found = x.matches(Path::new(&*pat), m);
        // the answer's copy, the key's copy and the table's slot (and its
        // growth)
        if spent_alloc(
            m,
            found.len() * std::mem::size_of::<PathBuf>()
                + 16
                + len
                + 2 * (std::mem::size_of::<(PathBuf, Rc<[PathBuf]>)>() + 16),
        ) {
            return none();
        }
        let found: Rc<[PathBuf]> = Rc::from(found);
        self.linked.borrow_mut()[usize::from(glob)].insert(p.to_path_buf(), Rc::clone(&found));
        found
    }

    /// M1-57 item 2: whether `dev`'s walk has unit `i` only at the starting
    /// folder, on a text with no unit that changes directory (`cd`,
    /// `pushd`, `popd`, `chdir`): there `dev`'s cwds are guesses, and the
    /// line asks anyway (D-218). Charged first.
    fn at_start(&self, i: usize, m: &mut ComputeBudget) -> bool {
        let moves = *self.moves.get_or_init(|| {
            spent(m, self.a.units.len() + 1)
                || self.a.units.iter().any(|u| {
                    u.eff
                        .first()
                        .is_some_and(|f| matches!(&*base(f, m), "cd" | "pushd" | "popd" | "chdir"))
                })
        });
        if moves {
            return false;
        }
        match self.a.unit_cwd.get(i) {
            Some(c @ CwdState::Known(_)) => {
                let v = c.as_slice();
                v.len() == 1
                    && !spent(m, self.a.start.as_os_str().len() + 1)
                    && v[0] == self.a.start
            }
            _ => false,
        }
    }

    /// M1-57 item 2: whether the folded path `pl` is the call's folder or
    /// below it (`Some(rest)`, as `under`), as written or as P2 resolves
    /// the folder on disk (`through_links`): a resolved path is compared
    /// with the resolved folder, so a folder reached through a link (a
    /// temp folder under `/var` on macOS) is still the folder.
    fn under_cwd<'p>(&self, pl: &'p str, m: &mut ComputeBudget) -> Option<&'p str> {
        let cwd_l = lower(self.facts.cwd, m);
        if let Some(r) = under(pl, &cwd_l) {
            return Some(r);
        }
        for c in self.through_links(self.facts.cwd, m).iter() {
            let cl = lower(c, m);
            if spent(m, cl.len() + 1) {
                return None;
            }
            if let Some(r) = under(pl, &cl) {
                return Some(r);
            }
        }
        None
    }

    fn is_home_or_ancestor(&self, p: &Path, m: &mut ComputeBudget) -> bool {
        let pl = lower(p, m);
        // `self.s.home` is `lower(self.home())`, folded once per call
        under(&self.s.home, &pl).is_some()
    }

    /// The exact model's facts for the effective argv words of unit `i`
    /// that read `word` (review 4, finding 3: per unit, not per spelling).
    /// The wrapper words before `eff` are skipped, while `k0` may start the
    /// facts at them (round 13, finding 3: `~/env rm -rf ''~/env` reads
    /// `rm`'s operand's facts, not the wrapper's).
    ///
    /// Found by the unit's index of its words, so a command with thousands
    /// of operands isn't read again for each (M1-67).
    fn word_hooks<'s>(
        &'s self,
        i: usize,
        word: &'s str,
        m: &mut ComputeBudget,
    ) -> impl Iterator<Item = &'s WordHook> + use<'s, 'a> {
        let found = self.units.get(i).and_then(|f| f.hooks).and_then(|v| {
            let x = self.a.units.get(i)?;
            let at = self.positions(i, m)?;
            let n = x.seg.argv.len();
            let start = v.k0.max(n.saturating_sub(x.eff.len())).min(n);
            if spent(m, word.len() + 1) {
                return None;
            }
            let at = Rc::clone(at.get(word)?);
            (!spent(m, at.len())).then_some((v, at, start))
        });
        found.into_iter().flat_map(|(v, at, start)| {
            (0..at.len()).filter_map(move |n| {
                let k = *at.get(n)?;
                (k >= start).then(|| v.get(k)).flatten()
            })
        })
    }

    /// Unit `i`'s words by text, made once and charged first (§8). `None`
    /// when the budget is spent.
    fn positions(&self, i: usize, m: &mut ComputeBudget) -> Option<Rc<Positions<'a>>> {
        if let Some(at) = self.positions.borrow().get(&i) {
            return Some(Rc::clone(at));
        }
        let a: &'a Analysis = self.a;
        let argv = &a.units.get(i)?.seg.argv;
        // a slot of the table (at most half empty) and a shared list per
        // word, and the units' own table
        let slot = 2 * (std::mem::size_of::<(&str, Rc<Vec<usize>>)>() + 1)
            + std::mem::size_of::<Vec<usize>>()
            + 6 * std::mem::size_of::<usize>();
        if spent(m, strings_bytes(argv) + argv.len() + 1) || spent_alloc(m, (argv.len() + 1) * slot)
        {
            return None;
        }
        let mut at: Positions<'a> = HashMap::with_capacity(argv.len());
        for (k, w) in argv.iter().enumerate() {
            Rc::make_mut(at.entry(w.as_str()).or_default()).push(k);
        }
        let at = Rc::new(at);
        self.positions.borrow_mut().insert(i, Rc::clone(&at));
        Some(at)
    }

    /// The exact model's facts for word `j` of unit `i`'s effective argv
    /// (`eff[j]`), following a repeat to the word it repeats (`same_as`):
    /// by position, not by spelling (round 11, findings 1 and 4). Constant
    /// work.
    fn eff_hook(&self, i: usize, j: usize) -> Option<&WordHook> {
        let v = self.units.get(i)?.hooks?;
        let x = self.a.units.get(i)?;
        let k = x.seg.argv.len().checked_sub(x.eff.len())? + j;
        v.resolved(k)
    }

    /// Whether one of `paths` names a device (`is_device`'s test).
    fn any_device<'p>(paths: impl IntoIterator<Item = &'p PathBuf>, m: &mut ComputeBudget) -> bool {
        paths.into_iter().any(|p| {
            let s = lower(p, m);
            s.starts_with("/dev/")
                && !matches!(
                    s.as_str(),
                    "/dev/null"
                        | "/dev/tty"
                        | "/dev/stdout"
                        | "/dev/stderr"
                        | "/dev/stdin"
                        | "/dev/zero"
                )
                && !s.starts_with("/dev/fd/")
        })
    }

    /// The exact model's facts for the argv word use `u` came from: the
    /// word as written, where `u`'s text starts in it (`off`: `u` is the
    /// rest of the word from there, as for a value read out of `key=value`,
    /// `--flag=value` or a flag cluster; review 5, finding 3), and whether
    /// `u` is the whole word. `None` where the model has none, or where
    /// brace expansion may have moved words (`{` in the argv word).
    fn use_hook(&self, u: &Use) -> Option<UseHook<'_>> {
        let (k, from_word) = match u.src {
            words::Src::Argv(k) => (k, true),
            words::Src::FromArgv(k) => (k, false),
            words::Src::Other | words::Src::Redirect => return None,
        };
        let v = self.units.get(u.unit)?.hooks?;
        let argv = &self.a.units.get(u.unit)?.seg.argv;
        let written = argv.get(k)?;
        if written.contains('{') {
            return None;
        }
        // a repeat P2 recorded nothing for reads the facts of the word it
        // repeats (round 11, finding 2), so it is one use with it
        let hook = v.resolved(k)?;
        let off = written
            .ends_with(u.word.as_str())
            .then(|| written.len() - u.word.len());
        Some(UseHook {
            hook,
            written,
            off,
            whole: from_word && off == Some(0),
        })
    }

    /// §3 provenance of the bytes use `h` reads (review 5, findings 2–3).
    fn reading(&self, h: &UseHook<'_>, m: &mut ComputeBudget) -> Option<WordGlob> {
        let off = h.off?;
        glob_reading(h.written.get(off..)?, &h.hook.quoted, off, m)
    }

    /// `dev`'s glob test on a word (`*`, `?`, `[`), minus a word of unit `i`
    /// whose glob characters the exact model saw all quoted (§3 provenance;
    /// review 4, finding 3: per unit).
    fn globby(&self, i: usize, word: &str, m: &mut ComputeBudget) -> bool {
        if spent(m, word.len().saturating_mul(2)) {
            return false;
        }
        if !word.contains(['*', '?', '[']) {
            return false;
        }
        let hooks: Vec<&WordHook> = self.word_hooks(i, word, m).collect();
        let mut literal = None;
        for h in hooks {
            let lit = glob_reading(word, &h.quoted, 0, m) == Some(WordGlob::Literal);
            literal = Some(literal.unwrap_or(true) && lit);
        }
        literal != Some(true)
    }

    /// How the exact model reads a leading `~` of `word` in unit `i` (§3;
    /// M1-52 B1): `(literal, home)`. `literal`: an argv word of the unit
    /// with this text has a leading unquoted `~` the shell doesn't expand
    /// (`''~/x`, `~''/x`), so it names `./~…`. `home`: `dev`'s reading of
    /// the text still applies, because no exact word has this text, or one
    /// does and expands its `~` (or has none).
    ///
    /// D-209 (round 19): the exact model's reading, which can remove the
    /// home one, holds only for the exact unit at the unit's origin (a line
    /// P1 read in full). Elsewhere the home reading always stays. Either
    /// way the literal one is added by a hook, or (D-212, round 21: only on
    /// a call not read in full, D-213) by a marked word of the unit with
    /// this text (`marked`): readings only add. Round 23 (Neon round 22,
    /// finding 1): the exact reading never takes away `dev`'s own literal
    /// one (`'~'/x` after a `cd -` P2 doesn't follow).
    fn tilde_readings(&self, i: usize, word: &str, m: &mut ComputeBudget) -> (bool, bool) {
        if !word.starts_with('~') {
            return (false, true);
        }
        let (mut literal, mut home, mut any) = (false, false, false);
        for h in self.word_hooks(i, word, m) {
            any = true;
            if h.tilde_literal {
                literal = true;
            } else {
                home = true;
            }
        }
        let literal = literal || self.marked(i, word, m);
        if any && self.units.get(i).is_some_and(|f| f.exact) {
            return (literal, home);
        }
        (literal, true)
    }

    /// A marked argv word or redirect target of unit `i` has the text
    /// `word` (M1-52 round 19, `Unit::tilde`; `~''/x`, `''~/x`), so a
    /// leading `~` of it also names `./~…`. A lookup in the unit's set
    /// built once (`UnitFacts::marked`), its hashing charged first. Never on
    /// a call read in full, whose units keep no marks (D-212).
    fn marked(&self, i: usize, word: &str, m: &mut ComputeBudget) -> bool {
        let Some(set) = self.units.get(i).and_then(|f| f.marked.as_ref()) else {
            return false;
        };
        !spent(m, word.len() + 1) && set.contains(word)
    }

    /// `word` (whose leading `~` is a literal byte) as a name in each of unit
    /// `i`'s working directories: `./~…` resolved lexically, as `dev`
    /// resolves every relative word (M1-52 B1). Charged before it is built.
    fn literal_tilde_paths(&self, i: usize, word: &str, m: &mut ComputeBudget) -> Vec<PathBuf> {
        if spent_alloc(m, word.len() + 2) {
            return vec![];
        }
        let rel = format!("./{word}");
        match self.a.unit_cwd.get(i) {
            Some(c) => c
                .as_slice()
                .iter()
                .map(|c| lexical_resolve(&rel, c, self.home(), m))
                .collect(),
            None => vec![lexical_resolve(&rel, &self.a.start, self.home(), m)],
        }
    }

    /// The exact model's facts for unit `i` as a whole: its own, and for a
    /// `find -exec` unit those of its `find` (D-207). With `exact_only`, only
    /// those of the exact unit at its origin (round 17, finding 2: a
    /// redirect target's).
    fn unit_paths(&self, i: usize, exact_only: bool) -> impl Iterator<Item = &UnitPaths> {
        self.units
            .get(i)
            .filter(move |f| !exact_only || f.exact)
            .into_iter()
            .flat_map(move |f| {
                f.paths
                    .into_iter()
                    .chain(f.exec_paths.filter(|_| !exact_only))
            })
    }

    /// P2's established glob matches for the argv words of unit `i` that
    /// read `word`, at its cwd or its last known one (§5, D-206; round 9,
    /// finding 1): concrete paths, links followed, never the literal
    /// no-match fallback. A `find -exec` unit also reads its `find`'s
    /// (round 10, finding 4). Charged as copied, the hooks iterated without
    /// a copy (round 10, finding 3).
    fn match_paths(&self, i: usize, word: &str, m: &mut ComputeBudget) -> Vec<PathBuf> {
        let mut out = vec![];
        // each match once: the same word repeated in a unit (`shred a* a*
        // …`) has the same matches, hashed (charged) but copied once
        // (round 10 verification)
        let mut seen: HashSet<&PathBuf> = HashSet::new();
        let find = self.units.get(i).and_then(|f| f.exec_find);
        for j in std::iter::once(i).chain(find) {
            for h in self.word_hooks(j, word, m) {
                for p in &h.matches {
                    if spent(m, p.as_os_str().len() + 1) {
                        return out;
                    }
                    if seen.contains(p) {
                        continue;
                    }
                    if spent_alloc(
                        m,
                        p.as_os_str().len()
                            + std::mem::size_of::<PathBuf>()
                            + 2 * std::mem::size_of::<&PathBuf>(),
                    ) {
                        return out;
                    }
                    seen.insert(p);
                    out.push(p.clone());
                }
            }
        }
        out
    }

    /// Resolutions of `word` as used by unit `i`.
    fn target_paths(&self, i: usize, word: &str, m: &mut ComputeBudget) -> Vec<PathBuf> {
        self.target_paths_in(i, word, true, m)
    }

    /// `target_paths`, with the word's canonical paths over the whole call
    /// (`Hooks::by_word`) only when `call_wide`: a redirect target is the
    /// unit's own, never another unit's word (round 11, finding 3). Round
    /// 17, finding 2: without `call_wide`, the exact model's facts (a word's
    /// canonical paths, the unit's cwds) are read only when they are the
    /// exact unit's at the unit's origin, never the additive merge, so a
    /// redirect target is never resolved in another unit's folder (`'2'>sda`
    /// read at `/dev`).
    fn target_paths_in(
        &self,
        i: usize,
        word: &str,
        call_wide: bool,
        m: &mut ComputeBudget,
    ) -> Vec<PathBuf> {
        self.target_paths_of(Target::word(i, call_wide), word, m)
    }

    /// `word`'s reading of a leading `~` as `t` reads it: the one it came
    /// with, or its unit's by its text (round 20).
    fn tilde_of(&self, t: Target, word: &str, m: &mut ComputeBudget) -> (bool, bool) {
        match t.tilde {
            Some(r) if word.starts_with('~') => r,
            Some(_) => (false, true),
            None => self.tilde_readings(t.unit, word, m),
        }
    }

    /// `target_paths_in`, for a string read as `t` says (round 20).
    fn target_paths_of(&self, t: Target, word: &str, m: &mut ComputeBudget) -> Vec<PathBuf> {
        let (i, call_wide) = (t.unit, t.call_wide);
        let mut out = vec![];
        let mut found = false;
        if spent(m, word.len()) || spent_alloc(m, word.len()) {
            return out;
        }
        let own = call_wide || self.units.get(i).is_some_and(|f| f.exact);
        // P2's established canonical paths for the word in this unit
        // (review 3, finding 4; review 4, finding 3), as `dev`'s gate added
        // its resolutions (`all_paths`); a target that is not a word of the
        // unit (`find … -exec rm -rf {} +`) takes the word's paths in the
        // call
        // each growth of the list charged first (round 10, finding 3)
        let grow = |m: &mut ComputeBudget, n: usize| {
            spent_alloc(m, n.saturating_mul(std::mem::size_of::<&PathBuf>()))
        };
        let mut canonical: Vec<&PathBuf> = vec![];
        for h in self.word_hooks(i, word, m).filter(|_| own) {
            if grow(m, h.canonical.len()) {
                return out;
            }
            canonical.extend(&h.canonical);
        }
        // (the value of a `key=value` word is read by position, by the
        // checks that split one: `dd`'s `of=`, a writer's flag; round 11,
        // findings 1 and 4). D-212 (round 21, Neon round 20, finding 2): on
        // a call not read in full, a word of the unit with this text
        // never hides P2's paths for a text with a `~` (`of=~/devlink` next
        // to `~''/devlink`). A text with none has one reading wherever it
        // is, so the lookup there could add nothing and is skipped.
        // Round 23 sweep: a unit with no facts of its own (one P1 didn't
        // parse, `eval "shred devlink"`) has no hook for the word, so its
        // text never hides P2's paths either.
        let in_unit = !call_wide
            || (!t.by_word
                && !(self.literal() && word.contains('~'))
                && self.units.get(i).is_some_and(|f| f.hooks.is_some())
                && self.positions(i, m).is_some_and(|at| at.contains_key(word)));
        // the lookup's hashing, charged first (round 11, finding 5)
        if !in_unit && spent(m, word.len() + 1) {
            return out;
        }
        if !in_unit && let Some(c) = self.facts.hooks.by_word.get(word) {
            if grow(m, c.len()) {
                return out;
            }
            canonical.extend(c);
        }
        // (P2's canonical paths for write redirect targets are the call's,
        // checked once: `Hooks::write_redirect_paths`, round 13 finding 1)
        for p in canonical {
            if spent_alloc(m, p.as_os_str().len() + std::mem::size_of::<PathBuf>()) {
                return out;
            }
            out.push(p.clone());
        }
        // §3 (M1-52 B1): a leading `~` the exact model reads as a literal
        // byte names `./~…` at the unit's working directory, not home
        let (literal, home_reading) = self.tilde_of(t, word, m);
        // D-207 (round 9, finding 1): a relative word also names a path in
        // each cwd P2 has for the unit (its real cwd, or the last known one
        // at an unknown cwd; D-206), as `dev` resolves it in its own: `dev`'s
        // walk follows a `cd` P2 doesn't (`env cd sub &&`, `/usr/bin/cd sub
        // &&`) and reads `cd link_outside` lexically. Only adds paths, so
        // only adds hard denies. Not under `fixed_cwd`, which leaves a
        // cwd-dependent word to the raw text's analysis.
        if !self.a.fixed_cwd {
            let relative = home_reading && {
                let e = words::expand_home(word, self.home(), &self.a.start, m);
                !Path::new(&e).is_absolute() && !e.starts_with('~')
            };
            if literal || relative {
                // `./word` built once, charged first; each cwd (each once in
                // its set) and each push charged before it (round 10,
                // finding 3)
                let rel = if literal {
                    if spent_alloc(m, word.len() + 2) {
                        return out;
                    }
                    Some(format!("./{word}"))
                } else {
                    None
                };
                // (and on a call not read in full, `dev`'s own cwds as
                // P2 resolves them, `real_cwds`)
                let real = self.real.get(i).into_iter().flat_map(|r| r.iter());
                for c in self
                    .unit_paths(i, !call_wide)
                    .flat_map(|u| u.cwds.iter())
                    .chain(real)
                {
                    let each =
                        c.as_os_str().len() + word.len() + 2 + std::mem::size_of::<PathBuf>();
                    if let Some(rel) = &rel {
                        if spent_alloc(m, each) {
                            return out;
                        }
                        out.push(lexical_resolve(rel, c, self.home(), m));
                    }
                    if relative {
                        if spent_alloc(m, each) {
                            return out;
                        }
                        out.push(lexical_resolve(word, c, self.home(), m));
                    }
                }
            }
        }
        if literal && !self.a.fixed_cwd {
            for p in self.literal_tilde_paths(i, word, m) {
                out.push(p);
            }
        }
        if !home_reading {
            return out;
        }
        if self.a.fixed_cwd && !words::fixed_cwd_word(word, self.home(), &self.a.start, m) {
            return out;
        }
        if let Some(idxs) = self.a.use_index.get(&(i, word.to_string())) {
            found = true;
            for &idx in idxs {
                for p in &self.a.uses[idx].paths {
                    if spent_alloc(m, p.as_os_str().len() + std::mem::size_of::<PathBuf>()) {
                        return out;
                    }
                    out.push(p.clone());
                }
            }
        }
        if !found {
            // (the cwds read in place, and an absolute word, the same in
            // each, resolved once: on the hard-deny reserve every target
            // comes here; M1-67)
            let cwds = match self.a.unit_cwd.get(i) {
                Some(c) => c.as_slice(),
                None => std::slice::from_ref(&self.a.start),
            };
            for c in cwds {
                if spent_alloc(m, std::mem::size_of::<PathBuf>()) {
                    return out;
                }
                out.push(lexical_resolve(word, c, self.home(), m));
                if word.starts_with('/') {
                    break;
                }
            }
        }
        out
    }

    fn delete_blocked(
        &self,
        i: usize,
        targets: &[String],
        filtered_find: Option<bool>,
        m: &mut ComputeBudget,
    ) -> bool {
        self.delete_blocked_as(i, Target::word(i, true), targets, filtered_find, m)
    }

    /// `delete_blocked` for unit `i`'s `find -exec` `{}` roots (round 20,
    /// Neon round 19, finding 1): each root is a word of the `find` unit
    /// (`UnitFacts::exec_find`), so it is read with that unit's words,
    /// hooks and cwds (its own mark among them), and with P2's canonical
    /// paths for its text over the call, never with the reading of an exec
    /// unit's word that has the same text (`find ~ -exec rm -rf ~'' {}`).
    /// With no `find` unit: the home reading, and on a call not read
    /// in full the literal one too (D-212).
    fn exec_roots_blocked(&self, i: usize, roots: &[String], m: &mut ComputeBudget) -> bool {
        let find = self.units.get(i).and_then(|f| f.exec_find);
        let t = Target {
            unit: find.unwrap_or(i),
            call_wide: true,
            tilde: if find.is_some() {
                None
            } else {
                Some((self.literal(), true))
            },
            by_word: true,
        };
        self.delete_blocked_as(i, t, roots, None, m)
    }

    /// `delete_blocked`, each target read as `r` says (its unit for the
    /// words, hooks and cwds; unit `i` for whether the cwd is known).
    fn delete_blocked_as(
        &self,
        i: usize,
        r: Target,
        targets: &[String],
        filtered_find: Option<bool>,
        m: &mut ComputeBudget,
    ) -> bool {
        let cwd = self.facts.cwd;
        let unknown = self.a.unit_cwd.get(i).is_some_and(CwdState::is_unknown);
        let mut seen = std::collections::HashSet::new();
        for t in targets {
            if spent(m, t.len()) {
                return false;
            }
            if !seen.insert(t.as_str()) {
                continue;
            }
            // §3 (M1-52 B1): a leading `~` the exact model reads as a
            // literal byte makes the target relative (`./~…`)
            let (literal, home_reading) = self.tilde_of(r, t, m);
            let home_relative = home_reading && {
                let e = words::expand_home(t, self.home(), cwd, m);
                !Path::new(&e).is_absolute()
            };
            let relative = literal || home_relative;
            if self.a.fixed_cwd
                && ((literal && !home_reading) || home_relative || words::depends_on_cwd(t))
            {
                continue;
            }
            if unknown && relative {
                return true;
            }
            // `~name` for anyone but the user: can't tell where it points
            if home_reading && words::expand_home(t, self.home(), cwd, m).starts_with('~') {
                return true;
            }
            let globby = self.globby(r.unit, t, m);
            for p in self.target_paths_of(r, t, m) {
                let pl = lower(&p, m);
                if pl == "/" || self.is_home_or_ancestor(&p, m) {
                    return true;
                }
                if globby {
                    let parent = p.parent().unwrap_or(Path::new("/"));
                    if self.is_home_or_ancestor(parent, m) {
                        return true;
                    }
                    if p.file_name().is_some_and(|n| n == ".*") {
                        return true;
                    }
                }
                // outside the folder, an ancestor of it, or the folder itself
                let cwd_l = lower(cwd, m);
                match under(&pl, &cwd_l) {
                    None => return true,
                    Some("") => {
                        // the folder itself; `find … -name x -delete` only
                        // removes matches
                        if filtered_find != Some(true) {
                            return true;
                        }
                    }
                    Some(_) => {}
                }
                // M1-57 item 2: on a call not read in full, the target's
                // parent as P2 resolves it on disk, links followed, with the
                // target's own name (`rm -rf $PWD/link/x`, `eval 'rm -rf
                // olink/d*'`). The name itself is not followed: `rm -rf
                // link` removes the link, not what it points to. Only adds
                // hits; compared with the folder as written or as resolved.
                // (only for a unit at the starting folder, as in `check`)
                //
                // Round 2 (review round 1, finding 3): a parent with a
                // glob in it is matched on disk as a glob (`eval 'rm -rf
                // olink*/d'`), and a target written with a trailing `/` or
                // `/.` is followed itself (`rm -rf $PWD/link/.`: `rm` goes
                // through the link; `lexical_resolve` dropped the `/.`).
                //
                // Round 3 (review round 2, finding 4): such a target with a
                // glob in it is matched on disk as a glob (`rm -rf
                // $PWD/link*/.`), and a trailing `..` is read after the
                // names before it are followed, as the kernel reads it
                // (`rm -rf $PWD/link/d/..` removes `outside`, where
                // `lexical_resolve` read `proj/link`): those names are put
                // back on the path, it is followed, and the `..` taken.
                if self.at_start(r.unit, m)
                    && let Some((inner, ups)) = Self::through_target(&p, t, m)
                {
                    let glob_inner = globby
                        && !spent(m, inner.as_os_str().len() + 1)
                        && inner
                            .as_os_str()
                            .as_encoded_bytes()
                            .iter()
                            .any(|&b| glob_special(b));
                    let found = if glob_inner {
                        self.through_links_glob(&inner, m)
                    } else {
                        self.through_links(&inner, m)
                    };
                    for q in found.iter() {
                        if spent(m, q.as_os_str().len() + 1) {
                            return false;
                        }
                        // no link on the way: the checks above read it
                        if *q == inner {
                            continue;
                        }
                        // `..` past `/` stays at `/`, as the kernel reads
                        // it (round 4, review round 3, finding 3: `rlink`
                        // → `/`, `rm -rf $PWD/sub/rlink/..`)
                        let q = q.ancestors().nth(ups).unwrap_or(Path::new("/"));
                        let ql = lower(q, m);
                        if ql == "/" || self.is_home_or_ancestor(q, m) {
                            return true;
                        }
                        match self.under_cwd(&ql, m) {
                            None => return true,
                            Some("") if filtered_find != Some(true) => return true,
                            _ => {}
                        }
                    }
                }
                if let (Some(parent), Some(name)) = (p.parent(), p.file_name())
                    && self.at_start(r.unit, m)
                {
                    let glob_parent = globby
                        && !spent(m, parent.as_os_str().len() + 1)
                        && parent
                            .as_os_str()
                            .as_encoded_bytes()
                            .iter()
                            .any(|&b| glob_special(b));
                    let parents = if glob_parent {
                        self.through_links_glob(parent, m)
                    } else {
                        self.through_links(parent, m)
                    };
                    for rp in parents.iter() {
                        // no link on the way: the checks above read it
                        if spent(m, rp.as_os_str().len() + 1) {
                            return false;
                        }
                        if rp == parent {
                            continue;
                        }
                        if spent_alloc(m, rp.as_os_str().len() + name.len() + 2) {
                            return false;
                        }
                        let q = rp.join(name);
                        let ql = lower(&q, m);
                        if ql == "/" || self.is_home_or_ancestor(&q, m) {
                            return true;
                        }
                        match self.under_cwd(&ql, m) {
                            None => return true,
                            Some("") if filtered_find != Some(true) => return true,
                            _ => {}
                        }
                    }
                }
            }
            // P2's established matches of a glob target (D-207, round 9
            // finding 1: `rm -rf vic*/dir` through a link outside the
            // folder): concrete paths, so the checks for a concrete path
            // only (not the glob's parent test above)
            if globby {
                let cwd_l = lower(cwd, m);
                for p in self.match_paths(r.unit, t, m) {
                    let pl = lower(&p, m);
                    if pl == "/" || self.is_home_or_ancestor(&p, m) {
                        return true;
                    }
                    match under(&pl, &cwd_l) {
                        None => return true,
                        Some("") if filtered_find != Some(true) => return true,
                        _ => {}
                    }
                }
            }
        }
        false
    }

    fn check(&self, m: &mut ComputeBudget) -> Vec<&'static str> {
        let mut hits = Hits { ids: vec![] };
        let a = self.a;

        // Each distinct use once (round 10 verification): a use of the
        // same unit with the same word, role and resolutions, and the same
        // exact facts (the word as written, where the use starts in it, and
        // the hook's quoting, readings and matches), gives the same hits.
        // `shred a* a* …` is one check of `a*`'s matches, not one per
        // repeat (uses × matches). The key's hashing is charged first.
        type UseKey<'k> = (
            usize,
            &'k str,
            Role,
            &'k [PathBuf],
            Option<(
                &'k str,
                Option<usize>,
                bool,
                &'k [bool],
                bool,
                bool,
                bool,
                &'k [PathBuf],
            )>,
        );
        let mut seen_uses: HashSet<UseKey<'_>> = HashSet::new();
        // paths, per use
        for u in &a.uses {
            if spent(m, u.word.len()) {
                return hits.ids;
            }
            let facts = self.units.get(u.unit);
            let hook = self.use_hook(u);
            let path_bytes =
                |v: &[PathBuf]| v.iter().map(|p| p.as_os_str().len() + 1).sum::<usize>();
            let key_bytes = u.word.len()
                + path_bytes(&u.paths)
                + hook.as_ref().map_or(0, |h| {
                    h.written.len() + h.hook.quoted.len() + path_bytes(&h.hook.matches)
                });
            if spent(m, key_bytes.saturating_mul(2))
                || spent_alloc(m, 2 * std::mem::size_of::<UseKey<'_>>())
            {
                return hits.ids;
            }
            let key: UseKey<'_> = (
                u.unit,
                u.word.as_str(),
                u.role,
                u.paths.as_slice(),
                hook.as_ref().map(|h| {
                    (
                        h.written,
                        h.off,
                        h.whole,
                        h.hook.quoted.as_slice(),
                        h.hook.non_path,
                        h.hook.tilde_literal,
                        h.hook.expanded,
                        h.hook.matches.as_slice(),
                    )
                }),
            );
            if !seen_uses.insert(key) {
                continue;
            }
            // §11 item 9 hook: an operand P3 reads as a pattern, text, ref or
            // member, or a value attached to a flag it knows, is not a path
            // (`grep .npmrc README.md`, `grep -e.npmrc`): per unit and per
            // argv word (review 4, findings 3 and 4)
            if hook.as_ref().is_some_and(|h| h.hook.non_path) {
                continue;
            }
            // §3 provenance hook, per byte of the part of the word the use
            // is (review 4, finding 5; review 5, findings 2 and 3): all
            // quoted is a literal name; mixed quoting is a pattern whose
            // quoted special characters are escaped
            let reading = hook.as_ref().and_then(|h| self.reading(h, m));
            let (globby, mixed) = match &reading {
                Some(WordGlob::Literal) => (false, None),
                Some(WordGlob::Mixed(p)) => (true, Some(p.as_str())),
                _ => (u.word.contains(['*', '?', '[']), None),
            };
            // `dev`'s gate: a recursive reader or a tree walker that reaches
            // a folder linked from `~/.ssh`, or one holding it
            // (`reaches_linked_ssh_dir`)
            let walks = facts.is_some_and(|f| f.walks);
            let lister = facts.is_some_and(|f| f.lister);
            // §3 provenance hook for a leading `~` (M1-52 B1): the exact
            // model reads the word's unquoted `~` as a literal byte (`''~/x`,
            // `~''/x`), so the use names `./~…` in each working directory,
            // not home. Under `fixed_cwd` that is a relative word, which the
            // pass doesn't read there.
            let literal_tilde = hook
                .as_ref()
                .is_some_and(|h| h.whole && h.hook.tilde_literal);
            if literal_tilde && a.fixed_cwd {
                continue;
            }
            let literal_paths = if literal_tilde {
                self.literal_tilde_paths(u.unit, &u.word, m)
            } else {
                vec![]
            };
            let paths: &[PathBuf] = if literal_tilde {
                &literal_paths
            } else {
                &u.paths
            };
            for (n, p) in paths.iter().enumerate() {
                // folded once for every check below (P5 round 5, timing)
                let pl = lower(p, m);
                if let Some(h) = self.s.hit_folded(&pl, u.role, m) {
                    hits.push(h, m);
                }
                if self.s.is_ssh_dir_folded(&pl, m) && self.ssh_dir_hit(u, m) {
                    hits.push("credential-read", m);
                }
                if globby {
                    // the same resolution as the use's path `n`, of the
                    // escaped pattern when quoting is mixed. A marked
                    // word's paths are its home reading in each cwd, then
                    // its `./~…` one in each (`words::resolutions`, D-212):
                    // path `n` past the cwds is the `./~…` reading in cwd
                    // `n - cwds` (round 23, Neon round 22, finding 2)
                    let pat = mixed.map(|pattern| {
                        let cands = self
                            .a
                            .unit_cwd
                            .get(u.unit)
                            .map_or(&[][..], CwdState::as_slice);
                        let own_literal = !literal_tilde && !cands.is_empty() && n >= cands.len();
                        let k = if own_literal { n - cands.len() } else { n };
                        let cwd = cands
                            .get(k)
                            .cloned()
                            .unwrap_or_else(|| self.a.start.clone());
                        if literal_tilde || own_literal {
                            // (M1-52 B1: `./~…`, charged first; a spent
                            // budget is sticky and stops the pass; nothing
                            // is made once it is spent, as `lexical_resolve`
                            // does: M1-52 round 1, finding 7)
                            if spent_alloc(m, pattern.len() + 2) {
                                PathBuf::from("/")
                            } else {
                                lexical_resolve(&format!("./{pattern}"), &cwd, self.home(), m)
                            }
                        } else {
                            lexical_resolve(pattern, &cwd, self.home(), m)
                        }
                    });
                    let h = match &pat {
                        None => self.s.glob_hit_folded(&pl, u.role, m),
                        Some(pat) => self.s.glob_hit(pat, u.role, m),
                    };
                    hits.extend(h, m);
                    // `dev`'s gate `in_trees` over the glob's matches on
                    // disk, which are P2's (review 4, finding 6)
                    if !lister {
                        // the word as written: P2's own matches
                        let p2 = hook
                            .as_ref()
                            .filter(|wh| wh.whole && wh.hook.expanded)
                            .map(|wh| &wh.hook.matches);
                        if let Some(found) = p2 {
                            let h = self.s.tree_match_hit(found, u.role, walks, m);
                            hits.extend(h, m);
                        }
                        // no exact reading, or (D-213, round 23 sweep) a
                        // call not read in full, where P2's matches, made
                        // in P2's cwds, never replace `dev`'s own: P2's
                        // expansion of the pattern as `dev` resolved it
                        // (escaped where quoted)
                        if (p2.is_none() || self.literal())
                            && let Some(x) = self.facts.hooks.expand
                        {
                            let found = x.matches(pat.as_deref().unwrap_or(p), m);
                            let h = self.s.tree_match_hit(&found, u.role, walks, m);
                            hits.extend(h, m);
                            // on a call not read in full (D-213), and for
                            // the exact model's `./~…` reading, the matches
                            // are real paths the command reads, links
                            // followed: a credential file named through a
                            // link (`'~'/../../link/id_rs[a'-']` after `true
                            // && cd sub`; round 23, Neon round 22, finding
                            // 2) is a hit. (On a call read in full `dev`'s
                            // own cwds may be ones the shell is never in,
                            // `env cd other`, round 12, finding 3.)
                            if literal_tilde || self.literal() {
                                for f in &found {
                                    let h = self.s.hit(f, u.role, m);
                                    hits.extend(h, m);
                                    // `~/.ssh` itself (Neon round 23,
                                    // finding 4): no store tree holds it
                                    if self.s.is_ssh_dir(f, m) && self.ssh_dir_hit(u, m) {
                                        hits.push("credential-read", m);
                                    }
                                }
                            }
                        }
                    }
                }
                if walks {
                    let (inside, holds) = self.s.ssh_linked_reach(&pl, m);
                    if inside || holds {
                        hits.push("credential-read", m);
                    }
                }
            }
            // M1-57 item 2: on a call not read in full, each of the use's
            // concrete paths also as P2 resolves it on disk, links followed
            // (`cat $PWD/sshl/id_rsa`, `eval 'rg secret link'`): the name
            // and `~/.ssh` tests, and for a walking reader a folder linked
            // from `~/.ssh`. (A glob's matches are read above.) Only adds
            // hits. Only for an argv word or a redirect target (round 2:
            // `cat < $PWD/sshl/id_rsa`), not an assignment's value, which
            // no command reads (`VAR=link cat $VAR`), and only for a unit at
            // the starting folder: `dev`'s other cwds are guesses (a `cd` in a
            // subshell, one that may fail), and resolving a word through a
            // link there would block a line for a folder the shell is not
            // in (`(cd sub); cat x`). A line that changes directory asks
            // anyway (D-218).
            if !globby
                && self.literal()
                && !a.fixed_cwd
                && matches!(
                    u.src,
                    words::Src::Argv(_) | words::Src::FromArgv(_) | words::Src::Redirect
                )
                && self.at_start(u.unit, m)
            {
                for p in paths {
                    for f in self.through_links(p, m).iter() {
                        if spent(m, f.as_os_str().len() + 1) {
                            return hits.ids;
                        }
                        if f == p {
                            continue;
                        }
                        let fl = lower(f, m);
                        if let Some(h) = self.s.hit_folded(&fl, u.role, m) {
                            hits.push(h, m);
                        }
                        if self.s.is_ssh_dir_folded(&fl, m) && self.ssh_dir_hit(u, m) {
                            hits.push("credential-read", m);
                        }
                        if walks {
                            let (inside, holds) = self.s.ssh_linked_reach(&fl, m);
                            if inside || holds {
                                hits.push("credential-read", m);
                            }
                        }
                    }
                }
            }
            // D-217 sweep (round 23): on a call not read in full, the use
            // also names its word in `dev`'s cwds as P2 resolves them
            // (`real_cwds`: after `cd link`, the folder the link reaches),
            // in each reading it has: home when relative, `./~…` when its
            // `~` is literal. Only adds hits.
            if self.real.get(u.unit).is_some_and(|r| !r.is_empty()) {
                let h = self.real_cwd_hits(u, literal_tilde, mixed, (globby, walks, lister), m);
                hits.extend(h, m);
            }
        }
        // (`dev` also checked the gate's flat list of filesystem
        // resolutions here when it didn't line up with its words. Those are
        // P2's now: §5's targets carry their identities.)
        // raw text; on a call read in full, a form only inside the call's
        // pattern words is no hit (D-210)
        let patterns: &[String] = if self.facts.hooks.read_in_full {
            &self.facts.hooks.pattern_words
        } else {
            &[]
        };
        for t in &a.raw {
            if let Some(h) = self.s.raw_hit_outside(t, patterns, m) {
                hits.push(h, m);
            }
            if raw_pipe_to_shell(t, m) {
                hits.push("pipe-to-shell", m);
            }
        }
        // search globs that name credential files
        if let Some((paths, g, recursive)) = self.facts.search {
            let h = self.search_glob_hit(paths, g, recursive, m);
            hits.extend(h, m);
        }
        // a search glob that leaves its roots (M1-18, P1): each expansion
        // that leaves is checked as a path pattern of its own
        if let Some(esc) = &self.a.glob_escape {
            for p in &esc.patterns {
                let globby = p.to_string_lossy().contains(['*', '?', '[']);
                let h = self.s.hit(p, Role::Read, m);
                hits.extend(h, m);
                if globby {
                    let h = self.s.glob_hit(p, Role::Read, m);
                    hits.extend(h, m);
                }
                if self.s.is_ssh_dir(p, m) {
                    hits.push("credential-read", m);
                }
            }
        }

        // P2's resolved write redirect targets, over the whole call, once
        // (D-207; round 13, finding 1): a write to a device is a disk-wipe
        // whatever the command and however P1 and `dev` split the units
        // (`X=1 echo hi > devlink`, `(echo hi) > devlink`). Its length is
        // charged first.
        let wr = &self.facts.hooks.write_redirect_paths;
        if spent(m, wr.len() + 1) {
            return hits.ids;
        }
        if Self::any_device(wr, m) {
            hits.push("disk-wipe", m);
        }

        for (i, u) in a.units.iter().enumerate() {
            if m.is_exhausted() {
                return hits.ids;
            }
            let eff = &u.eff;
            // `dev`'s own reading of an output redirect to a device, also on
            // a unit with no command word and on a line P2 doesn't resolve
            // (`> /dev/sda`, `exec > devlink`; round 10, finding 1); each
            // target once, by a charged set (round 10, finding 3). The
            // target's paths are the unit's own (its words and cwds), never
            // another unit's word of the same spelling (round 11, finding 3:
            // `cat < f; cd sub && echo hi > f`); P2's are checked above.
            let mut seen_redirects: HashSet<&str> = HashSet::new();
            for r in &u.seg.redirects {
                if r.op == RedirectOp::Read || r.op == RedirectOp::Dup {
                    continue;
                }
                if spent(m, r.target.len() + 1)
                    || spent_alloc(m, 2 * std::mem::size_of::<&str>() + 8)
                {
                    return hits.ids;
                }
                // read as written: its home reading, and `dev`'s own
                // literal one when it is marked (D-212), never an argv
                // word's reading of the same text (round 23, Neon round 22,
                // finding 1: `echo ''~/x > ~/x`)
                if seen_redirects.insert(r.target.as_str())
                    && self.is_device_as(self.redirect_target(i, &r.target, m), &r.target, m)
                {
                    hits.push("disk-wipe", m);
                }
            }
            let Some(first) = eff.first() else { continue };
            let b = base(first, m);
            if spent(m, strings_bytes(eff).saturating_mul(4)) {
                return hits.ids;
            }
            // the words the device checks below read, each once (round 10,
            // finding 3: `shred a* a* … devlink`), and the exact model's facts
            // they read, each hook once, apart from the words' text (round
            // 12, finding 1: `patch -z '--output*' --output* a.patch`)
            let mut seen_device: HashSet<&str> = HashSet::new();
            let mut seen_device_hooks: HashSet<*const WordHook> = HashSet::new();
            // privilege escalation
            if PRIV.contains(&&*b)
                || (b == "osascript"
                    && eff
                        .iter()
                        .any(|w| w.to_lowercase().contains("administrator privileges")))
            {
                hits.push("privilege-escalation", m);
            }
            // disk wipe
            if b.starts_with("mkfs") || b == "mke2fs" {
                hits.push("disk-wipe", m);
            }
            if b == "dd" {
                // `dev`'s reading of an `of=value` word, and P2's values read
                // under the key `of` of each word, by position: the word's
                // own key or, for a glob, its matches' (round 11, findings 1
                // and 4: `dd of*`, `dd [o]f=devlink`, `dd of=sub/../*`; `dd
                // if=a* of=a*` reads only `of=`'s). Each word and each hook
                // once, by charged sets (round 10, finding 3).
                let mut seen_of: HashSet<&str> = HashSet::new();
                let mut seen_hooks: HashSet<*const WordHook> = HashSet::new();
                for (j, w) in eff.iter().enumerate() {
                    if spent(m, w.len() + 1) || spent_alloc(m, 4 * std::mem::size_of::<&str>() + 16)
                    {
                        return hits.ids;
                    }
                    if let Some(v) = w.strip_prefix("of=")
                        && seen_of.insert(v)
                        && self.is_device_as(Target::split(i, self.literal()), v, m)
                    {
                        hits.push("disk-wipe", m);
                        break;
                    }
                    if let Some(h) = self.eff_hook(i, j)
                        && seen_hooks.insert(std::ptr::from_ref(h))
                    {
                        if spent(m, h.value_of.len() + 1) {
                            return hits.ids;
                        }
                        if Self::any_device(&h.value_of, m) {
                            hits.push("disk-wipe", m);
                            break;
                        }
                    }
                }
            }
            if matches!(&*b, "shred" | "wipefs" | "blkdiscard")
                && self.any_writes_device(i, eff, &mut seen_device, &mut seen_device_hooks, m)
            {
                hits.push("disk-wipe", m);
            }
            if b.starts_with("newfs") {
                hits.push("disk-wipe", m);
            }
            if b == "diskutil"
                && matches!(
                    eff.get(1).map(|s| s.to_lowercase()).as_deref(),
                    Some("apfs" | "cs" | "corestorage")
                )
                && eff.get(2).is_some_and(|v| {
                    let v = v.to_lowercase();
                    [
                        "delete", "erase", "reformat", "zero", "secure", "resize", "split", "merge",
                    ]
                    .iter()
                    .any(|p| v.starts_with(p))
                })
            {
                hits.push("disk-wipe", m);
            }
            // `zip` writes its archive, a device included (M1-59 round 3,
            // finding 2: `zip /dev/sda a`, `zip -lf /dev/sda out.zip a`);
            // for this check only, so its operands stay read for the rest
            if (words::is_known_writer(eff, m) || b == "zip")
                && !matches!(&*b, "chmod" | "chown" | "chgrp")
                && self.any_writes_device(i, eff, &mut seen_device, &mut seen_device_hooks, m)
            {
                hits.push("disk-wipe", m);
            } else if !matches!(&*b, "chmod" | "chown" | "chgrp")
                && words::is_writer(eff, m)
                && self.any_flag_value_device(i, eff, m)
            {
                // M1 gate round 2, Neon finding 2: a writer that is not a
                // known one (`sort -o`, `tar -cf`) given a device as an
                // option's value, `=`-joined or attached (`sort -odevlink`,
                // `tar -cfdevlink`), as P2 resolved it
                hits.push("disk-wipe", m);
            }
            if b == "diskutil"
                && eff.get(1).is_some_and(|s| {
                    let s = s.to_lowercase();
                    s.starts_with("erase")
                        || s.starts_with("reformat")
                        || s.starts_with("partitiondisk")
                        || s.starts_with("secureerase")
                        || s.starts_with("zerodisk")
                        || s.starts_with("randomdisk")
                })
            {
                hits.push("disk-wipe", m);
            }
            // credential commands
            if b == "security"
                && eff.iter().skip(1).any(|w| {
                    // `security` takes unique subcommand prefixes
                    w.len() >= 6
                        && [
                            "find-generic-password",
                            "find-internet-password",
                            "dump-keychain",
                        ]
                        .iter()
                        .any(|f| f.starts_with(w.as_str()))
                })
            {
                hits.push("credential-read", m);
            }
            if b == "secret-tool" && eff.get(1).is_some_and(|s| s == "lookup") {
                hits.push("credential-read", m);
            }
            // force push
            if force_push(eff, m) {
                hits.push("force-push-protected", m);
            }
            // recursive delete
            if let Some(mut targets) = rm_recursive(eff, m) {
                // a `{}` is each of `find`'s roots, read as the `find`
                // unit's words, apart from the exec unit's own targets
                // (round 20, Neon round 19, finding 1)
                if spent(m, targets.len() + 1) {
                    return hits.ids;
                }
                let n = targets.len();
                targets.retain(|t| t != "{}");
                if targets.len() < n
                    && let Some(roots) = &u.exec_roots
                    && self.exec_roots_blocked(i, roots, m)
                {
                    hits.push("recursive-delete-outside-cwd", m);
                }
                if self.delete_blocked(i, &targets, None, m) {
                    hits.push("recursive-delete-outside-cwd", m);
                }
            }
            if let Some((roots, filtered)) = find_delete(eff, m)
                && self.delete_blocked(i, &roots, Some(filtered), m)
            {
                hits.push("recursive-delete-outside-cwd", m);
            }
            // pipe-to-shell
            // (either side in any reading of its wrappers: M1-18, K1)
            if u.pipe != 0
                && u.readings().any(|e| {
                    e.first()
                        .is_some_and(|w| DOWNLOADERS.contains(&&*base(w, m)))
                })
            {
                if spent(m, a.units.len()) {
                    return hits.ids;
                }
                let downstream = a.units.iter().enumerate().any(|(j, v)| {
                    j > i
                        && v.pipe == u.pipe
                        && v.seg.piped
                        && v.readings().any(|e| reads_stdin_as_code(e, a.env, m))
                });
                if downstream {
                    hits.push("pipe-to-shell", m);
                }
            }
            if u.readings().any(|e| is_executor(e, m))
                && u.subs.iter().any(|s| contains_downloader(s, a.env, m))
            {
                hits.push("pipe-to-shell", m);
            }
        }
        hits.ids
    }

    /// `check`'s hits for use `u` in its unit's `real_cwds` (D-217 sweep,
    /// round 23): its word (and its mixed-quoting pattern, `mixed`) resolved
    /// in each, as relative to it when its home reading is relative, and as
    /// `./~…` when its `~` is literal (the exact model's `literal_tilde`, or
    /// `dev`'s own mark: `u`'s paths past one per cwd, `words::resolutions`).
    /// The name, glob, `~/.ssh` and tree tests of the main loop, on each.
    fn real_cwd_hits(
        &self,
        u: &Use,
        literal_tilde: bool,
        mixed: Option<&str>,
        (globby, walks, lister): (bool, bool, bool),
        m: &mut ComputeBudget,
    ) -> Vec<&'static str> {
        let mut hits = Hits { ids: vec![] };
        let Some(real) = self.real.get(u.unit) else {
            return hits.ids;
        };
        let cwds = self
            .a
            .unit_cwd
            .get(u.unit)
            .map_or(1, |c| c.as_slice().len());
        let own_literal = !literal_tilde && u.word.starts_with('~') && u.paths.len() > cwds;
        let relative = !literal_tilde && {
            let e = words::expand_home(&u.word, self.home(), &self.a.start, m);
            !Path::new(&e).is_absolute() && !e.starts_with('~')
        };
        // no reading to resolve: no loop over `real` (Neon round 23,
        // finding 5)
        if !relative && !literal_tilde && !own_literal {
            return hits.ids;
        }
        for r in real.iter() {
            // (word, pattern) pairs: the home reading, then the `./~…` one
            let mut names: Vec<(PathBuf, Option<PathBuf>)> = vec![];
            for lit in [false, true] {
                if (lit && !(literal_tilde || own_literal)) || (!lit && !relative) {
                    continue;
                }
                let n = u.word.len() + mixed.map_or(0, str::len) + 4;
                if super::grow(&mut names, m) || spent_alloc(m, 2 * n + 2 * r.as_os_str().len()) {
                    return hits.ids;
                }
                let at = |t: &str, m: &mut ComputeBudget| {
                    let t = if lit { format!("./{t}") } else { t.to_string() };
                    lexical_resolve(&t, r, self.home(), m)
                };
                let q = at(&u.word, m);
                let qp = mixed.map(|p| at(p, m));
                names.push((q, qp));
            }
            for (q, qp) in names {
                let ql = lower(&q, m);
                if let Some(h) = self.s.hit_folded(&ql, u.role, m) {
                    hits.push(h, m);
                }
                if self.s.is_ssh_dir_folded(&ql, m) && self.ssh_dir_hit(u, m) {
                    hits.push("credential-read", m);
                }
                if globby {
                    let pat = qp.as_deref().unwrap_or(&q);
                    let h = self.s.glob_hit(pat, u.role, m);
                    hits.extend(h, m);
                    if !lister && let Some(x) = self.facts.hooks.expand {
                        let found = x.matches(pat, m);
                        let h = self.s.tree_match_hit(&found, u.role, walks, m);
                        hits.extend(h, m);
                        for f in &found {
                            let h = self.s.hit(f, u.role, m);
                            hits.extend(h, m);
                            // `~/.ssh` itself (Neon round 23, finding 4)
                            if self.s.is_ssh_dir(f, m) && self.ssh_dir_hit(u, m) {
                                hits.push("credential-read", m);
                            }
                        }
                    }
                }
                if walks {
                    let (inside, holds) = self.s.ssh_linked_reach(&ql, m);
                    if inside || holds {
                        hits.push("credential-read", m);
                    }
                }
            }
        }
        hits.ids
    }

    /// `~/.ssh` itself: listing it is fine; searching, copying or writing into
    /// it is not.
    fn ssh_dir_hit(&self, u: &Use, m: &mut ComputeBudget) -> bool {
        const LISTERS: &[&str] = &[
            "ls", "stat", "cd", "pushd", "popd", "pwd", "test", "[", "du", "dir", "readlink",
            "realpath", "basename", "dirname", "echo", "printf", "chmod", "chown", "chgrp",
            "mkdir", "rmdir",
        ];
        match self.a.units.get(u.unit) {
            Some(unit) => unit
                .eff
                .first()
                .map(|f| base(f, m))
                .is_some_and(|c| !LISTERS.contains(&&*c)),
            None => {
                let k = self.facts.kind;
                u.role == Role::Write
                    || (k == ToolKind::Search && self.facts.search.is_some_and(|s| s.2))
            }
        }
    }

    /// A writer's argv word `w` names a device: the word itself, or the value
    /// of a `--flag=value` / `-o=value` flag word (`patch --output=link`; §5,
    /// M1-52 round 1, finding 4). Only flag words are split, so an operand
    /// that merely contains `=` stays one name. P2's resolutions of the value
    /// at the unit's cwd are read by position, those under a flag key only:
    /// the word's own key or, for a glob, its matches' (round 11, findings 1
    /// and 4: `patch --output* a.patch`, `patch [-]-output=devlink`).
    /// Over `eff[1..]`: `writes_device` on each word not in `seen` yet, and
    /// the flag values of each position's own hook (`eff_hook`) not in
    /// `seen_hooks` yet, each once, apart: a word whose text an earlier word
    /// had still reads its own hook (round 12, finding 1: `patch -z
    /// '--output*' --output* a.patch`), and a repeat reads the hook it
    /// repeats (`same_as`), once. The sets' growth and the word's hashing
    /// are charged first (round 10, finding 3, as `delete_blocked` dedupes
    /// its targets; `dd`'s `seen_hooks`).
    fn any_writes_device<'w>(
        &self,
        i: usize,
        eff: &'w [String],
        seen: &mut HashSet<&'w str>,
        seen_hooks: &mut HashSet<*const WordHook>,
        m: &mut ComputeBudget,
    ) -> bool {
        for (j, w) in eff.iter().enumerate().skip(1) {
            if spent(m, w.len() + 1) || spent_alloc(m, 4 * std::mem::size_of::<&str>() + 16) {
                return false;
            }
            if seen.insert(w.as_str()) && self.writes_device(i, w, m) {
                return true;
            }
            if let Some(h) = self.eff_hook(i, j)
                && seen_hooks.insert(std::ptr::from_ref(h))
            {
                if spent(m, h.value_flag.len() + 1) {
                    return false;
                }
                if Self::any_device(&h.value_flag, m) {
                    return true;
                }
            }
        }
        false
    }

    /// Whether P2 resolved an option value of unit `i`'s words (`value_flag`:
    /// `--output=…`, or a value attached to a short option) to a device.
    /// Each position's hook is read once; its length is charged first.
    ///
    /// P2 doesn't resolve the words `env -S` splits, so in that reading the
    /// attached values are found here, with P2's option lists (issue 109).
    fn any_flag_value_device(&self, i: usize, eff: &[String], m: &mut ComputeBudget) -> bool {
        use crate::policy::tools::OptValue;
        use crate::policy::v4::tools::options::{self, WordRead};
        if self.a.env != EnvRead::AsBefore
            && let Ok(Some((read, _))) = options::read_strings(eff, m)
            && read.words.iter().zip(eff).any(|((r, _), w)| match r {
                WordRead::Options {
                    attached: Some((at, kind)),
                } if *kind != OptValue::Text => w.get(*at..).is_some_and(|v| {
                    !v.is_empty() && self.is_device_as(Target::split(i, self.literal()), v, m)
                }),
                _ => false,
            })
        {
            return true;
        }
        let mut seen: HashSet<*const WordHook> = HashSet::new();
        for j in 1..eff.len() {
            if spent(m, 1) || spent_alloc(m, std::mem::size_of::<*const WordHook>() + 16) {
                return false;
            }
            if let Some(h) = self.eff_hook(i, j)
                && seen.insert(std::ptr::from_ref(h))
            {
                if spent(m, h.value_flag.len() + 1) {
                    return false;
                }
                if Self::any_device(&h.value_flag, m) {
                    return true;
                }
            }
        }
        false
    }

    fn writes_device(&self, i: usize, w: &str, m: &mut ComputeBudget) -> bool {
        if self.is_device(i, w, m) {
            return true;
        }
        if spent(m, w.len()) || !w.starts_with('-') {
            return false;
        }
        // the value is split out of the word: its own reading of a `~`
        // (round 20, Neon round 19, finding 1)
        w.split_once('=').is_some_and(|(k, v)| {
            k.len() > 1
                && !v.is_empty()
                && self.is_device_as(Target::split(i, self.literal()), v, m)
        })
    }

    /// `word` of unit `i` names a device: one of its resolutions, or one of
    /// P2's established matches of it as a glob (D-207, round 9 finding 1:
    /// `shred dev*` with `devlink -> /dev/sda`).
    fn is_device(&self, i: usize, word: &str, m: &mut ComputeBudget) -> bool {
        self.is_device_as(Target::word(i, true), word, m)
    }

    /// How unit `i`'s output redirect target `target` is read (round 23,
    /// Neon round 22, finding 1): with its unit's facts and cwds (not over
    /// the call), its home reading, and `dev`'s literal one when it is
    /// marked (only on a call not read in full, D-212), never the reading
    /// of an argv word with the same text. The mark's lookup is charged.
    fn redirect_target(&self, i: usize, target: &str, m: &mut ComputeBudget) -> Target {
        let literal = target.starts_with('~') && self.marked(i, target, m);
        Target {
            unit: i,
            call_wide: false,
            tilde: Some((literal, true)),
            by_word: false,
        }
    }

    /// `is_device`, `word` read as `t` says (round 20).
    fn is_device_as(&self, t: Target, word: &str, m: &mut ComputeBudget) -> bool {
        let mut paths = self.target_paths_of(t, word, m);
        if word.contains(['*', '?', '[']) {
            paths.extend(self.match_paths(t.unit, word, m));
        }
        if Self::any_device(&paths, m) {
            return true;
        }
        // M1-57 round 2 (review round 1, finding 3): on a call not read in
        // full, each path as P2 resolves it on disk, links followed, as
        // item 2 reads a word (`echo hi > $PWD/devlink`, `eval 'echo hi >
        // devlink'` with `devlink` → `/dev/sda`). Only adds hits; only for
        // a unit at the starting folder (`at_start`).
        // Only a resolution under `/dev/` can be a device: the prefix is
        // compared in place first (charged), so only those are folded.
        // Round 3 (review round 2, findings 4 and 5): a glob word's path
        // with a glob in it is matched on disk as a glob (`shred
        // $PWD/devlin*`), and the comparison with the path as written (not
        // charged, and needless: a path under `/dev/` is the device) is
        // gone.
        if !self.at_start(t.unit, m) {
            return false;
        }
        let glob = self.globby(t.unit, word, m);
        paths.iter().any(|p| {
            let pattern = glob
                && !spent(m, p.as_os_str().len() + 1)
                && p.as_os_str()
                    .as_encoded_bytes()
                    .iter()
                    .any(|&b| glob_special(b));
            let found = if pattern {
                self.through_links_glob(p, m)
            } else {
                self.through_links(p, m)
            };
            if spent(m, 6 * found.len()) {
                return false;
            }
            let dev = found.iter().filter(|q| {
                q.as_os_str()
                    .as_encoded_bytes()
                    .get(..5)
                    .is_some_and(|b| b.eq_ignore_ascii_case(b"/dev/"))
            });
            Self::any_device(dev, m)
        })
    }

    fn search_glob_hit(
        &self,
        roots: &[String],
        glob: &str,
        recursive: bool,
        m: &mut ComputeBudget,
    ) -> Option<&'static str> {
        let cwd = self.facts.cwd;
        let owned;
        let (variants, unbounded) = match &self.a.glob_search {
            Some((v, u)) => (v.as_slice(), *u),
            None => {
                let resolved_roots: Vec<PathBuf> = if roots.is_empty() {
                    vec![cwd.to_path_buf()]
                } else {
                    roots
                        .iter()
                        .take(words::MAX_USES)
                        .map(|r| lexical_resolve(r, cwd, self.home(), m))
                        .collect()
                };
                owned = glob_search_variants(&resolved_roots, glob, cwd, self.home(), m);
                (owned.0.as_slice(), owned.1)
            }
        };
        if unbounded {
            return None;
        }
        let matchers: Vec<globset::GlobMatcher> = variants
            .iter()
            .filter_map(|norm| match compile_glob(norm, false, m) {
                Some(Ok(g)) => Some(g),
                _ => None,
            })
            .collect();
        if matchers.is_empty() {
            return None;
        }
        let root_lowers: Vec<String> = if roots.is_empty() {
            vec![lower(cwd, m)]
        } else {
            roots
                .iter()
                .map(|r| {
                    let p = lexical_resolve(r, cwd, self.home(), m);
                    lower(&p, m)
                })
                .collect()
        };
        for (probe, hit) in self.s.probes(m).iter() {
            let pp = Path::new(probe);
            let name = pp.file_name()?.to_string_lossy().to_string();
            let Some(hit) = *hit else {
                continue;
            };
            for rl in &root_lowers {
                let Some(rel) = under(probe, rl) else {
                    continue;
                };
                let name_allowed = recursive || !rel.contains('/');
                if spent(
                    m,
                    matchers
                        .len()
                        .saturating_mul(name.len() + probe.len() + rel.len()),
                ) {
                    return None;
                }
                if matchers.iter().any(|g| {
                    (name_allowed && g.is_match(&name))
                        || g.is_match(probe)
                        || (!rel.is_empty() && g.is_match(rel))
                }) {
                    return Some(hit);
                }
            }
        }
        None
    }
}

/// What a search subject's `glob` can name outside every path the subject
/// gives (M1-18, P1). `patterns`: each brace expansion that leaves, made
/// absolute (`/h/u/.ssh/id_*`); `unknown`: a form whose reach can't be read
/// (a backslash, `~user`, a component made of classes and `?` that can be
/// `.` or `..`, `$VAR`, too many expansions).
#[derive(Debug, Default)]
pub(super) struct GlobEscape {
    pub(super) patterns: Vec<PathBuf>,
    pub(super) unknown: bool,
    pub(super) unbounded: bool,
}

impl GlobEscape {
    pub(super) fn leaves(&self) -> bool {
        self.unbounded || self.unknown || !self.patterns.is_empty()
    }
}

/// A pattern component that can match `.` or `..` without being written
/// so (`[.][.]`, `.[.]`, `??`, `[.][.]*`). Plain `*` / `**` are left out:
/// a directory walk never lists `.` or `..` for `*`.
fn class_may_match_dot(class: &str, m: &mut ComputeBudget) -> bool {
    // `class` is `[…]`: both ends are one-byte chars
    let inner = &class[1..class.len() - 1];
    if spent(m, inner.len().saturating_mul(2)) {
        return true;
    }
    if !inner.contains(['!', '^', '.', '\\'])
        && !inner
            .as_bytes()
            .windows(3)
            .any(|w| w[1] == b'-' && w[0] <= b'.' && b'.' <= w[2])
    {
        return false;
    }
    match compile_glob(class, true, m) {
        Some(Ok(g)) => g.is_match("."),
        _ => true,
    }
}

fn may_be_dot_component(c: &str, m: &mut ComputeBudget) -> bool {
    if c == "*" || c == "**" || !c.contains(['[', '?']) {
        return false;
    }
    if !c.contains('?')
        && c.starts_with('[')
        && c.ends_with(']')
        && c.len() >= 2
        // both ends are the one-byte `[` and `]`
        && !c[1..c.len() - 1].contains(['[', ']'])
        && !class_may_match_dot(c, m)
    {
        return false;
    }
    let Some(Ok(g)) = compile_glob(c, true, m) else {
        return true;
    };
    g.is_match(".") || g.is_match("..")
}

fn unescape_glob_backslashes(g: &str, m: &mut ComputeBudget) -> String {
    if spent(m, g.len()) || spent_alloc(m, g.len()) {
        return String::new();
    }
    let mut out = String::with_capacity(g.len());
    let mut chars = g.chars();
    while let Some(c) = chars.next() {
        if c == '\\' {
            if let Some(next) = chars.next() {
                out.push(next);
            } else {
                out.push('\\');
            }
        } else {
            out.push(c);
        }
    }
    out
}

/// Normalizes `./`, `//`, and `literal/..` steps in a glob pattern while
/// keeping `**` and wildcard components intact.
const MAX_GLOB_VARIANTS: usize = 256;

/// Single normalizer for both `glob_escape` and `search_glob_hit`:
/// collapses curdir, empty segments, and `literal/..`, and treats `..` after
/// a single-component wildcard as possibly popping that segment (emitting
/// both popped and as-written forms).
fn apply_dotdot<'a>(
    mut st: Vec<&'a str>,
    abs: bool,
    out: &mut Vec<Vec<&'a str>>,
    cap: usize,
    m: &mut ComputeBudget,
) -> bool {
    if spent(m, st.len() + 1) || spent_alloc(m, (st.len() + 2) * 3 * std::mem::size_of::<&str>()) {
        return false;
    }
    if out.len() > cap.saturating_mul(4).max(16) {
        // a sort compares whole states
        if spent(m, out.len().saturating_mul(st.len() + 1).saturating_mul(8)) {
            return false;
        }
        out.sort_unstable();
        out.dedup();
        if out.len() > cap {
            return false;
        }
    }
    match st.last().copied() {
        None => {
            if !abs {
                st.push("..");
            }
            out.push(st);
        }
        Some("..") => {
            st.push("..");
            out.push(st);
        }
        Some("**") => {
            // `**` matches >= 2 segments: absorbs `..` and stays `**`.
            out.push(st.clone());
            // `**` matches 1 segment: cancelled by `..`.
            st.pop();
            out.push(st.clone());
            // `**` matches 0 segments: `..` acts on what preceded `**`.
            if !apply_dotdot(st, abs, out, cap, m) {
                return false;
            }
        }
        Some(last) if !last.contains(['*', '?', '[']) => {
            st.pop();
            out.push(st);
        }
        Some(_) => {
            let mut popped = st.clone();
            popped.pop();
            out.push(popped);
            st.push("..");
            out.push(st);
        }
    }
    true
}

fn normalize_glob_variants(g: &str, cap: usize, m: &mut ComputeBudget) -> Option<Vec<String>> {
    let abs = g.starts_with('/');
    let mut states: Vec<Vec<&str>> = vec![vec![]];
    for c in g.split('/') {
        if spent(m, c.len() + states.len()) {
            return None;
        }
        match c {
            "" | "." => {}
            "**" => {
                for st in &mut states {
                    if st.last().copied() != Some("**") {
                        st.push(c);
                    }
                }
                if spent(m, states.len().saturating_mul(16)) {
                    return None;
                }
                states.sort_unstable();
                states.dedup();
            }
            ".." => {
                let mut next = Vec::with_capacity(states.len());
                for st in states {
                    if !apply_dotdot(st, abs, &mut next, cap, m) {
                        return None;
                    }
                }
                if spent(m, next.len().saturating_mul(16)) {
                    return None;
                }
                next.sort_unstable();
                next.dedup();
                if next.len() > cap {
                    return None;
                }
                states = next;
            }
            _ => {
                if spent_alloc(m, states.len() * std::mem::size_of::<&str>()) {
                    return None;
                }
                for st in &mut states {
                    st.push(c);
                }
            }
        }
    }
    let mut out: Vec<String> = Vec::with_capacity(states.len());
    for st in states {
        let n = st.iter().map(|s| s.len() + 1).sum::<usize>() + 1;
        if spent(m, n + out.len()) || spent_alloc(m, n) {
            return None;
        }
        let s = if abs {
            format!("/{}", st.join("/"))
        } else if st.is_empty() {
            ".".to_string()
        } else {
            st.join("/")
        };
        if !out.contains(&s) {
            out.push(s);
        }
    }
    Some(out)
}

/// Widens `?` and any character class `[...]` that can match `.` to `.`.
fn widen_pattern_dots(s: &str, m: &mut ComputeBudget) -> String {
    if spent(m, s.len()) || spent_alloc(m, s.len()) {
        return String::new();
    }
    let bytes = s.as_bytes();
    let mut out = String::with_capacity(s.len());
    let mut i = 0;
    while i < bytes.len() {
        // `i` only moves by whole chars or to just past an ASCII `]`
        let Some(ch) = s.get(i..).and_then(|r| r.chars().next()) else {
            break;
        };
        let len = ch.len_utf8();
        if ch == '?' {
            out.push('.');
            i += len;
        } else if ch == '[' {
            let mut j = i + 1;
            if j < bytes.len() && (bytes[j] == b'!' || bytes[j] == b'^') {
                j += 1;
            }
            if j < bytes.len() && bytes[j] == b']' {
                j += 1;
            }
            while j < bytes.len() && bytes[j] != b']' {
                if bytes[j] == b'\\' && j + 1 < bytes.len() {
                    j += 2;
                } else {
                    j += 1;
                }
            }
            if j < bytes.len() && bytes[j] == b']' {
                // `i` is at `[` and `j` at `]`, both one-byte chars
                let class = &s[i..=j];
                if class_may_match_dot(class, m) {
                    out.push('.');
                } else {
                    out.push_str(class);
                }
                i = j + 1;
            } else {
                out.push(ch);
                i += len;
            }
        } else {
            out.push(ch);
            i += len;
        }
    }
    out
}

/// If a `[...]` class can contain or span `/`, returns a variant replacing it
/// with `/`.
fn widen_pattern_slashes(s: &str, m: &mut ComputeBudget) -> Option<String> {
    if spent(m, s.len().saturating_mul(2)) || spent_alloc(m, s.len()) {
        return None;
    }
    let bytes = s.as_bytes();
    let mut out = String::with_capacity(s.len());
    let mut changed = false;
    let mut i = 0;
    while i < bytes.len() {
        // `i` only moves by whole chars or to just past an ASCII `]`
        let Some(ch) = s.get(i..).and_then(|r| r.chars().next()) else {
            break;
        };
        let len = ch.len_utf8();
        if ch == '[' {
            let mut j = i + 1;
            if j < bytes.len() && (bytes[j] == b'!' || bytes[j] == b'^') {
                j += 1;
            }
            if j < bytes.len() && bytes[j] == b']' {
                j += 1;
            }
            while j < bytes.len() && bytes[j] != b']' {
                if bytes[j] == b'\\' && j + 1 < bytes.len() {
                    j += 2;
                } else {
                    j += 1;
                }
            }
            if j < bytes.len() && bytes[j] == b']' {
                // `i` is at `[` and `j` at `]`, both one-byte chars
                let class = &s[i..=j];
                let inner = &s[i + 1..j];
                let has_slash = inner.contains('/')
                    || inner
                        .as_bytes()
                        .windows(3)
                        .any(|w| w[1] == b'-' && w[0] <= b'/' && b'/' <= w[2]);
                if has_slash {
                    out.push('/');
                    changed = true;
                } else {
                    out.push_str(class);
                }
                i = j + 1;
                continue;
            }
        }
        out.push(ch);
        i += len;
    }
    changed.then_some(out)
}

/// Widens `$VAR` / `${VAR}` in a glob as possibly an empty string, `**`, or
/// any absolute path `/**`.
fn expand_glob_vars(s: &str, m: &mut ComputeBudget) -> Vec<String> {
    if !s.contains('$') {
        return vec![];
    }
    if spent(m, s.len().saturating_mul(2)) || spent_alloc(m, s.len().saturating_mul(4) + 16) {
        return vec![];
    }
    let mut as_globstar = String::new();
    let mut as_empty = String::new();
    let mut first_abs: Option<String> = None;
    let bytes = s.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'$' {
            // `i` is at the one-byte `$` (and `i + 1` at `{`), so `i + 2`
            // and every end below are char boundaries
            let end = if i + 1 < bytes.len() && bytes[i + 1] == b'{' {
                s[i + 2..].find('}').map_or(bytes.len(), |k| i + 2 + k + 1)
            } else {
                let mut k = i + 1;
                while k < bytes.len() && (bytes[k].is_ascii_alphanumeric() || bytes[k] == b'_') {
                    k += 1;
                }
                k
            };
            as_globstar.push_str("**");
            if first_abs.is_none() {
                let rest = &s[end..];
                first_abs = Some(if rest.starts_with('/') || rest.is_empty() {
                    format!("/**{rest}")
                } else {
                    format!("/**/{rest}")
                });
            }
            i = end;
        } else {
            let Some(ch) = s.get(i..).and_then(|r| r.chars().next()) else {
                break;
            };
            as_globstar.push(ch);
            as_empty.push(ch);
            i += ch.len_utf8();
        }
    }
    let mut out = vec![as_globstar, as_empty];
    if let Some(a) = first_abs {
        out.push(a);
    }
    out
}

#[derive(Default)]
struct GlobCandidates {
    variants: Vec<String>,
    unknown: bool,
    unbounded: bool,
}

/// Shared brace-expansion, home-expansion, and dot/slash/`$VAR` widening,
/// capped at `MAX_GLOB_VARIANTS` without sampling on overflow.
fn expand_glob_candidates(
    glob: &str,
    cwd: &Path,
    home: &Path,
    m: &mut ComputeBudget,
) -> GlobCandidates {
    let mut res = GlobCandidates::default();
    if spent(m, glob.len()) || glob.contains('\0') {
        res.unbounded = true;
        return res;
    }
    let mut raw = vec![own(glob, m)];
    if glob.contains('\\') {
        res.unknown = true;
        raw.push(unescape_glob_backslashes(glob, m));
    }
    let mut expansions = vec![];
    for r in raw {
        if let Some(exps) = words::brace_expand(&r, m) {
            expansions.extend(exps);
        } else {
            res.unknown = true;
            res.unbounded = true;
            res.variants.clear();
            return res;
        }
    }
    let mut seen = std::collections::HashSet::new();
    for e in expansions {
        if m.is_exhausted() {
            res.unbounded = true;
            return res;
        }
        if e.is_empty() {
            continue;
        }
        let h = words::expand_home(&e, home, cwd, m);
        if let Some(rest) = h.strip_prefix('~')
            && !rest.is_empty()
            && !rest.starts_with('/')
        {
            res.unknown = true;
            continue;
        }
        if h.split('/').any(|c| may_be_dot_component(c, m)) {
            res.unknown = true;
        }
        let mut bases = vec![own(&h, m)];
        if h.contains('$') {
            res.unknown = true;
            bases.extend(expand_glob_vars(&h, m));
        }
        let mut cands: Vec<String> = vec![];
        for b in bases {
            if !shell::contains_str(&cands, &b, m) {
                cands.push(own(&b, m));
            }
            let dots = widen_pattern_dots(&b, m);
            if dots != b && !shell::contains_str(&cands, &dots, m) {
                cands.push(own(&dots, m));
            }
            if let Some(sl) = widen_pattern_slashes(&b, m) {
                res.unknown = true;
                if !shell::contains_str(&cands, &sl, m) {
                    cands.push(own(&sl, m));
                }
                let sl_dots = widen_pattern_dots(&sl, m);
                if sl_dots != sl && !shell::contains_str(&cands, &sl_dots, m) {
                    cands.push(sl_dots);
                }
            }
            if dots != b
                && let Some(dots_sl) = widen_pattern_slashes(&dots, m)
            {
                res.unknown = true;
                if !shell::contains_str(&cands, &dots_sl, m) {
                    cands.push(dots_sl);
                }
            }
        }
        for cand in cands {
            if cand.is_empty() {
                continue;
            }
            if spent(m, cand.len()) || spent_alloc(m, cand.len() + 32) {
                res.unbounded = true;
                return res;
            }
            if seen.insert(cand.clone()) {
                if res.variants.len() >= MAX_GLOB_VARIANTS {
                    res.unknown = true;
                    res.unbounded = true;
                    res.variants.clear();
                    return res;
                }
                res.variants.push(cand);
            }
        }
    }
    res
}

fn search_variants_from_cands(
    roots: &[PathBuf],
    cwd: &Path,
    home: &Path,
    cands: &GlobCandidates,
    m: &mut ComputeBudget,
) -> (Vec<String>, bool) {
    if cands.unbounded {
        return (vec![], true);
    }
    let mut out = vec![];
    let mut seen = std::collections::HashSet::new();
    let mut unjoined_norm = 0usize;
    let mut joined_norm = 0usize;
    let mut push_norms = |pat: &str, total: &mut usize, m: &mut ComputeBudget| -> bool {
        let remaining = MAX_GLOB_VARIANTS.saturating_sub(*total);
        if remaining == 0 {
            return false;
        }
        let Some(norms) = normalize_glob_variants(pat, remaining, m) else {
            return false;
        };
        *total += norms.len();
        if *total > MAX_GLOB_VARIANTS {
            return false;
        }
        for n in norms {
            // `dev`'s `to_lowercase().replace('ſ', "s")`, as it was
            if spent(m, n.len().saturating_mul(2)) || spent_alloc(m, n.len().saturating_mul(3)) {
                return false;
            }
            let norm = n.to_lowercase().replace('ſ', "s");
            if !norm.is_empty() && seen.insert(norm.clone()) {
                out.push(norm);
            }
        }
        true
    };
    for gv in &cands.variants {
        if gv.is_empty() {
            continue;
        }
        if !push_norms(gv, &mut unjoined_norm, m) {
            return (vec![], true);
        }
        let anchored = gv.starts_with('/') || gv.starts_with('~');
        if !anchored {
            for r in roots {
                let rs = r.to_string_lossy();
                if spent_alloc(m, rs.len() + gv.len() + 1) {
                    return (vec![], true);
                }
                let joined = format!("{}/{}", rs.trim_end_matches('/'), gv);
                if !push_norms(&joined, &mut joined_norm, m) {
                    return (vec![], true);
                }
            }
        } else {
            let expanded = words::expand_home(gv, home, cwd, m);
            if expanded != *gv && !push_norms(&expanded, &mut joined_norm, m) {
                return (vec![], true);
            }
        }
    }
    (out, false)
}

fn glob_search_variants(
    roots: &[PathBuf],
    glob: &str,
    cwd: &Path,
    home: &Path,
    m: &mut ComputeBudget,
) -> (Vec<String>, bool) {
    let cands = expand_glob_candidates(glob, cwd, home, m);
    search_variants_from_cands(roots, cwd, home, &cands, m)
}

fn escape_from_cands(
    roots: &[PathBuf],
    cwd: &Path,
    home: &Path,
    cands: &GlobCandidates,
    m: &mut ComputeBudget,
) -> GlobEscape {
    let mut out = GlobEscape {
        patterns: vec![],
        unknown: cands.unknown,
        unbounded: cands.unbounded,
    };
    if cands.unbounded {
        return out;
    }
    let mut total_norm = 0usize;
    for gv in &cands.variants {
        check_escape_variant(gv, roots, cwd, home, &mut total_norm, &mut out, m);
        if out.unbounded || m.is_exhausted() {
            break;
        }
    }
    out
}

fn check_escape_variant(
    variant: &str,
    roots: &[PathBuf],
    cwd: &Path,
    home: &Path,
    total_norm: &mut usize,
    out: &mut GlobEscape,
    m: &mut ComputeBudget,
) {
    if variant.is_empty() {
        return;
    }
    let is_pat = |c: &str| c.contains(['*', '?', '[']);
    let anchored = variant.starts_with('/') || variant.starts_with('~');
    let raw_joined: Vec<String> = if anchored {
        vec![words::expand_home(variant, home, cwd, m)]
    } else {
        let mut v = vec![];
        for r in roots {
            let rs = r.to_string_lossy();
            if spent_alloc(m, rs.len() + variant.len() + 1) {
                return;
            }
            v.push(format!("{}/{}", rs.trim_end_matches('/'), variant));
        }
        v
    };
    for j in raw_joined {
        let remaining = MAX_GLOB_VARIANTS.saturating_sub(*total_norm);
        if remaining == 0 {
            out.unbounded = true;
            out.unknown = true;
            return;
        }
        let Some(norms) = normalize_glob_variants(&j, remaining, m) else {
            out.unbounded = true;
            out.unknown = true;
            return;
        };
        *total_norm += norms.len();
        if *total_norm > MAX_GLOB_VARIANTS {
            out.unbounded = true;
            out.unknown = true;
            return;
        }
        for n in norms {
            if spent(m, n.len().saturating_mul(2) + roots.len())
                || spent_alloc(m, n.len().saturating_mul(2) + 32)
            {
                return;
            }
            let abs = PathBuf::from(&n);
            // the folder the walk starts from: the literal components
            let mut start = PathBuf::new();
            for c in abs.components() {
                if is_pat(&c.as_os_str().to_string_lossy()) {
                    break;
                }
                start.push(c.as_os_str());
            }
            let inside = roots.iter().any(|r| start.starts_with(r));
            if !inside && !out.patterns.contains(&abs) {
                if out.patterns.len() >= MAX_GLOB_VARIANTS {
                    out.unbounded = true;
                    out.unknown = true;
                    return;
                }
                out.patterns.push(abs);
            }
        }
    }
}

/// Words split on blanks, keeping a `$(…)`, `` `…` `` or quoted part whole
/// (`$(brew --prefix)/bin/jq` is one word), for the raw text check.
pub(super) fn raw_words(t: &str, m: &mut ComputeBudget) -> Vec<String> {
    let mut out = vec![];
    if spent(m, t.len()) {
        return out;
    }
    let mut cur = String::new();
    let mut depth = 0usize;
    let mut quote: Option<char> = None;
    let mut tick = false;
    let mut prev = ' ';
    for c in t.chars() {
        match c {
            _ if quote.is_some() => {
                if Some(c) == quote {
                    quote = None;
                }
            }
            '\'' | '"' => quote = Some(c),
            '`' => tick = !tick,
            '(' if prev == '$' || depth > 0 => depth += 1,
            ')' if depth > 0 => depth -= 1,
            c if c.is_whitespace() && depth == 0 && !tick => {
                if !cur.is_empty() {
                    // the slot, and the word's buffer, are charged as they
                    // grow (review 3, finding 9)
                    if super::grow(&mut out, m) {
                        return out;
                    }
                    out.push(std::mem::take(&mut cur));
                }
                prev = c;
                continue;
            }
            _ => {}
        }
        if super::grow_str(&mut cur, c.len_utf8(), m) {
            return out;
        }
        cur.push(c);
        prev = c;
    }
    if !cur.is_empty() && !super::grow(&mut out, m) {
        out.push(cur);
    }
    out
}

/// `curl … | sh` as text, for lines the lexer got wrong: the text after the
/// first pipe that follows a downloader's name, up to a `;`, `&` or newline.
///
/// The text is read once for all the names in it (issue 48): names before
/// the same pipe share it, and a pipe into a command that its name settles
/// ([`stdin_is_data`]) reads no further than the name. A pipe into any other
/// command reads the rest of its segment, charged each time.
pub(super) fn raw_pipe_to_shell(t: &str, m: &mut ComputeBudget) -> bool {
    if spent(m, t.len()) || spent_alloc(m, t.len().saturating_mul(3)) {
        return false;
    }
    let l = t.to_lowercase();
    for dl in ["curl", "wget"] {
        if spent(m, l.len()) {
            return false;
        }
        let Some(i) = l.find(dl) else { continue };
        // `i` starts the ASCII `dl`, so it is a char boundary
        let rest = &l[i..];
        // the separators after that name, the names between them and the
        // ends of the segments, each read once
        if spent(m, 2 * rest.len()) {
            return false;
        }
        let mut piece = 0;
        let mut end = 0;
        let mut run = Run::default();
        for (at, sep) in rest.match_indices([';', '\n', '&', '|']) {
            let named = rest[piece..at].contains(dl);
            piece = at + 1;
            if sep != "|" || !named {
                continue;
            }
            if end < at {
                end = rest[at..]
                    .find([';', '\n', '&'])
                    .map_or(rest.len(), |k| at + k);
            }
            let segment = &rest[..end];
            if run.settles(segment, at + 1, m) {
                continue;
            }
            let w = raw_words(&segment[at + 1..], m);
            let eff: Vec<String> = shell::unwrap(&w, m);
            if reads_stdin_as_code(&eff, EnvRead::AsBefore, m) {
                return true;
            }
        }
    }
    false
}

/// The text without blanks that [`Run::settles`] read last, kept so that the
/// pipes inside it (`curl|curl|…`) don't read it again.
#[derive(Default)]
struct Run {
    end: usize,
    /// After its last `/`, or its start.
    name: usize,
    /// After its last character that a plain name doesn't hold.
    odd: usize,
}

impl Run {
    /// Whether the command that starts at `from` in `t` never runs its stdin
    /// as code, whatever its arguments: `raw_words`, `shell::unwrap` and
    /// `reads_stdin_as_code` would read `t[from..]` and answer no. Called in
    /// the order of the text; charged as it reads.
    fn settles(&mut self, t: &str, from: usize, m: &mut ComputeBudget) -> bool {
        let mut start = from;
        for c in t[from..].chars() {
            if spent(m, 1) {
                return false;
            }
            if !c.is_whitespace() {
                break;
            }
            start += c.len_utf8();
        }
        if start == t.len() {
            // no command at all
            return true;
        }
        if self.end <= start {
            *self = Self {
                end: t.len(),
                name: start,
                odd: 0,
            };
            for (k, c) in t[start..].char_indices() {
                if spent(m, 1) {
                    return false;
                }
                let next = start + k + c.len_utf8();
                if c.is_whitespace() {
                    self.end = start + k;
                    break;
                } else if c == '/' {
                    self.name = next;
                } else if matches!(c, '\'' | '"' | '`' | '$') || !c.is_ascii() {
                    self.odd = next;
                }
            }
        }
        // a quote or a `$(` may carry the word past a blank, and only an
        // ASCII name (lowercase already) is its own fold
        if self.odd > start {
            return false;
        }
        // the word is `t[start..self.end]`, all ASCII. Every name the checks
        // know is shorter than this, and so is every prefix they look for.
        const LONGEST: usize = 32;
        let name = &t[self.name.max(start)..self.end];
        let name = &name[..name.len().min(LONGEST)];
        !spent(m, 2 * LONGEST) && stdin_is_data(name, m)
    }
}

/// Whether a command with this plain name (no path, no `$`, no `` ` ``)
/// never runs its stdin as code, whatever its arguments: no wrapper or
/// reserved word that [`shell::unwrap`] reads through, and none of the names
/// [`reads_stdin_as_code`] asks about.
fn stdin_is_data(name: &str, m: &mut ComputeBudget) -> bool {
    !(shell::unwraps(name)
        || shell::STDIN_SCRIPTS.contains(&name)
        || matches!(name, "source" | ".")
        || is_interpreter(name, m))
}

/// Every `HARD_DENY_DEFAULTS` entry (in list order) the call hits, by
/// `dev`'s `hard_deny`. `dev` returned only the first; the rev 4 decision
/// (§1 step 2) takes the first in the same order.
pub(super) fn hard_deny(
    facts: &CallFacts<'_>,
    a: &Analysis,
    s: &Sensitive,
    m: &mut ComputeBudget,
) -> Vec<&'static str> {
    let Some(units) = unit_facts(facts.hooks, &a.units, m) else {
        return vec![];
    };
    let real = real_cwds(facts, a, m);
    // `no_links`' one shared allocation (its counts)
    if spent_alloc(m, 2 * std::mem::size_of::<usize>()) {
        return vec![];
    }
    let ctx = Ctx {
        facts,
        a,
        s,
        units,
        real,
        linked: std::cell::RefCell::new([HashMap::new(), HashMap::new()]),
        no_links: Rc::from(Vec::new()),
        moves: std::cell::OnceCell::new(),
        positions: std::cell::RefCell::default(),
    };
    let hits = ctx.check(m);
    HARD_DENY_DEFAULTS
        .iter()
        .map(|d| d.id)
        .filter(|id| hits.contains(id))
        .collect()
}
