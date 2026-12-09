//! Tree readers and base-folder options (M1-59; M1 gate round 2, Neon
//! findings 1 and 3; contract §5 "Recursive reads", §6).
//!
//! - [`apply_tree_reader`]: `policy::tools::TREE_READERS` (`tar`, `bsdtar`,
//!   `gtar`, `zip -r`, `cp -r/-R/-a`, `rsync`, `diff -r`) make the unit's
//!   path operands recursive roots, following links below them when the
//!   row says so; `tar -C`/`--directory` (also in an old-style key bundle)
//!   makes the unit `Unread(UnsupportedBaseDirChange)`.
//! - [`apply_git`]: `git -C`/`--git-dir`/`--work-tree`/`--super-prefix`
//!   before the subcommand are `Unread(UnsupportedBaseDirChange)`,
//!   `--output`'s file is a path written to, and `git diff` that may
//!   compare paths outside a repository (`--no-index`, or exactly two
//!   operands, which real `git` reads as `--no-index` outside a repository
//!   or when a path is outside the work tree) reads its operands as trees.
//!
//! Like the rest of P3, no word is consumed as an option's value for the
//! operand roles (D-156); every scan is linear and charged first (§8).

use crate::policy::model::{
    AccessMode, CommandUnit, ComputeBudget, Exhausted, LinkPolicy, OperandRole, ToolEffects,
    UnreadReason, Word,
};
use crate::policy::tools::{
    self, GIT_BASE_DIR_FLAGS, GIT_GLOBAL_VALUE_FLAGS, GIT_NO_INDEX_FLAG, GIT_OUTPUT_FLAG,
    TreeLinkFollow, TreeReadTrigger,
};

use super::{
    charge_str_clone, matches_derived_writer_flag, matches_flag_trigger_raw, vec_push_budgeted,
    word_as_str_budgeted,
};

/// Whether dashed token `tok` (UTF-8, or raw bytes when it isn't) matches
/// any of `flags` as `matches_derived_writer_flag` reads it: a short letter
/// in a cluster, a long name exactly, with `=value`, or as a unique prefix.
fn dashed_matches(
    word: &Word,
    tok: Option<&str>,
    flags: &[&str],
    budget: &mut ComputeBudget,
) -> Result<bool, Exhausted> {
    if flags.is_empty() {
        return Ok(false);
    }
    match tok {
        Some(t) => matches_derived_writer_flag(t, flags, budget),
        None => {
            let raw = word.literal_bytes();
            budget.charge((flags.len() as u64).saturating_mul(raw.len().max(1) as u64))?;
            Ok(flags.iter().any(|&f| matches_flag_trigger_raw(raw, f)))
        }
    }
}

/// Whether short flag letter `ch` is one of `flags` (`-x` spellings).
fn short_letter_in(flags: &[&str], ch: char) -> bool {
    flags
        .iter()
        .any(|&f| f.len() == 2 && !f.starts_with("--") && f.chars().nth(1) == Some(ch))
}

/// Applies `TREE_READERS` to `unit`, whose command word folds to `folded`
/// (§5, §6). A tool not in the list is left as it is.
pub(super) fn apply_tree_reader(
    unit: &CommandUnit,
    folded: &str,
    effects: &mut ToolEffects,
    budget: &mut ComputeBudget,
) -> Result<(), Exhausted> {
    budget.charge(tools::TREE_READERS.len() as u64 + 1)?;
    let Some(row) = tools::lookup_tree_reader(folded) else {
        return Ok(());
    };
    let (mut reads, read_flags): (bool, &[&str]) = match row.reads {
        TreeReadTrigger::Always => (true, &[]),
        TreeReadTrigger::Flags(f) => (false, f),
    };
    let (follow_flags, follow_by_default) = match row.follows {
        TreeLinkFollow::WithFlags(f) => (f, false),
        TreeLinkFollow::UnlessFlags(f) => (f, true),
    };
    let mut follow_flag = false;
    let mut base_dir: Option<&Word> = None;

    // An old-style key bundle (`tar chf a.tar dir`, `tar cfC - sub x`): its
    // letters are short flags.
    if row.key_bundle
        && let Some(first) = unit.argv.get(1)
        && let Some(tok) = word_as_str_budgeted(first, budget)?
        && !tok.is_empty()
        && !tok.starts_with('-')
    {
        budget.charge((tok.len() as u64).saturating_mul(
            (read_flags.len() + follow_flags.len() + row.base_dir_flags.len()) as u64 + 1,
        ))?;
        for ch in tok.chars() {
            reads |= short_letter_in(read_flags, ch);
            follow_flag |= short_letter_in(follow_flags, ch);
            if short_letter_in(row.base_dir_flags, ch) {
                base_dir = Some(first);
            }
        }
    }

    for w in unit.argv.iter().skip(1) {
        let tok = word_as_str_budgeted(w, budget)?;
        let bytes = w.literal_bytes();
        if !bytes.starts_with(b"-") || bytes == b"-" || bytes == b"--" {
            continue;
        }
        reads |= dashed_matches(w, tok, read_flags, budget)?;
        follow_flag |= dashed_matches(w, tok, follow_flags, budget)?;
        if base_dir.is_none() && dashed_matches(w, tok, row.base_dir_flags, budget)? {
            base_dir = Some(w);
        }
    }

    // (one reason is enough: a unit already Unread asks the same way)
    if let Some(w) = base_dir.filter(|_| effects.unread.is_empty()) {
        let tool = charge_str_clone(row.name, budget)?;
        budget.charge_alloc(w.len())?;
        let flag = String::from_utf8_lossy(w.literal_bytes()).into_owned();
        vec_push_budgeted(
            &mut effects.unread,
            UnreadReason::UnsupportedBaseDirChange { tool, flag },
            budget,
        )?;
    }
    if reads {
        effects.reads_recursively = true;
        effects.links = LinkPolicy {
            at_root: true,
            below_root: follow_flag != follow_by_default,
        };
    }
    Ok(())
}

/// The long option name of dashed token `tok` (`--name` or `--name=value`),
/// without the dashes.
fn long_name(tok: &str) -> Option<&str> {
    let rest = tok.strip_prefix("--")?;
    Some(rest.split('=').next().unwrap_or(rest))
}

/// Whether `tok` is `git`'s `--output` (`--output=f`, or a prefix of at
/// least `--out`, which `git` refuses as ambiguous or reads as `--output`).
fn is_git_output(tok: &str) -> bool {
    let full = &GIT_OUTPUT_FLAG[2..];
    long_name(tok).is_some_and(|n| n == full || (n.len() >= 3 && full.starts_with(n)))
}

/// Whether `tok` is `--no-index` (or a prefix of at least `--no-i`).
fn is_git_no_index(tok: &str) -> bool {
    let full = &GIT_NO_INDEX_FLAG[2..];
    long_name(tok).is_some_and(|n| n.len() >= 4 && full.starts_with(n))
}

/// Whether global option `tok` moves git's base folder or repository
/// (`-C`, `-Cdir`, `--git-dir[=…]`, `--work-tree[=…]`, `--super-prefix[=…]`).
fn is_git_base_dir(tok: &str) -> bool {
    // a `C` anywhere in a short cluster (`-C`, `-Csub`, `-pC`)
    if let Some(cluster) = tok.strip_prefix('-')
        && !cluster.starts_with('-')
        && cluster.contains('C')
    {
        return true;
    }
    long_name(tok).is_some_and(|n| {
        GIT_BASE_DIR_FLAGS
            .iter()
            .filter_map(|f| f.strip_prefix("--"))
            .any(|f| f == n)
    })
}

/// Applies the git forms of findings 1 and 3 to `unit` (`argv[0]` folds to
/// `git`). `sub_at` is the index of the subcommand word when `argv[1]` is
/// the subcommand (no leading global options); `None` when leading options
/// come first, and then the leading options are read here to find it.
pub(super) fn apply_git(
    unit: &CommandUnit,
    sub_at: Option<usize>,
    effects: &mut ToolEffects,
    budget: &mut ComputeBudget,
) -> Result<(), Exhausted> {
    let argv = &unit.argv;
    // 1. The leading global options: a base-folder change, and where the
    //    subcommand is (each word read once).
    let mut base_dir: Option<String> = None;
    let sub_at = match sub_at {
        Some(i) => Some(i),
        None => {
            let mut i = 1usize;
            let mut found = None;
            while i < argv.len() {
                let Some(tok) = word_as_str_budgeted(&argv[i], budget)? else {
                    // a non-UTF-8 word: the leading options can't be read
                    // further; a dashed one may still move the folder
                    if argv[i].literal_bytes().starts_with(b"-C") {
                        base_dir.get_or_insert_with(|| "-C".into());
                    }
                    break;
                };
                if !tok.starts_with('-') || tok == "-" {
                    found = Some(i);
                    break;
                }
                budget.charge(tok.len() as u64 + GIT_GLOBAL_VALUE_FLAGS.len() as u64)?;
                if base_dir.is_none() && is_git_base_dir(tok) {
                    base_dir = Some(charge_str_clone(tok, budget)?);
                }
                i += if GIT_GLOBAL_VALUE_FLAGS.contains(&tok) {
                    2
                } else {
                    1
                };
            }
            found
        }
    };
    // (one reason is enough: a unit already Unread asks the same way)
    if let Some(flag) = base_dir.filter(|_| effects.unread.is_empty()) {
        let tool = charge_str_clone("git", budget)?;
        vec_push_budgeted(
            &mut effects.unread,
            UnreadReason::UnsupportedBaseDirChange { tool, flag },
            budget,
        )?;
    }

    // 2. `--output=<file>` (or `--output <file>`) anywhere after the
    //    command word writes that file: the word is a path written to, so
    //    P2 resolves its value (and the next word, when no `=` joins it)
    //    for writing. With a base-folder option it is resolved where git
    //    is not, and the unit is already Unread above.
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
    //    operands as trees, its roots through their links (finding 1).
    let Some(at) = sub_at else {
        return Ok(());
    };
    if word_as_str_budgeted(&argv[at], budget)? != Some("diff") {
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
    if no_index || operands == 2 {
        effects.reads_recursively = true;
        effects.links = LinkPolicy {
            at_root: true,
            below_root: false,
        };
    }
    Ok(())
}
