//! D-230's option lists applied in P3, tree readers and base-folder options
//! (M1-59; M1 gate round 2, Neon findings 1 and 3; M1-59 round 2; contract
//! §5 "Recursive reads", §6).
//!
//! - [`apply_modeled`]: a tool with a closed option list
//!   (`policy::tools::MODELED_OPTIONS`) given an unlisted option, an
//!   ambiguous abbreviation or a value on an option that takes none is
//!   `Unread(UnknownFlag)`; a base-folder option (`tar -C`, `patch -d`) is
//!   `Unread(UnsupportedBaseDirChange)`; a modeled option whose effect is
//!   not followed (`zip -R`) is `Unread(UnsupportedFlagEffect)`. A word that
//!   is the value of a writing option is checked for writing too. The tree
//!   readers (`policy::tools::TREE_READERS`: `tar`, `zip -r`, `cp -r`,
//!   `rsync`, `diff`) read their path operands as trees, following links
//!   below them when the row says so.
//! - [`apply_git`]: the same for `git`'s global options and its `diff` and
//!   `push` subcommands; `--output`'s file is a path written to; `git diff`
//!   that may compare paths outside a repository (`--no-index`, or two or
//!   more operands) reads its operands as trees.
//!
//! P3 keeps every operand's role (D-156): the reading only adds reasons,
//! access and tree reading. One reason is enough: a unit already Unread
//! asks the same way, so a second reason is not added.

use crate::policy::model::ValueRole;
use crate::policy::model::{
    AccessMode, CommandUnit, ComputeBudget, Exhausted, LinkPolicy, OperandRole, ToolEffects,
    UnreadReason,
};
use crate::policy::tools::{
    self, DerivedByOptions, FindArg, GIT_NO_INDEX_FLAG, GIT_OUTPUT_FLAG, GitSubModel, OptValue,
    TreeLinkFollow, TreeReadTrigger,
};

use super::options::{self, UnitOptions, WordRead};
use super::{charge_str_clone, charge_str_join2, vec_push_budgeted, word_as_str_budgeted};

/// `bytes` as text for a reason, charged first: a lossy decode may grow
/// each invalid byte to three (M1-59 round 2, finding 10).
fn lossy_charged(bytes: &[u8], budget: &mut ComputeBudget) -> Result<String, Exhausted> {
    let n = bytes.len().saturating_mul(3).max(1);
    budget.charge(n as u64)?;
    budget.charge_alloc(n)?;
    Ok(String::from_utf8_lossy(bytes).into_owned())
}

/// Adds D-230's reason for `read` to `effects` (when it has none yet).
fn push_reason(
    unit: &CommandUnit,
    tool: &str,
    read: &UnitOptions,
    effects: &mut ToolEffects,
    budget: &mut ComputeBudget,
) -> Result<(), Exhausted> {
    if !effects.unread.is_empty() {
        return Ok(());
    }
    let (at, kind) = if let Some(i) = read.base_dir {
        (i, 0)
    } else if let Some(i) = read.unknown {
        (i, 1)
    } else if let Some(i) = read.unsupported {
        (i, 2)
    } else {
        return Ok(());
    };
    let tool = charge_str_clone(tool, budget)?;
    let flag = lossy_charged(unit.argv[at].literal_bytes(), budget)?;
    let reason = match kind {
        0 => UnreadReason::UnsupportedBaseDirChange { tool, flag },
        1 => UnreadReason::UnknownFlag { tool, flag },
        _ => UnreadReason::UnsupportedFlagEffect { tool, flag },
    };
    vec_push_budgeted(&mut effects.unread, reason, budget)
}

/// A word that is the value of a writing option (`sort -o out`, `cp -t
/// dir`, `tar -f out.tar`) is checked for writing too.
fn widen_value_access(
    read: &UnitOptions,
    effects: &mut ToolEffects,
    budget: &mut ComputeBudget,
) -> Result<(), Exhausted> {
    budget.charge(read.words.len() as u64 + 1)?;
    for (i, (w, _)) in read.words.iter().enumerate() {
        if let WordRead::Value(v) = w
            && matches!(
                options::value_access(*v),
                Some(AccessMode::Write | AccessMode::ReadWrite)
            )
        {
            effects.writes = true;
            if let Some(a) = effects.operand_access.get_mut(i)
                && *a == AccessMode::Read
            {
                *a = AccessMode::ReadWrite;
            }
        }
    }
    Ok(())
}

/// Applies D-230's option list and `TREE_READERS` to `unit`, whose command
/// word folds to `folded` (`git` excepted: [`apply_git`]). A tool with
/// neither is left as it is.
pub(super) fn apply_modeled(
    unit: &CommandUnit,
    folded: &str,
    effects: &mut ToolEffects,
    budget: &mut ComputeBudget,
) -> Result<(), Exhausted> {
    // the list first: a tool without one costs no allocation (round 3)
    budget.charge(tools::MODELED_OPTIONS.len() as u64 * 4 + 1)?;
    let Some(spec) = tools::lookup_modeled_options(folded) else {
        return Ok(());
    };
    let argv = &unit.argv[..];
    // with no word that starts with `-` (and no key bundle) every word is an
    // operand and no option is seen: nothing below depends on the words
    // then, so they are not read (§8: no allocation for `cat x`, listed by
    // D-233)
    budget.charge(argv.len() as u64 + 1)?;
    let read = if spec.key_bundle
        || argv
            .iter()
            .skip(1)
            .any(|w| w.literal_bytes().starts_with(b"-"))
    {
        options::read_unit(argv, options::Lists::Tool(spec), budget)?
    } else {
        UnitOptions::default()
    };
    push_reason(unit, folded, &read, effects, budget)?;
    widen_value_access(&read, effects, budget)?;
    // D-233: files named by data (`patch`, `wget` without `-O`; M1 gate
    // round 3, Neon finding 1), and `curl -o` with a `#` template, whose
    // name comes from the URL's glob (`-o 'f_#1'`) unless `-g` is given
    budget.charge(read.seen.len() as u64 * 4 + 1)?;
    let derived = match spec.derived {
        DerivedByOptions::Never => false,
        DerivedByOptions::Always => true,
        DerivedByOptions::UnlessAny(f) => !read.has_any(f),
    } || (folded.eq_ignore_ascii_case("curl")
        && !read.has_any(&["-g", "--globoff"])
        && curl_output_template(argv, &read, budget)?);
    if derived && effects.unread.is_empty() {
        let tool = charge_str_clone(folded, budget)?;
        vec_push_budgeted(
            &mut effects.unread,
            UnreadReason::DerivedDestinations { tool },
            budget,
        )?;
    }
    // M1-62 round 2, finding 3: a `file:` URL reads a local file the model
    // doesn't resolve (the scheme is taken in any case, and a glob in the
    // scheme can spell it: `{file,x}://…`, `fil[e-e]:…`)
    if folded.eq_ignore_ascii_case("curl")
        && effects.unread.is_empty()
        && let Some(url) = curl_local_url(argv, &read, !read.has_any(&["-g", "--globoff"]), budget)?
    {
        let flag = lossy_charged(url, budget)?;
        vec_push_budgeted(
            &mut effects.unread,
            UnreadReason::UnsupportedFlagEffect {
                tool: "curl".into(),
                flag,
            },
            budget,
        )?;
    }
    budget.charge(tools::TREE_READERS.len() as u64 + 1)?;
    let Some(row) = tools::lookup_tree_reader(folded) else {
        return Ok(());
    };
    // an option that can't be read may be any of them: the most checks
    let doubt = read.unknown.is_some();
    budget.charge(read.seen.len() as u64 * 8 + 1)?;
    let reads = match row.reads {
        TreeReadTrigger::Always => true,
        TreeReadTrigger::Flags(f) => doubt || read.has_any(f),
    };
    let below = match row.follows {
        TreeLinkFollow::UnlessProven(f) => doubt || !read.has_any(f),
        TreeLinkFollow::WithFlags(f) => doubt || read.has_any(f),
    };
    if reads {
        effects.reads_recursively = true;
        effects.links = LinkPolicy {
            at_root: true,
            below_root: below,
        };
    }
    Ok(())
}

/// A `curl` URL operand that may read a local file: one that holds `file:`
/// (any case), or, with URL globbing on, a `{` or `[` before its `://` (or
/// with no `://`), which can spell the scheme. A word not yet read (no
/// option word: `read.words` is empty) is an operand.
fn curl_local_url<'u>(
    argv: &'u [crate::policy::model::Word],
    read: &UnitOptions,
    globbing: bool,
    budget: &mut ComputeBudget,
) -> Result<Option<&'u [u8]>, Exhausted> {
    for (i, w) in argv.iter().enumerate().skip(1) {
        if read
            .words
            .get(i)
            .is_some_and(|(r, _)| *r != WordRead::Operand)
        {
            continue;
        }
        let b = w.literal_bytes();
        budget.charge(b.len() as u64 * 2 + 1)?;
        let file = b.windows(5).any(|s| s.eq_ignore_ascii_case(b"file:"));
        let scheme_end = b.windows(3).position(|s| s == b"://").unwrap_or(b.len());
        let glob_scheme = globbing && b[..scheme_end].iter().any(|&c| c == b'{' || c == b'[');
        if file || glob_scheme {
            return Ok(Some(b));
        }
    }
    Ok(None)
}

/// Whether a value `curl` writes to (`-o f`, `-of`, `--output=f`) holds a
/// `#`: curl's template for a name taken from the URL's glob. Each word is
/// scanned once, charged first.
fn curl_output_template(
    argv: &[crate::policy::model::Word],
    read: &UnitOptions,
    budget: &mut ComputeBudget,
) -> Result<bool, Exhausted> {
    for (i, (w, _)) in read.words.iter().enumerate() {
        let word = argv[i].literal_bytes();
        let value = match w {
            WordRead::Value(OptValue::Write) => word,
            WordRead::Options {
                attached: Some((at, OptValue::Write)),
            } => &word[(*at).min(word.len())..],
            _ => continue,
        };
        budget.charge(value.len() as u64 + 1)?;
        if value.contains(&b'#') {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Whether `tok` is `git`'s `--output` (`--output=f`, or a prefix of at
/// least `--out`, which `git` refuses as ambiguous or reads as `--output`).
fn is_git_output(tok: &str) -> bool {
    let full = &GIT_OUTPUT_FLAG[2..];
    tok.strip_prefix("--").is_some_and(|r| {
        let n = r.split('=').next().unwrap_or(r);
        n == full || (n.len() >= 3 && full.starts_with(n))
    })
}

/// Whether `tok` is `--no-index` (or a prefix of at least `--no-i`).
fn is_git_no_index(tok: &str) -> bool {
    let full = &GIT_NO_INDEX_FLAG[2..];
    tok.strip_prefix("--").is_some_and(|r| {
        let n = r.split('=').next().unwrap_or(r);
        n.len() >= 4 && full.starts_with(n)
    })
}

/// Applies D-230's `git` lists and the git forms of findings 1 and 3 to
/// `unit` (`argv[0]` folds to `git`).
pub(super) fn apply_git(
    unit: &CommandUnit,
    effects: &mut ToolEffects,
    budget: &mut ComputeBudget,
) -> Result<(), Exhausted> {
    let argv = &unit.argv;
    // read in place (no copy of the word list)
    let read = options::read_unit(&argv[..], options::Lists::Git, budget)?;
    // 1. A base-folder option, an unlisted global option, or an option not
    //    on its subcommand's list.
    push_reason(unit, "git", &read, effects, budget)?;
    widen_value_access(&read, effects, budget)?;

    // 1b. D-233: a subcommand without a row is outside the model; one that
    //     writes files named by data is `DerivedDestinations` (M1 gate round
    //     3, Neon finding 1); `git grep` reads trees (finding 3).
    if let Some(at) = read.git_sub {
        match read.git_row.map(|r| (r.name, r.model)) {
            None => {
                if effects.unread.is_empty() {
                    let sub = lossy_charged(argv[at].literal_bytes(), budget)?;
                    let tool = charge_str_join2("git", " ", &sub, budget)?;
                    vec_push_budgeted(
                        &mut effects.unread,
                        UnreadReason::OutsideToolModel { tool },
                        budget,
                    )?;
                }
            }
            Some((name, GitSubModel::Derived)) => {
                if effects.unread.is_empty() {
                    let tool = charge_str_join2("git", " ", name, budget)?;
                    vec_push_budgeted(
                        &mut effects.unread,
                        UnreadReason::DerivedDestinations { tool },
                        budget,
                    )?;
                }
            }
            Some((_, GitSubModel::TreeReader(_))) => git_grep(unit, &read, at, effects, budget)?,
            Some((name @ ("log" | "show" | "branch"), GitSubModel::Options(_))) => {
                if effects.unread.is_empty()
                    && let Some(v) = git_format_runs_command(unit, at, name, budget)?
                {
                    let flag = lossy_charged(v, budget)?;
                    let tool = charge_str_join2("git", " ", name, budget)?;
                    vec_push_budgeted(
                        &mut effects.unread,
                        UnreadReason::UnsupportedFlagEffect { tool, flag },
                        budget,
                    )?;
                }
            }
            Some(("archive", GitSubModel::Options(_))) => {
                if effects.unread.is_empty()
                    && let Some(name) = archive_configured_output(unit, &read, budget)?
                {
                    let flag = lossy_charged(name, budget)?;
                    vec_push_budgeted(
                        &mut effects.unread,
                        UnreadReason::UnsupportedFlagEffect {
                            tool: "git archive".into(),
                            flag,
                        },
                        budget,
                    )?;
                }
            }
            Some((_, GitSubModel::Options(_))) => {}
        }
    }

    // 1c. `git --zz x grep …`: the word taken for the subcommand may be the
    //     unknown option's value, so it is `git grep` in some reading too
    //     (issue 122). What the first reading says stays: a word keeps its
    //     access, and becomes a path as after any unknown option.
    if let Some(at) = options::git_grep_in_doubt(&argv[..], &read, budget)? {
        budget.charge(argv.len() as u64 + 1)?;
        let from = read.unknown.map_or(at, |u| u + 1);
        for (j, role) in effects.roles.iter_mut().enumerate().skip(from) {
            *role = if j == at {
                OperandRole::Command
            } else {
                OperandRole::Path
            };
        }
        reads_as_git_grep(true, effects);
    }

    // 2. `--output=<file>` (or `--output <file>`) anywhere after the
    //    command word writes that file, whatever the subcommand: the word
    //    is a path written to, so P2 resolves its value (and the next word,
    //    when no `=` joins it) for writing. With a base-folder option it is
    //    resolved where git is not, and the unit is already Unread above.
    //    A word read otherwise (a pattern, an option's value, `--` and the
    //    words after it) becomes a flag's path value, never a tree: the
    //    tree read stays the one the subcommand named, or the cwd (M2S1-06
    //    round 5, finding 1). A path keeps its role; the subcommand word
    //    keeps its own.
    for (i, w) in argv.iter().enumerate().skip(1) {
        if let Some(tok) = word_as_str_budgeted(w, budget)?
            && is_git_output(tok)
        {
            effects.writes = true;
            effects.home_readonly_eligible = false;
            let next = (!tok.contains('=')).then_some(i + 1);
            for k in std::iter::once(i).chain(next) {
                if let (Some(r), Some(a)) =
                    (effects.roles.get_mut(k), effects.operand_access.get_mut(k))
                {
                    match *r {
                        OperandRole::Command => continue,
                        OperandRole::Path => {}
                        _ => *r = OperandRole::FlagValue(ValueRole::Path),
                    }
                    *a = AccessMode::Write;
                }
            }
        }
    }

    // 3. `git diff` that may compare paths outside a repository reads its
    //    operands as trees, its roots through their links: `--no-index`, or
    //    two or more words that aren't options (finding 1; round 2,
    //    finding 1: an option's value or a third pathspec counts too).
    let Some(at) = read.git_sub else {
        return Ok(());
    };
    if !word_as_str_budgeted(&argv[at], budget)?.is_some_and(|s| s.eq_ignore_ascii_case("diff")) {
        return Ok(());
    }
    let mut no_index = false;
    let mut operands = 0usize;
    let mut after_dd = false;
    for w in argv.iter().skip(at + 1) {
        let Some(tok) = word_as_str_budgeted(w, budget)? else {
            operands += 1;
            continue;
        };
        if after_dd || !tok.starts_with('-') || tok == "-" {
            operands += 1;
        } else if tok == "--" {
            after_dd = true;
        } else if is_git_no_index(tok) {
            no_index = true;
        }
    }
    if no_index || operands >= 2 {
        effects.reads_recursively = true;
        effects.links = LinkPolicy {
            at_root: true,
            below_root: false,
        };
    }
    Ok(())
}

/// `git grep` (M1 gate round 3, Neon finding 3): its path operands, or the
/// cwd when it has none, are read as trees, each root through its links
/// (`--no-index` walks the folder as `git diff --no-index` does; in a
/// repository it reads the tracked or `--untracked` files under them).
/// Its options and their values are not roots, nor is its pattern (the
/// first operand before `--`, when no `-e` gives one), so `git grep -n
/// PRIVATE` reads the cwd.
/// The built-in `--pretty`/`--format` names of `git log`/`show` (git
/// ignores an alias named as one of them).
const GIT_PRETTY_BUILTINS: &[&str] = &[
    "oneline",
    "short",
    "medium",
    "full",
    "fuller",
    "reference",
    "email",
    "mboxrd",
    "raw",
];

/// M1-62 round 2 (finding 5's re-audit, "selects a configured command"):
/// a format that runs `gpg.program`. For `git log`/`show`, a
/// `--pretty=`/`--format=` value (the revision options are matched whole)
/// that is a format string with a `%G` placeholder (signature checks; any
/// `+`, `-` or space between `%` and `G` too: `%+GS`), or
/// a name other than a built-in one (`pretty.<alias>` from the config,
/// which may hold `%G`; git also takes a prefix of a name). For `git
/// branch`, a `--format`/`--sort` value (abbreviations too) naming the
/// `signature` atom. The value, if any.
fn git_format_runs_command<'u>(
    unit: &'u CommandUnit,
    at: usize,
    sub: &str,
    budget: &mut ComputeBudget,
) -> Result<Option<&'u [u8]>, Exhausted> {
    let argv = &unit.argv;
    let mut i = at + 1;
    while i < argv.len() {
        let w = argv[i].literal_bytes();
        budget.charge(w.len() as u64 + 1)?;
        if w == b"--" {
            break;
        }
        let Some(rest) = w.strip_prefix(b"--") else {
            i += 1;
            continue;
        };
        let (name, eq) = match rest.iter().position(|&b| b == b'=') {
            Some(p) => (&rest[..p], Some(&rest[p + 1..])),
            None => (rest, None),
        };
        if sub == "branch" {
            let picks =
                !name.is_empty() && (b"format".starts_with(name) || b"sort".starts_with(name));
            if picks {
                let value = match eq {
                    Some(v) => Some(v),
                    None => {
                        i += 1;
                        argv.get(i).map(|v| v.literal_bytes())
                    }
                };
                if let Some(v) = value {
                    budget.charge(v.len() as u64 + 1)?;
                    if v.windows(b"signature".len())
                        .any(|s| s.eq_ignore_ascii_case(b"signature"))
                    {
                        return Ok(Some(v));
                    }
                }
            }
        } else if (name == b"pretty" || name == b"format")
            && let Some(v) = eq
        {
            budget.charge(v.len() as u64 * 2 + 1)?;
            let format_string =
                v.starts_with(b"format:") || v.starts_with(b"tformat:") || v.contains(&b'%');
            let runs = if format_string {
                // M1-62 round 3: pretty.c's `format_commit_item` takes one
                // `+`, `-` or space between `%` and the placeholder
                // (`%+GS`); read lexically, any run of them
                v.iter().enumerate().any(|(k, &c)| {
                    c == b'%'
                        && v[k + 1..]
                            .iter()
                            .find(|&&b| !matches!(b, b'+' | b'-' | b' '))
                            == Some(&b'G')
                })
            } else {
                !GIT_PRETTY_BUILTINS
                    .iter()
                    .any(|b| v.eq_ignore_ascii_case(b.as_bytes()))
            };
            if runs {
                return Ok(Some(v));
            }
        }
        i += 1;
    }
    Ok(None)
}

/// `git archive -o <name>` without `--format` (which is off the list:
/// M1-62 round 2, finding 5) takes its format from the name's extension,
/// and a format other than the built-in `tar` may be `tar.<format>.command`,
/// a shell command from the config (`tgz` and `tar.gz` included: their
/// command can be set). git tries `tar` first, then the configured filters,
/// then `zip`, so a filter named `zip` (or `x.zip`) wins over `zip`: only
/// `.tar` is safe. The output value whose name has a `.` and doesn't end in
/// `.tar` (git matches it exactly), if any.
fn archive_configured_output<'u>(
    unit: &'u CommandUnit,
    read: &UnitOptions,
    budget: &mut ComputeBudget,
) -> Result<Option<&'u [u8]>, Exhausted> {
    for (i, (w, _)) in read.words.iter().enumerate() {
        let Some(word) = unit.argv.get(i) else {
            continue;
        };
        let word = word.literal_bytes();
        let value = match w {
            WordRead::Value(OptValue::Write) => word,
            WordRead::Options {
                attached: Some((at, OptValue::Write)),
            } => &word[(*at).min(word.len())..],
            _ => continue,
        };
        budget.charge(value.len() as u64 + 1)?;
        let name = value.rsplit(|&b| b == b'/').next().unwrap_or(value);
        if name.contains(&b'.') && !name.ends_with(b".tar") {
            return Ok(Some(value));
        }
    }
    Ok(None)
}

fn git_grep(
    unit: &CommandUnit,
    read: &UnitOptions,
    at: usize,
    effects: &mut ToolEffects,
    budget: &mut ComputeBudget,
) -> Result<(), Exhausted> {
    budget.charge(read.words.len() as u64 + read.seen.len() as u64 + 1)?;
    // As `builtin/grep.c` reads them (M1-62 round 2, finding 1): with no
    // `-e`, a `--` before any operand is skipped and the first operand is
    // the pattern, even after it (`git grep --no-index -- PAT` searches the
    // cwd). After the pattern, the first `--` separates revisions from
    // paths; every other word is a path (or a revision, read as a path).
    let mut pattern_given = read.has_any(&["-e"]);
    let mut paths_started = false;
    for (j, (w, _)) in read.words.iter().enumerate().skip(1) {
        let is_dd = unit.argv.get(j).is_some_and(|a| a.literal_bytes() == b"--");
        let (role, access) = match w {
            _ if j == at => (OperandRole::Command, AccessMode::Read),
            // After an option git's table doesn't know, any word may be its
            // value, a file it reads (`-f -m sub/klink`: `-m` is `-f`'s file
            // and `sub/klink` a path), so each is a path and a tree (M2S1-06
            // round 7, finding 1).
            _ if read.unknown.is_some_and(|u| j > u) => (OperandRole::Path, AccessMode::Read),
            // git's own options before the subcommand name no tree to read,
            // so the cwd stays the implicit one (`git -P grep --no-index PAT`;
            // M2S1-06 rounds 3 and 4, finding 2 and finding 1). Only the
            // folder of a separate `-C dir` is where git reads (a base-dir
            // change, Unread, the folder still checked). `--git-dir`,
            // `--work-tree` and `--super-prefix` values are checked as paths;
            // `grep --no-index` still reads the cwd. An attached value
            // (`-Cdir`, `--git-dir=d`) can't be read apart from its flag
            // (Unread), and the cwd is checked.
            // An option git's table doesn't know may take a path
            // (`--exec-path=dir`): it is checked as one, never as a tree.
            WordRead::Unknown if j < at => {
                (OperandRole::FlagValue(ValueRole::Path), AccessMode::Read)
            }
            WordRead::Options { .. } if j < at => (OperandRole::Flag, AccessMode::Read),
            WordRead::Value(OptValue::Text) if j < at => {
                (OperandRole::FlagValue(ValueRole::Text), AccessMode::Read)
            }
            WordRead::Value(OptValue::BaseDir)
                if j < at
                    && unit.argv.get(j - 1).is_some_and(|f| {
                        let f = f.literal_bytes();
                        f.starts_with(b"-") && !f.starts_with(b"--") && f.ends_with(b"C")
                    }) =>
            {
                (OperandRole::Path, AccessMode::Read)
            }
            WordRead::Value(_) if j < at => {
                (OperandRole::FlagValue(ValueRole::Path), AccessMode::Read)
            }
            _ if j < at => continue,
            WordRead::EndOfOptions => {
                // skipped before the pattern; the separator after it
                if pattern_given {
                    paths_started = true;
                }
                (OperandRole::Flag, AccessMode::Read)
            }
            // `grep`'s options that its table leaves out (`-f`, `--file=`)
            // may name a file read: checked as a path, never a tree. After
            // one, an operand may be that option's value, so none is taken
            // for the pattern (M2S1-06 round 6, finding 1).
            WordRead::Unknown => (OperandRole::FlagValue(ValueRole::Path), AccessMode::Read),
            WordRead::Options { .. } => (OperandRole::Flag, AccessMode::Read),
            WordRead::Value(_) => (OperandRole::FlagValue(ValueRole::Text), AccessMode::Read),
            WordRead::Operand if !pattern_given && read.unknown.is_none() => {
                pattern_given = true;
                (OperandRole::Pattern, AccessMode::Read)
            }
            WordRead::Operand if is_dd && !paths_started => {
                paths_started = true;
                (OperandRole::Flag, AccessMode::Read)
            }
            WordRead::Operand => (OperandRole::Path, AccessMode::Read),
            WordRead::Command | WordRead::Unmodeled => continue,
        };
        if let (Some(r), Some(a)) = (effects.roles.get_mut(j), effects.operand_access.get_mut(j)) {
            *r = role;
            *a = access;
        }
    }
    reads_as_git_grep(read.unknown.is_some(), effects);
    Ok(())
}

/// What `git grep` reads: trees, and the cwd when it names none.
fn reads_as_git_grep(in_doubt: bool, effects: &mut ToolEffects) {
    effects.reads_recursively = true;
    // With a word git's table doesn't know, an operand taken for a tree may
    // be that option's value: `grep --no-index` still reads the cwd.
    effects.cwd_read_too = in_doubt;
    effects.searches_cwd = true;
    effects.search_words = true;
    effects.links = LinkPolicy {
        at_root: true,
        below_root: false,
    };
}

/// Whether `git`'s table lacks an option of `unit`, so that [`git_grep`]
/// read the words after it as paths (issue 122).
pub(super) fn git_option_unknown(
    unit: &CommandUnit,
    budget: &mut ComputeBudget,
) -> Result<bool, Exhausted> {
    let read = options::read_unit(&unit.argv[..], options::Lists::Git, budget)?;
    Ok(read.unknown.is_some())
}

/// D-233: `find`'s closed list of leading options and primaries
/// (`tools::FIND_PRIMARIES`). A word that starts with `-` (or is `!`, `(`,
/// `)`, `,`) and is not on it is `Unread(UnknownFlag)`; `-H`, `-L` and
/// `-follow` follow links: `Unread(UnsupportedFlagEffect)`. A primary's
/// values are not read as primaries (`-name -x`). The code-runner
/// triggers (`-exec`, `-ok`, …) are read before this (`FIND_TRIGGERS`).
/// Every word keeps its role (D-156).
pub(super) fn apply_find(
    unit: &CommandUnit,
    effects: &mut ToolEffects,
    budget: &mut ComputeBudget,
) -> Result<(), Exhausted> {
    let mut pending = 0usize;
    let mut found: Option<(usize, bool)> = None;
    for (i, w) in unit.argv.iter().enumerate().skip(1) {
        let b = w.literal_bytes();
        budget
            .charge((b.len() as u64 + 1).saturating_mul(tools::FIND_PRIMARIES.len() as u64 + 1))?;
        if pending > 0 {
            pending -= 1;
            continue;
        }
        let expression =
            (b.starts_with(b"-") && b.len() > 1) || matches!(b, b"!" | b"(" | b")" | b",");
        if !expression {
            continue;
        }
        match tools::FIND_PRIMARIES
            .iter()
            .find(|(n, _)| n.as_bytes() == b)
        {
            Some((_, FindArg::None)) => {}
            Some((_, FindArg::Text | FindArg::Read)) => pending = 1,
            None => {
                let follows = matches!(b, b"-H" | b"-L" | b"-follow");
                found.get_or_insert((i, follows));
            }
        }
    }
    let Some((i, follows)) = found else {
        return Ok(());
    };
    if !effects.unread.is_empty() {
        return Ok(());
    }
    let tool = charge_str_clone("find", budget)?;
    let flag = lossy_charged(unit.argv[i].literal_bytes(), budget)?;
    let reason = if follows {
        UnreadReason::UnsupportedFlagEffect { tool, flag }
    } else {
        UnreadReason::UnknownFlag { tool, flag }
    };
    vec_push_budgeted(&mut effects.unread, reason, budget)
}
