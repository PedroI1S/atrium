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

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use atrium_protocol::agent::ToolKind;
use atrium_protocol::policy::HARD_DENY_DEFAULTS;
use globset::GlobBuilder;

use crate::policy::RedirectOp;
use crate::policy::model::{ComputeBudget, FoldRules, ProtectedSet};
use crate::policy::v4::paths::sensitive::{
    ASK_FILES, ASK_NAME_PREFIXES, ASK_TREES, BROWSER_FILES, BROWSER_ROOTS, CRED_FILES, CRED_TREES,
    SSH_PROBES, fold_path_listed,
};

use super::shell::{self, Unit, base, own};
use super::words::{self, CwdState, Role, Use, Walk, WalkOpts, lexical_resolve};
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
    pub(super) hooks: &'a Hooks,
}

/// Rev 4 facts the restored `dev` matching is run with (P5 round 4; review 3,
/// findings 2, 3 and 4). Each comes from the exact model, so the hook applies
/// only where the model read the same word.
#[derive(Debug, Default)]
pub(crate) struct Hooks {
    /// `(command name, word)` of operands P3's table reads as a pattern,
    /// text, ref or archive member, and never as a path in the same call
    /// (§11 item 9, §6): `grep .npmrc README.md` reads no `~/.npmrc`.
    pub(crate) non_path: std::collections::HashSet<(String, String)>,
    /// Words whose glob characters are all quoted or escaped, and that never
    /// appear with an unquoted glob character (§3 provenance, §5, §10 row
    /// 9): the restored matching reads them as literal names, not globs.
    pub(crate) quoted_literal: std::collections::HashSet<String>,
    /// P2's established canonical paths for an operand word (§5), fed into
    /// `dev`'s command-specific checks as `dev`'s gate fed its resolutions
    /// (`aligned`, `all_paths`): `rm -rf link/subdir` with `link` outside the
    /// folder is a recursive delete outside it.
    pub(crate) canonical: HashMap<String, Vec<PathBuf>>,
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
fn unknown_words_could_be_dangerous(
    invocations: &[shell::UnboundedUnknown],
    cwd: &Path,
    home: &Path,
    s: &Sensitive,
    m: &mut ComputeBudget,
) -> bool {
    invocations.iter().any(|inv| {
        let words = &inv.words;
        let is_script_or_flock = words
            .first()
            .is_some_and(|w| matches!(&*base(w, m), "script" | "flock"));
        (1..words.len()).any(|i| {
            let w = &words[i];
            if unknown_tok_dangerous(w, cwd, home, s, inv.piped, m) {
                return true;
            }
            if let Some((_, val)) = w.split_once('=')
                && val
                    .split_whitespace()
                    .any(|t| unknown_tok_dangerous(t, cwd, home, s, inv.piped, m))
            {
                return true;
            }
            if w.starts_with('-') && !w.starts_with("--") {
                for flag in ['C', 'S'] {
                    // `w` starts with the one-byte `-`, and `pos` is the
                    // byte index of a one-byte flag letter
                    if let Some(pos) = w[1..].find(flag) {
                        let after = &w[1 + pos + 1..];
                        if after
                            .split_whitespace()
                            .any(|t| unknown_tok_dangerous(t, cwd, home, s, inv.piped, m))
                        {
                            return true;
                        }
                    }
                }
            }
            // Separate argument word after -S/--split-string, -C/--chdir, or script/flock -c/--command.
            let takes_split_arg = (w.starts_with("--")
                && !w.contains('=')
                && w.len() >= 3
                && ("--split-string".starts_with(w.as_str())
                    || "--chdir".starts_with(w.as_str())
                    || (is_script_or_flock && "--command".starts_with(w.as_str()))))
                || (w.starts_with('-')
                    && !w.starts_with("--")
                    && (w.ends_with(['S', 'C']) || (is_script_or_flock && w.ends_with('c'))));
            if takes_split_arg
                && let Some(next) = words.get(i + 1)
                && next
                    .split_whitespace()
                    .any(|t| unknown_tok_dangerous(t, cwd, home, s, inv.piped, m))
            {
                return true;
            }
            false
        })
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
/// each string of `ToolSubject::Unknown`), resolved lexically.
pub(super) fn analyze_line(
    line: &str,
    start: &Path,
    home: &Path,
    s: &Sensitive,
    m: &mut ComputeBudget,
) -> Analysis {
    let mut a = Analysis {
        start: start.to_path_buf(),
        ..Analysis::default()
    };
    a.raw.push(own(line, m));
    if line.len() > MAX_BYTES {
        a.overflow = true;
        return a;
    }
    let l = shell::lex(line, m);
    if !l.unbounded_unknown_words.is_empty() {
        a.unbounded_unknown_dangerous =
            unknown_words_could_be_dangerous(&l.unbounded_unknown_words, start, home, s, m);
    }
    a.units = l.units;
    if l.overflow || a.units.len() > MAX_UNITS {
        a.overflow = true;
        return a;
    }
    let walk: Walk = words::walk(&a.units, start, home, &resolve, WalkOpts::default(), m);
    finish(a, walk, m)
}

/// The same analysis over units given by the caller (P1's tolerant units,
/// converted), with no raw text: see `WalkOpts::fixed_cwd`.
pub(super) fn analyze_units(
    units: Vec<Unit>,
    start: &Path,
    home: &Path,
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
    let opts = WalkOpts { fixed_cwd: true };
    let walk: Walk = words::walk(&a.units, start, home, &resolve, opts, m);
    finish(a, walk, m)
}

/// `dev`'s `analyze_with` for path strings named outside a command line: a
/// `file://` fetch, and the `path_like` strings of an MCP call's input
/// (`deny.rs:296`), each a pseudo-use read from the session's directory.
pub(super) fn analyze_path_strings(
    strings: &[&str],
    cwd: &Path,
    home: &Path,
    m: &mut ComputeBudget,
) -> Analysis {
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
            role: Role::Read,
            unit: usize::MAX,
            paths,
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

pub(super) struct Sensitive {
    home: String,
    data: Vec<String>,
    protected: Vec<String>,
    /// Folders linked from `~/.ssh` (rev 4's `ssh_linked_dirs`, canonical,
    /// folded): `dev`'s gate hard-denied what reaches them
    /// (`reaches_linked_ssh_dir`), and §11 item 17 protects them for reads
    /// too (P5 round 4).
    ssh_linked: Vec<String>,
    raw_forms: Vec<(String, &'static str)>,
}

impl Sensitive {
    /// `dev`'s `Sensitive::new`, from rev 4's protected set (the seam):
    /// `home`, `atrium_data_paths` and `atrium_protected_paths`, folded.
    pub(super) fn new(protected: &ProtectedSet, m: &mut ComputeBudget) -> Self {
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
        Self {
            home,
            data,
            protected,
            ssh_linked,
            raw_forms,
        }
    }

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

    /// A glob whose leading components match a protected tree's, as the
    /// shell would expand them, reaches into that tree: `dev`'s gate expanded
    /// the glob on disk (`expand_glob`, `glob_reaches`, `in_trees`); the
    /// restored pass reads the components against rev 4's protected trees
    /// instead (P5 round 4): Atrium's data (any access), Atrium's protected
    /// paths (writes), folders linked from `~/.ssh`, and the credential
    /// trees. `~/.ssh` itself is left to `dev`'s key probes, so a glob that
    /// names a public key stays ordinary.
    fn tree_glob_hit(
        &self,
        glob: &ShellGlob,
        role: Role,
        m: &mut ComputeBudget,
    ) -> Option<&'static str> {
        for d in &self.data {
            if glob.reaches(d, m) {
                return Some("atrium-self");
            }
        }
        if role != Role::Read {
            for d in &self.protected {
                if glob.reaches(d, m) {
                    return Some("atrium-self");
                }
            }
        }
        for d in &self.ssh_linked {
            if glob.reaches(d, m) {
                return Some("credential-read");
            }
        }
        for t in CRED_TREES {
            if spent_alloc(m, self.home.len() + 1 + t.len()) {
                return None;
            }
            let tree = format!("{}/{t}", self.home);
            if glob.reaches(&tree, m) {
                return Some("credential-read");
            }
        }
        None
    }

    /// The hard-deny entry hit by reading (or, for `Write`, writing) `p`.
    pub(super) fn hit(&self, p: &Path, role: Role, m: &mut ComputeBudget) -> Option<&'static str> {
        let pl = lower(p, m);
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
            if under(&pl, d).is_some() {
                return Some("atrium-self");
            }
        }
        if role != Role::Read {
            for d in &self.protected {
                if under(&pl, d).is_some() {
                    return Some("atrium-self");
                }
            }
        }
        // §11 item 17 / `dev`'s `reaches_linked_ssh_dir` (seam, P5 round 4)
        if self.ssh_linked.iter().any(|d| under(&pl, d).is_some()) {
            return Some("credential-read");
        }
        let rest = under(&pl, &self.home)?;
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

    /// Representative sensitive paths a glob could be hitting.
    fn probes(&self, m: &mut ComputeBudget) -> Vec<String> {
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
        // literal directory prefix
        if spent(m, pl.len()) || spent_alloc(m, pl.len() + 8) {
            return None;
        }
        let mut prefix = PathBuf::new();
        for c in Path::new(&pl).components() {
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
        let glob = ShellGlob::new(&pl, m);
        for probe in self.probes(m) {
            if glob.is_match(&probe, m)
                && let Some(h) = self.hit(Path::new(&probe), Role::Read, m)
            {
                return Some(h);
            }
        }
        self.tree_glob_hit(&glob, role, m)
    }

    pub(super) fn is_ssh_dir(&self, p: &Path, m: &mut ComputeBudget) -> bool {
        let pl = lower(p, m);
        if spent(m, pl.len()) || spent_alloc(m, self.home.len() + 5) {
            return false;
        }
        pl == format!("{}/.ssh", self.home)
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
        if spent(m, n.saturating_mul(pl.len() + self.home.len() + 40))
            || spent_alloc(m, n.saturating_mul(self.home.len() + 48))
        {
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
        let home_ssh = format!("{}/.ssh/", self.home);
        for anchor in ["~/.ssh/", "$home/.ssh/", "${home}/.ssh/", home_ssh.as_str()] {
            let mut rest = t.as_str();
            loop {
                if spent(m, rest.len() + anchor.len()) {
                    return None;
                }
                let Some(i) = rest.find(anchor) else { break };
                // `i` is where `anchor` starts and `anchor` is whole
                // chars, so `i + anchor.len()` is a char boundary
                rest = &rest[i + anchor.len()..];
                let name: String = rest
                    .chars()
                    .take_while(|c| !c.is_whitespace() && !matches!(c, ';' | '|' | '&' | ')' | '`'))
                    .collect();
                if !name.is_empty()
                    && !(name.ends_with(".pub")
                        || name.starts_with("known_hosts")
                        || name == "config"
                        || name == "authorized_keys")
                {
                    return Some("credential-read");
                }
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
    Some(
        GlobBuilder::new(p)
            .literal_separator(literal_separator)
            .build()
            .map(|g| g.compile_matcher())
            .map_err(|_| ()),
    )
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

    /// Whether the pattern's leading components match every component of
    /// `tree` (folded, absolute), shell-style (`*` and `?` don't match a
    /// leading dot), so its expansions are `tree` or below it. A `**`
    /// pattern is left to the probes.
    fn reaches(&self, tree: &str, m: &mut ComputeBudget) -> bool {
        if self.whole.is_some() || self.parts.is_empty() {
            return false;
        }
        if spent(m, tree.len().saturating_mul(4)) {
            return false;
        }
        let tc: Vec<&str> = tree.split('/').collect();
        self.parts.len() >= tc.len()
            && self.parts.iter().zip(&tc).all(|((dot, g), q)| {
                (*dot || !q.starts_with('.')) && g.as_ref().is_some_and(|g| g.is_match(q))
            })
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
        let qc: Vec<&str> = probe.split('/').collect();
        qc.len() == self.parts.len()
            && self.parts.iter().zip(&qc).all(|((dot, g), q)| {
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

pub(super) fn reads_stdin_as_code(eff: &[String], m: &mut ComputeBudget) -> bool {
    reads_stdin_as_code_at(eff, 0, m)
}

fn reads_stdin_as_code_at(eff: &[String], depth: u8, m: &mut ComputeBudget) -> bool {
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
                        && reads_stdin_as_code_at(&u, depth + 1, m))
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
            let l = shell::lex(&code, m);
            for u in &l.units {
                for e in u.readings() {
                    if reads_stdin_as_code_at(e, depth + 1, m) {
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
        "grep" | "egrep" | "fgrep" | "zgrep" | "ggrep" => eff[1..].iter().any(|a| {
            matches!(
                a.as_str(),
                "--recursive" | "--dereference-recursive" | "--directories=recurse"
            ) || a.starts_with("--rec")
                || a.starts_with("--deref")
                || (a.starts_with('-')
                    && !a.starts_with("--")
                    && (a[1..].contains(['r', 'R']) || a.contains("drecurse")))
        }),
        _ => false,
    }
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

fn contains_downloader(body: &str, m: &mut ComputeBudget) -> bool {
    let l = shell::lex(body, m);
    l.units.iter().any(|u| {
        u.eff
            .first()
            .is_some_and(|f| DOWNLOADERS.contains(&&*base(f, m)))
    })
}

fn force_push(eff: &[String], m: &mut ComputeBudget) -> bool {
    if eff.first().map(|f| base(f, m)).as_deref() != Some("git") {
        return false;
    }
    // every word is read a bounded number of times below
    if spent(m, strings_bytes(eff).saturating_mul(4)) {
        return false;
    }
    // skip git's own options up to the subcommand
    let mut i = 1;
    while i < eff.len() {
        let w = eff[i].as_str();
        if matches!(
            w,
            "-C" | "-c"
                | "--git-dir"
                | "--work-tree"
                | "--namespace"
                | "--super-prefix"
                | "--config-env"
                | "--exec-path"
        ) {
            i += 2;
        } else if w.starts_with('-') {
            i += 1;
        } else {
            break;
        }
    }
    if eff.get(i).map(String::as_str) != Some("push") {
        return false;
    }
    let mut force = false;
    let mut positional: Vec<&str> = vec![];
    let mut implicit = false;
    let mut after_dd = false;
    let mut j = i + 1;
    while j < eff.len() {
        let w = eff[j].as_str();
        j += 1;
        if after_dd || !w.starts_with('-') || w == "-" {
            positional.push(w);
            continue;
        }
        if w == "--" {
            after_dd = true;
        } else if w.starts_with("--") {
            let name = w.split('=').next().unwrap_or(w);
            // git takes unique prefixes of long options (`--force-w`, `--mirr`)
            let pfx = |full: &str| name.len() >= 4 && full.starts_with(name);
            if [
                "--force",
                "--force-with-lease",
                "--force-if-includes",
                "--mirror",
            ]
            .iter()
            .any(|f| pfx(f))
            {
                force = true;
            } else if ["--all", "--tags", "--branches", "--prune"]
                .iter()
                .any(|f| pfx(f))
            {
                implicit = true;
            } else if matches!(name, "--push-option" | "--receive-pack" | "--exec")
                && !w.contains('=')
            {
                j += 1;
            }
        } else {
            // `w` starts with the one-byte `-`, so `w[1..]` is a char boundary
            if w[1..].contains('f') {
                force = true;
            }
            if w == "-o" {
                j += 1;
            }
        }
    }
    let refspecs: &[&str] = if positional.len() > 1 {
        &positional[1..]
    } else {
        &[]
    };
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
        return implicit || refspecs.is_empty() || refspecs.iter().any(|s| check(s));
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

impl Ctx<'_> {
    fn home(&self) -> &Path {
        self.facts.home
    }

    fn is_home_or_ancestor(&self, p: &Path, m: &mut ComputeBudget) -> bool {
        let pl = lower(p, m);
        under(&lower(self.home(), m), &pl).is_some()
    }

    /// `dev`'s glob test on a word (`*`, `?`, `[`), minus the words whose
    /// glob characters the exact model saw quoted (§3 provenance hook).
    fn globby(&self, word: &str, m: &mut ComputeBudget) -> bool {
        if spent(m, word.len().saturating_mul(2)) {
            return false;
        }
        word.contains(['*', '?', '[']) && !self.facts.hooks.quoted_literal.contains(word)
    }

    /// Resolutions of `word` as used by unit `i`.
    fn target_paths(&self, i: usize, word: &str, m: &mut ComputeBudget) -> Vec<PathBuf> {
        let mut out = vec![];
        let mut found = false;
        if spent(m, word.len()) || spent_alloc(m, word.len()) {
            return out;
        }
        // P2's established canonical paths for the word (review 3, finding
        // 4), as `dev`'s gate added its resolutions (`all_paths`)
        if let Some(c) = self.facts.hooks.canonical.get(word) {
            for p in c {
                if spent_alloc(m, p.as_os_str().len() + std::mem::size_of::<PathBuf>()) {
                    return out;
                }
                out.push(p.clone());
            }
        }
        if self.a.fixed_cwd
            && !Path::new(&words::expand_home(word, self.home(), &self.a.start, m)).is_absolute()
        {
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
            let cwd = match self.a.unit_cwd.get(i) {
                Some(c) => c.clone(),
                None => CwdState::Known(vec![self.a.start.clone()]),
            };
            for c in cwd.candidates() {
                out.push(lexical_resolve(word, c, self.home(), m));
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
            let relative = {
                let e = words::expand_home(t, self.home(), cwd, m);
                !Path::new(&e).is_absolute()
            };
            if self.a.fixed_cwd && relative {
                continue;
            }
            if unknown && relative {
                return true;
            }
            // `~name` for anyone but the user: can't tell where it points
            if words::expand_home(t, self.home(), cwd, m).starts_with('~') {
                return true;
            }
            let globby = self.globby(t, m);
            for p in self.target_paths(i, t, m) {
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
            }
        }
        false
    }

    fn check(&self, m: &mut ComputeBudget) -> Vec<&'static str> {
        let mut hits = Hits { ids: vec![] };
        let a = self.a;

        // paths, per use
        for u in &a.uses {
            if spent(m, u.word.len()) {
                return hits.ids;
            }
            let unit = a.units.get(u.unit);
            // §11 item 9 hook: an operand P3 reads as a pattern, text, ref or
            // member is not a path (`grep .npmrc README.md`)
            if let Some(name) = unit.and_then(|x| x.eff.first()) {
                let name = base(name, m).into_owned();
                if spent(m, name.len() + u.word.len())
                    || self.facts.hooks.non_path.contains(&(name, u.word.clone()))
                {
                    continue;
                }
            }
            // §3 provenance hook: quoted glob characters are literal
            let globby = self.globby(&u.word, m);
            // `dev`'s gate: a recursive reader or a tree walker that reaches
            // a folder linked from `~/.ssh`, or one holding it
            // (`reaches_linked_ssh_dir`)
            let walks = unit.is_some_and(|x| recursive_reader(&x.eff, m) || tree_walker(&x.eff, m));
            for p in &u.paths {
                if let Some(h) = self.s.hit(p, u.role, m) {
                    hits.push(h, m);
                }
                if self.s.is_ssh_dir(p, m) && self.ssh_dir_hit(u, m) {
                    hits.push("credential-read", m);
                }
                if globby && let Some(h) = self.s.glob_hit(p, u.role, m) {
                    hits.push(h, m);
                }
                if walks {
                    let pl = lower(p, m);
                    let (inside, holds) = self.s.ssh_linked_reach(&pl, m);
                    if inside || holds {
                        hits.push("credential-read", m);
                    }
                }
            }
        }
        // (`dev` also checked the gate's flat list of filesystem
        // resolutions here when it didn't line up with its words. Those are
        // P2's now: §5's targets carry their identities.)
        // raw text
        for t in &a.raw {
            if let Some(h) = self.s.raw_hit(t, m) {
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

        for (i, u) in a.units.iter().enumerate() {
            if m.is_exhausted() {
                return hits.ids;
            }
            let eff = &u.eff;
            let Some(first) = eff.first() else { continue };
            let b = base(first, m);
            if spent(m, strings_bytes(eff).saturating_mul(4)) {
                return hits.ids;
            }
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
            if b == "dd"
                && eff.iter().any(|w| {
                    w.strip_prefix("of=")
                        .is_some_and(|v| self.is_device(i, v, m))
                })
            {
                hits.push("disk-wipe", m);
            }
            if matches!(&*b, "shred" | "wipefs" | "blkdiscard")
                && eff.iter().skip(1).any(|w| self.is_device(i, w, m))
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
            if words::is_known_writer(eff, m)
                && !matches!(&*b, "chmod" | "chown" | "chgrp")
                && eff.iter().skip(1).any(|w| self.is_device(i, w, m))
            {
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
            for r in &u.seg.redirects {
                if r.op != RedirectOp::Read
                    && r.op != RedirectOp::Dup
                    && self.is_device(i, &r.target, m)
                {
                    hits.push("disk-wipe", m);
                }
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
                if let Some(roots) = &u.exec_roots {
                    if spent_alloc(m, strings_bytes(roots).saturating_mul(targets.len().max(1))) {
                        return hits.ids;
                    }
                    targets = targets
                        .into_iter()
                        .flat_map(|t| if t == "{}" { roots.clone() } else { vec![t] })
                        .collect();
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
            if DOWNLOADERS.contains(&&*b) && u.pipe != 0 {
                // in any reading of its wrappers (M1-18, K1)
                if spent(m, a.units.len()) {
                    return hits.ids;
                }
                let downstream = a.units.iter().enumerate().any(|(j, v)| {
                    j > i
                        && v.pipe == u.pipe
                        && v.seg.piped
                        && v.readings().any(|e| reads_stdin_as_code(e, m))
                });
                if downstream {
                    hits.push("pipe-to-shell", m);
                }
            }
            if u.readings().any(|e| is_executor(e, m))
                && u.subs.iter().any(|s| contains_downloader(s, m))
            {
                hits.push("pipe-to-shell", m);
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

    fn is_device(&self, i: usize, word: &str, m: &mut ComputeBudget) -> bool {
        self.target_paths(i, word, m).iter().any(|p| {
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
        for probe in self.s.probes(m) {
            let pp = Path::new(&probe);
            let name = pp.file_name()?.to_string_lossy().to_string();
            let Some(hit) = self.s.hit(pp, Role::Read, m) else {
                continue;
            };
            for rl in &root_lowers {
                let Some(rel) = under(&probe, rl) else {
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
                        || g.is_match(&probe)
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

/// `curl … | sh` as text, for lines the lexer got wrong.
fn raw_pipe_to_shell(t: &str, m: &mut ComputeBudget) -> bool {
    if spent(m, t.len()) || spent_alloc(m, t.len().saturating_mul(3)) {
        return false;
    }
    let l = t.to_lowercase();
    for dl in ["curl", "wget"] {
        let mut rest = l.as_str();
        loop {
            if spent(m, rest.len()) {
                return false;
            }
            let Some(i) = rest.find(dl) else { break };
            // `i` starts the ASCII `dl`, so `i + dl.len()` is a char boundary
            rest = &rest[i + dl.len()..];
            // §8: `dev` splits the rest of the text at every downloader
            // name; charged as it is (see the handoff)
            if spent(m, rest.len()) {
                return false;
            }
            let seg: &str = rest.split([';', '\n', '&']).next().unwrap_or("");
            if let Some((_, after)) = seg.split_once('|') {
                let w = raw_words(after, m);
                let eff: Vec<String> = shell::unwrap(&w, m);
                if reads_stdin_as_code(&eff, m) {
                    return true;
                }
            }
        }
    }
    false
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
    let ctx = Ctx { facts, a, s };
    let hits = ctx.check(m);
    HARD_DENY_DEFAULTS
        .iter()
        .map(|d| d.id)
        .filter(|id| hits.contains(id))
        .collect()
}
