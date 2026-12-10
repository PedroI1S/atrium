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
            Some((_, GitSubModel::TreeReader(_))) => git_grep(&read, at, effects, budget)?,
            Some((_, GitSubModel::Options(_))) => {}
        }
    }

    // 2. `--output=<file>` (or `--output <file>`) anywhere after the
    //    command word writes that file, whatever the subcommand: the word
    //    is a path written to, so P2 resolves its value (and the next word,
    //    when no `=` joins it) for writing. With a base-folder option it is
    //    resolved where git is not, and the unit is already Unread above.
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
                    *r = OperandRole::Path;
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
fn git_grep(
    read: &UnitOptions,
    at: usize,
    effects: &mut ToolEffects,
    budget: &mut ComputeBudget,
) -> Result<(), Exhausted> {
    budget.charge(read.words.len() as u64 + read.seen.len() as u64 + 1)?;
    let mut pattern_given = read.has_any(&["-e"]);
    let mut after_dd = false;
    for (j, (w, _)) in read.words.iter().enumerate().skip(1) {
        let (role, access) = match w {
            // the subcommand; git's own options before it keep their roles
            // (`git -C dir` is Unread, its folder still checked)
            _ if j == at => (OperandRole::Command, AccessMode::Read),
            _ if j < at => continue,
            WordRead::EndOfOptions => {
                after_dd = true;
                (OperandRole::Flag, AccessMode::Read)
            }
            WordRead::Options { .. } | WordRead::Unknown => (OperandRole::Flag, AccessMode::Read),
            WordRead::Value(_) => (OperandRole::FlagValue(ValueRole::Text), AccessMode::Read),
            WordRead::Operand if !pattern_given && !after_dd => {
                pattern_given = true;
                (OperandRole::Pattern, AccessMode::Read)
            }
            WordRead::Operand => (OperandRole::Path, AccessMode::Read),
            WordRead::Command | WordRead::Unmodeled => continue,
        };
        if let (Some(r), Some(a)) = (effects.roles.get_mut(j), effects.operand_access.get_mut(j)) {
            *r = role;
            *a = access;
        }
    }
    effects.reads_recursively = true;
    effects.links = LinkPolicy {
        at_root: true,
        below_root: false,
    };
    Ok(())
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
