//! Tool-table application and Git name-selection checks (owned by P3;
//! contract §6, §8, D-141).

use std::mem::size_of;

use crate::policy::model::{
    AccessMode, CodeExecution, CommandUnit, ComputeBudget, DerivedDestinations, Exhausted,
    FoldRules, LinkPolicy, OperandRole, PartResult, SearchFilter, ToolEffects, UnreadReason,
    ValueRole, Word,
};
use crate::policy::tools::{
    self, CodeRunnerRow, ConditionalRunnerRow, DerivedDestinationTrigger,
    DerivedDestinationWriterRow, FilterCase, FlagKind, GitSubModel, HomeReadOnlyRow,
    InlineCodeSpec, NestedShellRow, OptArg, ProgramPin, RunnerTrigger, SearchRecursion, SearchRow,
    SubcommandKind, ToolRowKind, ToolSpec,
};

mod git;
pub(crate) mod options;
mod sed;
#[cfg(test)]
mod tests;
mod trees;

pub(super) use sed::{SedParseOutcome, inspect_sed_script};

// ---------------------------------------------------------------------------
// Shared §8 budget helpers (charge BEFORE scanning, copying, or allocating)
// ---------------------------------------------------------------------------

/// Allocates a `Vec<T>` with exact capacity `len` after charging its heap
/// footprint against `budget`.
pub(super) fn vec_with_exact_budgeted<T>(
    len: usize,
    budget: &mut ComputeBudget,
) -> Result<Vec<T>, Exhausted> {
    if len > 0 {
        let bytes = len.saturating_mul(size_of::<T>());
        budget.charge_alloc(bytes)?;
    }
    Ok(Vec::with_capacity(len))
}

/// Result of CR-12 Git name-selection and wildcard-pathspec checks
/// (contract §6, §8, D-153).
///
/// Retains every `StoreHit` and `Unread(GitWildcardPathspec)` established
/// before completion or exhaustion so no earlier hit is lost if a later
/// operand exhausts [`ComputeBudget`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct GitSelectionOutcome {
    pub(crate) results: Vec<PartResult>,
    pub(crate) exhausted: Option<Exhausted>,
}

/// Ensures `vec` has spare capacity for at least `additional` items without
/// reallocating later, charging element-copy compute units and growth
/// allocation bytes **before** reserving (§8).
pub(super) fn reserve_vec_slots_budgeted<T>(
    vec: &mut Vec<T>,
    additional: usize,
    budget: &mut ComputeBudget,
) -> Result<(), Exhausted> {
    let spare = vec.capacity().saturating_sub(vec.len());
    if spare >= additional {
        return Ok(());
    }
    let old_cap = vec.capacity();
    let needed_cap = vec.len().saturating_add(additional);
    let doubled = if old_cap == 0 {
        4
    } else {
        old_cap.saturating_mul(2)
    };
    let new_cap = doubled.max(needed_cap);
    let add_elems = new_cap - old_cap;
    budget.charge(vec.len().max(1) as u64)?;
    budget.charge_alloc(add_elems.saturating_mul(size_of::<T>()))?;
    vec.reserve_exact(new_cap - vec.len());
    Ok(())
}

/// Pushes `item` into `vec`, charging any capacity growth (allocation bytes +
/// element-copy compute units) **before** reallocating.
pub(super) fn vec_push_budgeted<T>(
    vec: &mut Vec<T>,
    item: T,
    budget: &mut ComputeBudget,
) -> Result<(), Exhausted> {
    if vec.len() == vec.capacity() {
        let old_cap = vec.capacity();
        let new_cap = if old_cap == 0 {
            4
        } else {
            old_cap.saturating_mul(2)
        };
        let add_elems = new_cap - old_cap;
        budget.charge(vec.len() as u64)?;
        budget.charge_alloc(add_elems.saturating_mul(size_of::<T>()))?;
        vec.reserve_exact(new_cap - vec.len());
    }
    vec.push(item);
    Ok(())
}

/// Clones `s` into an owned `String` with exact capacity after charging its
/// scan/copy compute units and allocation bytes.
pub(super) fn charge_str_clone(s: &str, budget: &mut ComputeBudget) -> Result<String, Exhausted> {
    let len = s.len();
    budget.charge(len.max(1) as u64)?;
    if len > 0 {
        budget.charge_alloc(len)?;
    }
    let mut out = String::with_capacity(len);
    out.push_str(s);
    Ok(out)
}

/// Joins `a` + `sep` + `b` into an owned `String` with exact capacity,
/// precharging both compute and allocation bytes.
pub(super) fn charge_str_join2(
    a: &str,
    sep: &str,
    b: &str,
    budget: &mut ComputeBudget,
) -> Result<String, Exhausted> {
    let len = a.len().saturating_add(sep.len()).saturating_add(b.len());
    budget.charge(len.max(1) as u64)?;
    if len > 0 {
        budget.charge_alloc(len)?;
    }
    let mut out = String::with_capacity(len);
    out.push_str(a);
    out.push_str(sep);
    out.push_str(b);
    Ok(out)
}

/// Clones a `Word` (or a byte subslice of it) preserving per-byte provenance,
/// charging both compute units and heap allocation bytes before allocating.
pub(super) fn slice_word_budgeted(
    word: &Word,
    start: usize,
    budget: &mut ComputeBudget,
) -> Result<Word, Exhausted> {
    let bytes = &word.literal_bytes()[start..];
    let prov = &word.provenance()[start..];
    let len = bytes.len();
    budget.charge((len.max(1) as u64).saturating_mul(2))?;
    // Both Vec<u8> and Vec<ByteProvenance> (1 byte each)
    budget.charge_alloc(len.saturating_mul(2))?;
    let mut b = Vec::with_capacity(len);
    b.extend_from_slice(bytes);
    let mut p = Vec::with_capacity(len);
    p.extend_from_slice(prov);
    let mut out = Word::from_parts(b, p).unwrap_or_default();
    // §3 (M1-52 B1): a `~` that was not the original word's first byte is a
    // literal byte, and the whole word keeps the lexer's reading.
    out.set_tilde_literal(if start == 0 {
        word.has_literal_unquoted_tilde()
    } else {
        true
    });
    Ok(out)
}

/// Views `word` as UTF-8 after charging its byte length for the UTF-8 check.
pub(super) fn word_as_str_budgeted<'a>(
    word: &'a Word,
    budget: &mut ComputeBudget,
) -> Result<Option<&'a str>, Exhausted> {
    budget.charge(word.len().max(1) as u64)?;
    Ok(word.as_str())
}

/// Checks whether `word` has an unquoted glob character after charging its
/// byte length.
pub(super) fn word_has_unquoted_glob_budgeted(
    word: &Word,
    budget: &mut ComputeBudget,
) -> Result<bool, Exhausted> {
    budget.charge(word.len().max(1) as u64)?;
    Ok(word.has_unquoted_glob())
}

/// Checks `bytes == other` after charging `min(a.len(), b.len()) + 1`.
pub(super) fn bytes_eq_budgeted(
    a: &[u8],
    b: &[u8],
    budget: &mut ComputeBudget,
) -> Result<bool, Exhausted> {
    budget.charge((a.len().min(b.len()) as u64).saturating_add(1))?;
    Ok(a == b)
}

/// CR-19 folds a raw command word (basename after last `/`, Unicode
/// `str::to_lowercase()`, optional `ſ` → `s` and `K` → `k`, with NO Unicode
/// normalization), charging compute and allocation **before** work.
///
/// Returns `Ok(None)` if the basename is not valid UTF-8.
pub(super) fn fold_command_bytes_budgeted(
    bytes: &[u8],
    folds: &FoldRules,
    budget: &mut ComputeBudget,
) -> Result<Option<String>, Exhausted> {
    // 1. Basename scan (right-to-left for '/').
    budget.charge(bytes.len().max(1) as u64)?;
    let base = match bytes.iter().rposition(|&b| b == b'/') {
        Some(pos) => &bytes[pos + 1..],
        None => bytes,
    };
    // 2. UTF-8 check.
    budget.charge(base.len().max(1) as u64)?;
    let Ok(s) = std::str::from_utf8(base) else {
        return Ok(None);
    };
    // 3. Fast ASCII check & lowercase path.
    budget.charge(s.len().max(1) as u64)?;
    if s.is_ascii() {
        budget.charge(s.len().max(1) as u64)?;
        if !s.is_empty() {
            budget.charge_alloc(s.len())?;
        }
        let mut out = String::with_capacity(s.len());
        for b in s.bytes() {
            out.push(b.to_ascii_lowercase() as char);
        }
        return Ok(Some(out));
    }
    // 4. Unicode path: string-level `str::to_lowercase()` preserves contextual
    //    rules (e.g. Greek final sigma), with no Unicode normalization.
    //    Worst-case UTF-8 lowercase expansion is 3x; charge 4x upfront.
    let bound = s.len().saturating_mul(4);
    budget.charge(bound.max(1) as u64)?;
    budget.charge_alloc(bound)?;
    let lowered = if folds.fold_kelvin {
        s.to_lowercase()
    } else {
        // Preserve U+212A (Kelvin sign) literally when `fold_kelvin == false`.
        let mut buf = String::with_capacity(s.len());
        let mut seg_start = 0;
        for (idx, ch) in s.char_indices() {
            if ch == '\u{212A}' {
                if seg_start < idx {
                    buf.push_str(&s[seg_start..idx].to_lowercase());
                }
                buf.push('\u{212A}');
                seg_start = idx + ch.len_utf8();
            }
        }
        if seg_start < s.len() {
            buf.push_str(&s[seg_start..].to_lowercase());
        }
        buf
    };
    if folds.fold_long_s && lowered.contains('\u{017F}') {
        let len = lowered.len();
        budget.charge(len.max(1) as u64)?;
        budget.charge_alloc(len)?;
        let mut out = String::with_capacity(len);
        for ch in lowered.chars() {
            if ch == '\u{017F}' {
                out.push('s');
            } else {
                out.push(ch);
            }
        }
        Ok(Some(out))
    } else {
        Ok(Some(lowered))
    }
}

/// Pure (unbudgeted) CR-19 command-word folding for `validate_rule_matcher`,
/// which has no `ComputeBudget` parameter.
pub(super) fn fold_command_str_pure(word: &str, folds: &FoldRules) -> String {
    let base = match word.rfind('/') {
        Some(pos) => &word[pos + 1..],
        None => word,
    };
    if base.is_ascii() {
        return base.to_ascii_lowercase();
    }
    let lowered = if folds.fold_kelvin {
        base.to_lowercase()
    } else {
        let mut buf = String::with_capacity(base.len());
        let mut seg_start = 0;
        for (idx, ch) in base.char_indices() {
            if ch == '\u{212A}' {
                if seg_start < idx {
                    buf.push_str(&base[seg_start..idx].to_lowercase());
                }
                buf.push('\u{212A}');
                seg_start = idx + ch.len_utf8();
            }
        }
        if seg_start < base.len() {
            buf.push_str(&base[seg_start..].to_lowercase());
        }
        buf
    };
    if folds.fold_long_s {
        lowered.replace('\u{017F}', "s")
    } else {
        lowered
    }
}

fn lookup_outside_budgeted(
    folded: &str,
    budget: &mut ComputeBudget,
) -> Result<Option<&'static tools::OutsideModelEntry>, Exhausted> {
    budget.charge(
        (tools::outside_model().len() as u64).saturating_mul(folded.len().clamp(1, 16) as u64),
    )?;
    Ok(tools::lookup_outside_model(folded))
}

fn lookup_tool_budgeted(
    folded: &str,
    budget: &mut ComputeBudget,
) -> Result<Option<&'static ToolSpec>, Exhausted> {
    budget.charge(
        (tools::all_tools().len() as u64).saturating_mul(folded.len().clamp(1, 16) as u64),
    )?;
    Ok(tools::lookup(folded))
}

fn lookup_subcommand_budgeted(
    tool: &'static ToolSpec,
    name: &str,
    budget: &mut ComputeBudget,
) -> Result<Option<&'static tools::SubcommandSpec>, Exhausted> {
    budget.charge(
        (tool.subcommands().len().max(1) as u64).saturating_mul(name.len().clamp(1, 16) as u64),
    )?;
    Ok(tools::subcommand(tool, name))
}

fn flag_short_budgeted(
    flags: &'static [tools::FlagSpec],
    short: char,
    budget: &mut ComputeBudget,
) -> Result<Option<&'static tools::FlagSpec>, Exhausted> {
    budget.charge(flags.len().max(1) as u64)?;
    Ok(tools::flag_short(flags, short))
}

fn flag_long_budgeted(
    flags: &'static [tools::FlagSpec],
    long: &str,
    budget: &mut ComputeBudget,
) -> Result<Option<&'static tools::FlagSpec>, Exhausted> {
    budget.charge((flags.len().max(1) as u64).saturating_mul(long.len().clamp(1, 32) as u64))?;
    Ok(tools::flag_long(flags, long))
}

fn is_forbidden_flag_budgeted(
    forbidden: &[&str],
    token: &str,
    budget: &mut ComputeBudget,
) -> Result<bool, Exhausted> {
    if forbidden.is_empty() {
        return Ok(false);
    }
    budget.charge((forbidden.len() as u64).saturating_mul(token.len().max(1) as u64))?;
    Ok(tools::is_forbidden_flag(forbidden, token))
}

fn short_flag_is_forbidden_budgeted(
    forbidden: &[&str],
    short: char,
    budget: &mut ComputeBudget,
) -> Result<bool, Exhausted> {
    if forbidden.is_empty() {
        return Ok(false);
    }
    budget.charge(forbidden.len() as u64)?;
    Ok(forbidden
        .iter()
        .any(|&f| f.len() == 2 && !f.starts_with("--") && f.chars().nth(1) == Some(short)))
}

// ---------------------------------------------------------------------------
// Public P3 entry point 1: `classify_unit` (§6, §8)
// ---------------------------------------------------------------------------

/// Applies `policy::tools`'s normative table to one modeled [`CommandUnit`],
/// assigning per-position [`OperandRole`]s, detecting unknown flags,
/// computing write/recursive/link/code effects, extracting search filters, and
/// checking Home read-only eligibility on the command word as written.
///
/// **Owned by:** P3 · **Contract:** §6, §8.
pub(crate) fn classify_unit(
    unit: &CommandUnit,
    folds: &FoldRules,
    budget: &mut ComputeBudget,
) -> Result<ToolEffects, Exhausted> {
    // 1. Check redirects (charged before work).
    let mut redirect_writes = false;
    let mut all_redirects_harmless = true;
    budget.charge(unit.redirects.len().max(1) as u64)?;
    for redir in &unit.redirects {
        if let Some(target) = redir.target() {
            budget.charge(target.len().max(1) as u64)?;
        }
        if redir.writes_outside_dev_null() {
            redirect_writes = true;
        }
        if !redir.is_harmless_for_rules() {
            all_redirects_harmless = false;
        }
    }

    if unit.argv.is_empty() {
        return Ok(ToolEffects {
            tool_name: None,
            subcommand: None,
            roles: Vec::new(),
            operand_access: Vec::new(),
            writes: redirect_writes,
            derived_destinations: DerivedDestinations::None,
            reads_recursively: false,
            links: LinkPolicy::default(),
            code: CodeExecution::None,
            filter_dialect: None,
            filters: Vec::new(),
            home_readonly_eligible: false,
            cd_target_operand: None,
            git_selects_by_name: false,
            cwd_read_too: false,
            searches_cwd: false,
            search_words: false,
            unread: Vec::new(),
        });
    }

    // 2. Check simple-command Home guards (no wrappers, no globs, harmless redirects).
    let mut has_unquoted_glob = false;
    for w in &unit.argv {
        if word_has_unquoted_glob_budgeted(w, budget)? {
            has_unquoted_glob = true;
        }
    }
    let home_guards_ok =
        unit.removed_wrappers.is_empty() && !has_unquoted_glob && all_redirects_harmless;

    // 3. Pre-allocate per-argv roles & access modes with conservative unknown-tool
    //    defaults: argv[0] = Command/Read, every other word = Path/ReadWrite.
    let argc = unit.argv.len();
    budget.charge(argc as u64)?;
    let mut roles = vec_with_exact_budgeted::<OperandRole>(argc, budget)?;
    let mut operand_access = vec_with_exact_budgeted::<AccessMode>(argc, budget)?;
    roles.push(OperandRole::Command);
    operand_access.push(AccessMode::Read);
    for _ in 1..argc {
        roles.push(OperandRole::Path);
        operand_access.push(AccessMode::ReadWrite);
    }

    let mut effects = ToolEffects {
        tool_name: None,
        subcommand: None,
        roles,
        operand_access,
        writes: true,
        derived_destinations: DerivedDestinations::None,
        reads_recursively: false,
        links: LinkPolicy::default(),
        code: CodeExecution::None,
        filter_dialect: None,
        filters: Vec::new(),
        home_readonly_eligible: false,
        cd_target_operand: None,
        git_selects_by_name: false,
        cwd_read_too: false,
        searches_cwd: false,
        search_words: false,
        unread: Vec::new(),
    };

    // 4. Fold argv[0] using CR-19 / FoldRules.
    let Some(folded) = fold_command_bytes_budgeted(unit.argv[0].literal_bytes(), folds, budget)?
    else {
        // Non-UTF-8 command word: unknown-tool treatment.
        return Ok(effects);
    };

    // 5. Explicit OUTSIDE_MODEL entries are always Unread (§6).
    if let Some(entry) = lookup_outside_budgeted(&folded, budget)? {
        // D-238: a service-manager control is Unread (program), so a rule
        // naming the program covers it (D-224).
        if tools::is_manager_control(entry) {
            let mut code_words = vec_with_exact_budgeted::<String>(1, budget)?;
            code_words.push(charge_str_clone(&folded, budget)?);
            let mut unread_words = vec_with_exact_budgeted::<String>(1, budget)?;
            unread_words.push(charge_str_clone(&folded, budget)?);
            effects.code = CodeExecution::Program {
                program_operand: None,
                program_words: code_words,
            };
            vec_push_budgeted(
                &mut effects.unread,
                UnreadReason::Program {
                    program_words: unread_words,
                },
                budget,
            )?;
            return Ok(effects);
        }
        let tool = charge_str_clone(entry.name, budget)?;
        vec_push_budgeted(
            &mut effects.unread,
            UnreadReason::OutsideToolModel { tool },
            budget,
        )?;
        return Ok(effects);
    }

    // 6. Lookup in normative TOOLS table. `bsdtar` and `gtar` are `tar`
    //    (macOS's `tar` is bsdtar): they share its row, so extraction is
    //    `Unread(DerivedDestinations)` for them too (M1-59 round 4,
    //    finding 3).
    budget.charge(folded.len() as u64 + 1)?;
    let row_name = if folded.eq_ignore_ascii_case("bsdtar") || folded.eq_ignore_ascii_case("gtar") {
        "tar"
    } else {
        &folded
    };
    let Some(spec) = lookup_tool_budgeted(row_name, budget)? else {
        // Unknown tool (§4, including UNKNOWN_BY_DESIGN).
        // `cd` is handled directly by P2's §5 cwd tracker via `cd_target_operand`.
        if folded == "cd" {
            classify_cd(unit, redirect_writes, &mut effects, budget)?;
        }
        // D-230's closed option lists, and the unknown tree readers (`zip
        // -r`, `bsdtar`, `gtar`, `diff`) read their operands as trees (M1
        // gate round 2, Neon finding 3; M1-59 round 2).
        trees::apply_modeled(unit, &folded, &mut effects, budget)?;
        return Ok(effects);
    };

    effects.tool_name = Some(spec.name);

    match spec.kind {
        ToolRowKind::HomeReadOnly(row) => {
            classify_home_readonly(
                unit,
                spec.name,
                row,
                1,
                home_guards_ok,
                redirect_writes,
                &mut effects,
                budget,
            )?;
        }
        ToolRowKind::Search(row) => {
            classify_search(
                unit,
                spec.name,
                row,
                home_guards_ok,
                redirect_writes,
                &mut effects,
                budget,
            )?;
        }
        ToolRowKind::Wrapper(_) => {
            // §4 wrappers are removed by P1; a unit still starting with one is Unread.
            let wrapper = charge_str_clone(spec.name, budget)?;
            vec_push_budgeted(
                &mut effects.unread,
                UnreadReason::UnsupportedWrapperForm { wrapper },
                budget,
            )?;
        }
        ToolRowKind::NestedShell(row) => {
            classify_nested_shell(unit, spec.name, row, &mut effects, budget)?;
        }
        ToolRowKind::CodeRunner(row) => {
            classify_code_runner(unit, spec, row, &mut effects, budget)?;
        }
        ToolRowKind::ConditionalRunner(row) => {
            classify_conditional_runner(
                unit,
                spec,
                row,
                home_guards_ok,
                redirect_writes,
                &mut effects,
                budget,
            )?;
        }
        ToolRowKind::DerivedDestinationWriter(row) => {
            classify_derived_destination_writer(unit, spec.name, row, 1, &mut effects, budget)?;
        }
    }
    // D-230's closed option lists, and the known tree readers (`tar`, `cp
    // -r`, `rsync`) read their operands as trees (M1 gate round 2, Neon
    // finding 3; M1-59 round 2).
    trees::apply_modeled(unit, spec.name, &mut effects, budget)?;

    Ok(effects)
}

// ---------------------------------------------------------------------------
// Unknown-by-design `cd` helper (§5 cwd tracking handoff to P2)
// ---------------------------------------------------------------------------

fn classify_cd(
    unit: &CommandUnit,
    redirect_writes: bool,
    effects: &mut ToolEffects,
    budget: &mut ComputeBudget,
) -> Result<(), Exhausted> {
    // `cd` changes the shell's working directory; it does not write files
    // unless accompanied by a non-/dev/null output redirect.
    effects.tool_name = Some("cd");
    effects.writes = redirect_writes;
    let mut idx = 1usize;
    let mut bad_flag = false;
    while idx < unit.argv.len() {
        let Some(tok) = word_as_str_budgeted(&unit.argv[idx], budget)? else {
            break;
        };
        if tok == "--" {
            effects.roles[idx] = OperandRole::Flag;
            effects.operand_access[idx] = AccessMode::Read;
            idx += 1;
            break;
        }
        if tok.len() > 1
            && tok.starts_with('-')
            && !tok[1..].starts_with(|c: char| c.is_ascii_digit())
        {
            budget.charge(tok.len() as u64)?;
            // §3's intersection of `sh`, `bash` and `zsh`: only `-L` and
            // `-P`. `-e` fails in `dash`, `zsh` and macOS's `sh`/`bash` 3.2,
            // and `-@` in all of them (M1-52 round 1, finding 1).
            if tok[1..].chars().all(|c| matches!(c, 'L' | 'P')) {
                effects.roles[idx] = OperandRole::Flag;
                effects.operand_access[idx] = AccessMode::Read;
            } else {
                bad_flag = true;
                let tool = charge_str_clone("cd", budget)?;
                let flag = charge_str_clone(tok, budget)?;
                vec_push_budgeted(
                    &mut effects.unread,
                    UnreadReason::UnknownFlag { tool, flag },
                    budget,
                )?;
            }
            idx += 1;
        } else {
            break;
        }
    }
    let remaining = unit.argv.len().saturating_sub(idx);
    if !bad_flag && remaining == 1 {
        let target = &unit.argv[idx];
        let b = target.literal_bytes();
        budget.charge(b.len().max(1) as u64)?;
        let is_dash = b == b"-";
        let is_stack =
            b.len() >= 2 && matches!(b[0], b'-' | b'+') && b[1..].iter().all(u8::is_ascii_digit);
        if !is_dash && !is_stack && !word_has_unquoted_glob_budgeted(target, budget)? {
            effects.roles[idx] = OperandRole::Path;
            effects.operand_access[idx] = AccessMode::Read;
            effects.cd_target_operand = Some(idx);
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Kind 1: HomeReadOnly (§6, D-141)
// ---------------------------------------------------------------------------

#[allow(clippy::too_many_arguments)]
fn classify_home_readonly(
    unit: &CommandUnit,
    expected_name: &'static str,
    row: HomeReadOnlyRow,
    args_start: usize,
    home_guards_ok: bool,
    redirect_writes: bool,
    effects: &mut ToolEffects,
    budget: &mut ComputeBudget,
) -> Result<(), Exhausted> {
    let spec = row.home_readonly;
    let as_written_ok = if spec.prefix.len() == 1 {
        bytes_eq_budgeted(
            unit.argv[0].literal_bytes(),
            spec.prefix[0].as_bytes(),
            budget,
        )?
    } else if spec.prefix.len() == 2 && args_start == 2 && unit.argv.len() >= 2 {
        bytes_eq_budgeted(
            unit.argv[0].literal_bytes(),
            spec.prefix[0].as_bytes(),
            budget,
        )? && bytes_eq_budgeted(
            unit.argv[1].literal_bytes(),
            spec.prefix[1].as_bytes(),
            budget,
        )?
    } else {
        false
    };

    // Check forbidden flags before `--` (mirrors dev's `engine::forbidden_flag`).
    let mut has_forbidden = false;
    for arg in &unit.argv[args_start..] {
        if bytes_eq_budgeted(arg.literal_bytes(), b"--", budget)? {
            break;
        }
        match word_as_str_budgeted(arg, budget)? {
            Some(tok) => {
                if is_forbidden_flag_budgeted(spec.forbidden, tok, budget)? {
                    has_forbidden = true;
                }
            }
            None => {
                if !spec.forbidden.is_empty() && arg.literal_bytes().starts_with(b"-") {
                    has_forbidden = true;
                }
            }
        }
    }

    // Check `only` constraint (e.g. `git branch` listing flags).
    let mut only_ok = true;
    if let Some(only) = spec.only {
        for arg in &unit.argv[args_start..] {
            match word_as_str_budgeted(arg, budget)? {
                Some(tok) => {
                    budget.charge(
                        (only.len() as u64).saturating_mul(tok.len().clamp(1, 16) as u64),
                    )?;
                    if !only.contains(&tok) {
                        only_ok = false;
                    }
                }
                None => {
                    only_ok = false;
                }
            }
        }
    }

    // `HomeReadOnly` rows keep every word as `Path` (`ReadWrite`), and a
    // forbidden flag ONLY removes Home eligibility (never emits `Unread`).
    // If a forbidden flag is present or `only` is violated (e.g. `git branch
    // new-name` or `tree -o out`), mark as possible writer; otherwise only
    // output redirects outside `/dev/null` make it a writer.
    let _ = expected_name;
    // CR-P5-1 (D-176 item 4): with no forbidden flag and `only` met, the
    // tool only reads its operands, so they are `Read`. A write-only
    // protected path (`~/.ssh/config`, Atrium's protected paths) is then not
    // a hit for `cat ~/.ssh/config` or `git diff --no-index ~/.ssh/config x`.
    // Output redirects keep their own `Write` access.
    if !has_forbidden && only_ok {
        let start = args_start.min(effects.operand_access.len());
        budget.charge((effects.operand_access.len() - start) as u64 + 1)?;
        for a in &mut effects.operand_access[start..] {
            *a = AccessMode::Read;
        }
    }
    effects.writes = redirect_writes || has_forbidden || !only_ok;
    effects.home_readonly_eligible = home_guards_ok && as_written_ok && !has_forbidden && only_ok;
    effects.git_selects_by_name = row.git_selects_by_name;
    Ok(())
}

// ---------------------------------------------------------------------------
// Kind 2: Search (`rg` and `grep` family; §5, §6, D-141)
// ---------------------------------------------------------------------------

#[allow(clippy::too_many_arguments)]
/// A flag's toggle; once an option was unknown, a flag may be that option's
/// value, so it can still turn recursion, link following or a filter's case
/// folding on, never off (`grep -R --exclude-from -r`: `-r` is a file;
/// M2S1-06 round 7, finding 1, and round 8, finding 2).
fn toggle_after(t: tools::FlagToggle, cur: bool, saw_unknown: bool) -> bool {
    let new = t.apply(cur);
    if saw_unknown { cur || new } else { new }
}

fn classify_search(
    unit: &CommandUnit,
    tool_name: &'static str,
    row: SearchRow,
    home_guards_ok: bool,
    redirect_writes: bool,
    effects: &mut ToolEffects,
    budget: &mut ComputeBudget,
) -> Result<(), Exhausted> {
    effects.filter_dialect = Some(row.filter_dialect);
    effects.writes = redirect_writes;

    let mut recursive = matches!(row.recursive, SearchRecursion::Always);
    let mut links = row.links;
    let mut has_pattern_flag = false;
    let mut filter_ci_global = false;
    let mut has_forbidden_home_flag = false;
    let mut stdin_dash = false;
    let mut saw_unknown_flag = false;
    // a flag after an operand, for the `grep` family (below)
    let mut late_flag = false;

    let mut positional: Vec<usize> = Vec::new();
    let mut raw_filters: Vec<(tools::FilterSpec, Word, Option<usize>)> = Vec::new();

    // the first word read once an option was unknown: from there on any
    // word may be that option's value (M2S1-06 round 7, finding 1)
    let mut first_unknown: Option<usize> = None;
    let mut word_start = 1usize;

    let mut dd = false;
    let mut i = 1usize;
    while i < unit.argv.len() {
        if saw_unknown_flag && first_unknown.is_none() {
            first_unknown = Some(word_start);
        }
        word_start = i;
        // M2S1-06 round 9, finding 4: after an unknown option no word ends
        // the options or is a flag's value (`rg --ignore-file -m -L`
        // reads `-m` and follows links): each is read on its own
        let unknown_before = saw_unknown_flag;
        let tok_word = &unit.argv[i];
        let tok_bytes = tok_word.literal_bytes();
        budget.charge(tok_bytes.len().max(1) as u64)?;

        if dd || !tok_bytes.starts_with(b"-") || tok_bytes == b"-" {
            if !dd && tok_bytes == b"-" {
                stdin_dash = true;
            }
            vec_push_budgeted(&mut positional, i, budget)?;
            i += 1;
            continue;
        }

        // M1-57 round 2 (review round 1, finding 1; D-210): POSIX `grep`
        // (`POSIXLY_CORRECT`, BusyBox, BSD), `egrep`, `fgrep` and `zgrep`
        // stop reading options at the first operand, so in `grep . -e
        // ~/.ssh/id_rsa` the `-e` and `~/.ssh/id_rsa` are files to read.
        // GNU reads them as options. Neither reading is the model's: the
        // call is Unread, every word after the first operand is a path
        // below, and the flag's effects (recursion, links) still apply.
        // `rg` permutes options in every build. Round 3 (review round 2,
        // finding 1): a `--` after an operand is such a word too (`grep .
        // --` opens a file named `--`), so this comes first.
        if !late_flag && tool_name != "rg" && !positional.is_empty() {
            late_flag = true;
            saw_unknown_flag = true;
            let tool = charge_str_clone(tool_name, budget)?;
            let flag = match word_as_str_budgeted(tok_word, budget)? {
                Some(t) => charge_str_clone(t, budget)?,
                None => charge_str_clone("<non-utf8>", budget)?,
            };
            vec_push_budgeted(
                &mut effects.unread,
                UnreadReason::UnsupportedFlagEffect { tool, flag },
                budget,
            )?;
        }

        if tok_bytes == b"--" {
            effects.roles[i] = OperandRole::Flag;
            effects.operand_access[i] = AccessMode::Read;
            dd = !unknown_before;
            i += 1;
            continue;
        }

        let Some(tok) = word_as_str_budgeted(tok_word, budget)? else {
            saw_unknown_flag = true;
            has_forbidden_home_flag = true;
            let tool = charge_str_clone(tool_name, budget)?;
            let flag = charge_str_clone("<non-utf8>", budget)?;
            vec_push_budgeted(
                &mut effects.unread,
                UnreadReason::UnknownFlag { tool, flag },
                budget,
            )?;
            i += 1;
            continue;
        };

        if let Some(rest) = tok.strip_prefix("--") {
            if let Some(home) = row.home_readonly
                && is_forbidden_flag_budgeted(home.forbidden, tok, budget)?
            {
                has_forbidden_home_flag = true;
            }
            budget.charge(rest.len().max(1) as u64)?;
            let (name, eq_pos) = match rest.find('=') {
                Some(pos) => (&rest[..pos], Some(2 + pos)),
                None => (rest, None),
            };
            let Some(fspec) = flag_long_budgeted(row.flags, name, budget)? else {
                saw_unknown_flag = true;
                // Keep conservative Path/ReadWrite on unknown flag token.
                let tool = charge_str_clone(tool_name, budget)?;
                let flag = charge_str_join2("--", "", name, budget)?;
                vec_push_budgeted(
                    &mut effects.unread,
                    UnreadReason::UnknownFlag { tool, flag },
                    budget,
                )?;
                i += 1;
                continue;
            };

            let eff = fspec.effects();
            recursive = toggle_after(eff.recursive, recursive, saw_unknown_flag);
            links.at_root =
                toggle_after(eff.follows_links_at_root, links.at_root, saw_unknown_flag);
            links.below_root = toggle_after(
                eff.follows_links_below_root,
                links.below_root,
                saw_unknown_flag,
            );
            has_pattern_flag |= eff.provides_pattern;
            filter_ci_global = toggle_after(
                eff.filter_case_insensitive,
                filter_ci_global,
                saw_unknown_flag,
            );
            if let Some(unread_kind) = eff.unread {
                let reason = match unread_kind {
                    tools::FlagUnread::FilterForm => UnreadReason::UnsupportedFilterForm,
                    tools::FlagUnread::FlagEffect => UnreadReason::UnsupportedFlagEffect {
                        tool: charge_str_clone(tool_name, budget)?,
                        flag: charge_str_join2("--", "", name, budget)?,
                    },
                };
                vec_push_budgeted(&mut effects.unread, reason, budget)?;
            }

            match fspec.kind {
                FlagKind::Bool => {
                    if eq_pos.is_some() {
                        saw_unknown_flag = true;
                        let tool = charge_str_clone(tool_name, budget)?;
                        let flag = charge_str_join2("--", "", name, budget)?;
                        vec_push_budgeted(
                            &mut effects.unread,
                            UnreadReason::UnknownFlag { tool, flag },
                            budget,
                        )?;
                    } else {
                        effects.roles[i] = OperandRole::Flag;
                        effects.operand_access[i] = AccessMode::Read;
                    }
                    i += 1;
                }
                FlagKind::Optional => {
                    effects.roles[i] = OperandRole::Flag;
                    effects.operand_access[i] = AccessMode::Read;
                    i += 1;
                }
                FlagKind::Value(val_role) => {
                    if let Some(eq) = eq_pos {
                        if val_role == ValueRole::Path {
                            // P2 resolves whole argv words and cannot strip `--file=`,
                            // so attached path-valued flags fail closed to Unread.
                            // A pattern file names no tree: the cwd is still read.
                            effects.roles[i] = OperandRole::FlagValue(ValueRole::Path);
                            effects.operand_access[i] = AccessMode::Read;
                            let tool = charge_str_clone(tool_name, budget)?;
                            let flag = charge_str_join2("--", "", name, budget)?;
                            vec_push_budgeted(
                                &mut effects.unread,
                                UnreadReason::UnsupportedFlagEffect { tool, flag },
                                budget,
                            )?;
                        } else {
                            effects.roles[i] = OperandRole::Flag;
                            effects.operand_access[i] = AccessMode::Read;
                            if let Some(fspec_filter) = eff.filter {
                                let pat_word = slice_word_budgeted(tok_word, eq + 1, budget)?;
                                vec_push_budgeted(
                                    &mut raw_filters,
                                    (fspec_filter, pat_word, Some(i)),
                                    budget,
                                )?;
                            }
                        }
                        i += 1;
                    } else {
                        effects.roles[i] = OperandRole::Flag;
                        effects.operand_access[i] = AccessMode::Read;
                        if unknown_before {
                            i += 1;
                        } else if i + 1 < unit.argv.len() {
                            i += 1;
                            effects.roles[i] = OperandRole::FlagValue(val_role);
                            effects.operand_access[i] = AccessMode::Read;
                            if let Some(fspec_filter) = eff.filter {
                                let pat_word = slice_word_budgeted(&unit.argv[i], 0, budget)?;
                                vec_push_budgeted(
                                    &mut raw_filters,
                                    (fspec_filter, pat_word, Some(i)),
                                    budget,
                                )?;
                            }
                            i += 1;
                        } else {
                            saw_unknown_flag = true;
                            let tool = charge_str_clone(tool_name, budget)?;
                            let flag = charge_str_join2("--", "", name, budget)?;
                            vec_push_budgeted(
                                &mut effects.unread,
                                UnreadReason::UnknownFlag { tool, flag },
                                budget,
                            )?;
                            i += 1;
                        }
                    }
                }
            }
        } else {
            // Short option cluster `-...`
            budget.charge(tok.len().max(1) as u64)?;
            let mut cluster_ok = true;
            let mut consumed_next = false;
            let mut attached_path = false;
            for (byte_off, ch) in tok[1..].char_indices() {
                // Check Home forbidden short flags per actual option letter BEFORE
                // breaking on a value-taking flag so attached option values
                // (e.g. `rg -efoo src`, `rg -g*.pdf src`, `grep -efoo README.md`)
                // are never scanned as short option letters.
                if let Some(home) = row.home_readonly
                    && short_flag_is_forbidden_budgeted(home.forbidden, ch, budget)?
                {
                    has_forbidden_home_flag = true;
                }
                let Some(fspec) = flag_short_budgeted(row.flags, ch, budget)? else {
                    saw_unknown_flag = true;
                    cluster_ok = false;
                    let tool = charge_str_clone(tool_name, budget)?;
                    let mut flag_buf = [0u8; 5];
                    flag_buf[0] = b'-';
                    let ch_len = ch.encode_utf8(&mut flag_buf[1..]).len();
                    let flag_s = std::str::from_utf8(&flag_buf[..1 + ch_len]).unwrap_or("-?");
                    let flag = charge_str_clone(flag_s, budget)?;
                    vec_push_budgeted(
                        &mut effects.unread,
                        UnreadReason::UnknownFlag { tool, flag },
                        budget,
                    )?;
                    break;
                };

                let eff = fspec.effects();
                recursive = toggle_after(eff.recursive, recursive, saw_unknown_flag);
                links.at_root =
                    toggle_after(eff.follows_links_at_root, links.at_root, saw_unknown_flag);
                links.below_root = toggle_after(
                    eff.follows_links_below_root,
                    links.below_root,
                    saw_unknown_flag,
                );
                has_pattern_flag |= eff.provides_pattern;
                filter_ci_global = toggle_after(
                    eff.filter_case_insensitive,
                    filter_ci_global,
                    saw_unknown_flag,
                );
                if let Some(unread_kind) = eff.unread {
                    let mut flag_buf = [0u8; 5];
                    flag_buf[0] = b'-';
                    let ch_len = ch.encode_utf8(&mut flag_buf[1..]).len();
                    let flag_s = std::str::from_utf8(&flag_buf[..1 + ch_len]).unwrap_or("-?");
                    let reason = match unread_kind {
                        tools::FlagUnread::FilterForm => UnreadReason::UnsupportedFilterForm,
                        tools::FlagUnread::FlagEffect => UnreadReason::UnsupportedFlagEffect {
                            tool: charge_str_clone(tool_name, budget)?,
                            flag: charge_str_clone(flag_s, budget)?,
                        },
                    };
                    vec_push_budgeted(&mut effects.unread, reason, budget)?;
                }

                if let FlagKind::Value(val_role) = fspec.kind {
                    let rest_start = 1 + byte_off + ch.len_utf8();
                    if rest_start < tok.len() {
                        // Attached short-flag value (e.g. `-g*.rs`, `-ePAT`, `-fFILE`)
                        if val_role == ValueRole::Path {
                            attached_path = true;
                            let mut flag_buf = [0u8; 5];
                            flag_buf[0] = b'-';
                            let ch_len = ch.encode_utf8(&mut flag_buf[1..]).len();
                            let flag_s =
                                std::str::from_utf8(&flag_buf[..1 + ch_len]).unwrap_or("-?");
                            let tool = charge_str_clone(tool_name, budget)?;
                            let flag = charge_str_clone(flag_s, budget)?;
                            vec_push_budgeted(
                                &mut effects.unread,
                                UnreadReason::UnsupportedFlagEffect { tool, flag },
                                budget,
                            )?;
                        } else if let Some(fspec_filter) = eff.filter {
                            let pat_word = slice_word_budgeted(tok_word, rest_start, budget)?;
                            vec_push_budgeted(
                                &mut raw_filters,
                                (fspec_filter, pat_word, Some(i)),
                                budget,
                            )?;
                        }
                    } else if unknown_before {
                        // the next word is read on its own (finding 4)
                    } else if i + 1 < unit.argv.len() {
                        consumed_next = true;
                        effects.roles[i + 1] = OperandRole::FlagValue(val_role);
                        effects.operand_access[i + 1] = AccessMode::Read;
                        if let Some(fspec_filter) = eff.filter {
                            let pat_word = slice_word_budgeted(&unit.argv[i + 1], 0, budget)?;
                            vec_push_budgeted(
                                &mut raw_filters,
                                (fspec_filter, pat_word, Some(i + 1)),
                                budget,
                            )?;
                        }
                    } else {
                        saw_unknown_flag = true;
                        cluster_ok = false;
                        let mut flag_buf = [0u8; 5];
                        flag_buf[0] = b'-';
                        let ch_len = ch.encode_utf8(&mut flag_buf[1..]).len();
                        let flag_s = std::str::from_utf8(&flag_buf[..1 + ch_len]).unwrap_or("-?");
                        let tool = charge_str_clone(tool_name, budget)?;
                        let flag = charge_str_clone(flag_s, budget)?;
                        vec_push_budgeted(
                            &mut effects.unread,
                            UnreadReason::UnknownFlag { tool, flag },
                            budget,
                        )?;
                    }
                    break;
                }
            }

            if cluster_ok && !attached_path {
                effects.roles[i] = OperandRole::Flag;
                effects.operand_access[i] = AccessMode::Read;
            } else if attached_path {
                effects.roles[i] = OperandRole::FlagValue(ValueRole::Path);
                effects.operand_access[i] = AccessMode::Read;
            }
            i += if consumed_next { 2 } else { 1 };
        }
    }

    if saw_unknown_flag && first_unknown.is_none() {
        first_unknown = Some(word_start);
    }
    // After an unknown option every word may be its value: a file it reads
    // (`rg --ignore-file -m sub/klink` reads `-m`, then searches
    // `sub/klink`). None is a flag, a flag's value or a filter: each is a
    // path, and a tree (M2S1-06 round 7, finding 1).
    if let Some(u) = first_unknown {
        budget.charge((unit.argv.len() - u) as u64)?;
        for (role, access) in effects
            .roles
            .iter_mut()
            .zip(effects.operand_access.iter_mut())
            .skip(u)
        {
            if matches!(
                role,
                OperandRole::Flag | OperandRole::FlagValue(_) | OperandRole::Pattern
            ) {
                *role = OperandRole::Path;
                *access = AccessMode::Read;
            }
        }
        raw_filters.retain(|(_, _, at)| at.is_none_or(|k| k < u));
    }

    // A flag after an operand (`grep` family, above): every word after the
    // first operand may be a file, so a flag word or a flag's value there is
    // a path, never a flag or a pattern (`grep . -e ~/.ssh/id_rsa`, and in
    // round 3 `grep . --`, `grep . -n`, `grep . -e.npmrc`).
    if late_flag && let Some(&first) = positional.first() {
        budget.charge((unit.argv.len() - first) as u64)?;
        for (role, access) in effects
            .roles
            .iter_mut()
            .zip(effects.operand_access.iter_mut())
            .skip(first + 1)
        {
            if matches!(role, OperandRole::Flag | OperandRole::FlagValue(_)) {
                *role = OperandRole::Path;
                *access = AccessMode::Read;
            }
        }
    }

    // Assign positional roles: when an unknown flag appeared, keep conservative
    // Path/ReadWrite on all positional words so no path check is relaxed.
    if !saw_unknown_flag {
        for (pos_k, &argv_idx) in positional.iter().enumerate() {
            if pos_k == 0 && !has_pattern_flag {
                effects.roles[argv_idx] = OperandRole::Pattern;
                effects.operand_access[argv_idx] = AccessMode::Read;
            } else {
                effects.roles[argv_idx] = OperandRole::Path;
                effects.operand_access[argv_idx] = AccessMode::Read;
            }
        }
    }

    // Finalize filters with the unit's final global case-insensitivity toggle.
    let mut unsupported_filter = raw_filters.len() > 1;
    for (fspec_filter, pattern, argv_index) in raw_filters {
        budget.charge(1)?;
        if pattern.literal_bytes().first() == Some(&b'!') {
            unsupported_filter = true;
        }
        let case_insensitive = match fspec_filter.case {
            FilterCase::AlwaysSensitive => false,
            FilterCase::AlwaysInsensitive => true,
            FilterCase::FollowGlobalToggle => filter_ci_global,
        };
        vec_push_budgeted(
            &mut effects.filters,
            SearchFilter {
                dialect: fspec_filter.dialect,
                pattern,
                case_insensitive,
                argv_index,
            },
            budget,
        )?;
    }
    if unsupported_filter {
        vec_push_budgeted(
            &mut effects.unread,
            UnreadReason::UnsupportedFilterForm,
            budget,
        )?;
    }

    effects.reads_recursively = recursive;
    // rg and grep -r read the cwd when no tree is named; with a word Atrium
    // couldn't place, a tree it took for named may not be one.
    effects.cwd_read_too = recursive && (saw_unknown_flag || late_flag);
    effects.searches_cwd = recursive;
    effects.search_words = true;
    effects.links = links;

    if let Some(home) = row.home_readonly {
        let as_written_ok = bytes_eq_budgeted(
            unit.argv[0].literal_bytes(),
            home.prefix[0].as_bytes(),
            budget,
        )?;
        let followed_ok = !(links.below_root && !home.allow_followed_search);
        effects.home_readonly_eligible = home_guards_ok
            && as_written_ok
            && !has_forbidden_home_flag
            && !stdin_dash
            && effects.unread.is_empty()
            && followed_ok;
    }

    Ok(())
}

/// How many of a unit's Unread reasons only say that `git`, `sed` or `find`
/// has an option its table doesn't list. Such a program is a child of the
/// shell and can't move it, so the reason doesn't stop a `cd` of the line
/// from being followed (issue 122). `sed` gives one reason for such an
/// option and for a script it can't clear, a child too: both count.
/// Constant work for each reason.
pub(crate) fn unknown_runner_options(effects: &ToolEffects) -> usize {
    let row = effects.tool_name.and_then(tools::lookup).map(|s| s.kind);
    let Some(ToolRowKind::ConditionalRunner(row)) = row else {
        return 0;
    };
    let script = |t: &RunnerTrigger| matches!(t, RunnerTrigger::ScriptCommands(_));
    let sed = row.triggers.iter().any(script);
    let unknown = |r: &&UnreadReason| match r {
        UnreadReason::UnknownFlag { .. } => true,
        UnreadReason::CodeRunnerInlineCode { .. } => sed,
        _ => false,
    };
    effects.unread.iter().filter(unknown).count()
}

/// What a search may do in a reading that [`classify_search`] doesn't take
/// for sure, because an option in it is unknown (or, for the `grep` family,
/// stands after an operand). P2 checks it beside the unit's own effects, for
/// hard denies only, so it never replaces or narrows them (issue 122).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SearchDoubt {
    /// The filters the effects leave out. Each is checked alone: any of them
    /// may be the unknown option's value, and so may the word before it. The
    /// plain names, then the patterns: a name costs less to check, so a
    /// pattern that selects a whole tree can't spend the budget before it.
    pub(crate) filters: [Vec<SearchFilter>; 2],
    /// The search reads trees in some reading (`grep -kr`).
    pub(crate) recursive: bool,
    /// The links followed in some reading (`rg -kL`).
    pub(crate) links: LinkPolicy,
    /// In some reading no word is a tree, so the cwd is the one searched
    /// (`rg --unknown x -g '*.rs' foo`: `x` is a value, `foo` the pattern).
    pub(crate) may_name_no_tree: bool,
    /// The words that are no path in some reading (an option, a value, the
    /// pattern), which D-P011 checks when the model reads them so.
    pub(crate) words: Vec<usize>,
    /// The values attached behind an unknown letter of a cluster.
    pub(crate) tails: Vec<Tail>,
}

/// A value attached in a short cluster behind a letter the table lacks
/// (`-kfsub/key`, `-.fsub/key`): the rest of argv word `word` from byte
/// `from` on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Tail {
    pub(crate) word: usize,
    pub(crate) from: usize,
    /// The option before it takes a path. Else it is one more place for
    /// D-P011 to look at.
    pub(crate) path: bool,
}

/// What a table says of a short option, for [`attached_tails`].
#[derive(Clone, Copy, PartialEq, Eq)]
enum Letter {
    Unlisted,
    NoValue,
    Value { path: bool },
}

/// The rows of a table of `len` options by their short letter, the first of
/// each. A look at every row for every letter of a long word would spend the
/// budget before the search is read.
fn by_letter<T: Copy, I: Iterator<Item = (Option<char>, T)>>(
    len: usize,
    rows: I,
    budget: &mut ComputeBudget,
) -> Result<impl Fn(char) -> Option<T> + use<T, I>, Exhausted> {
    budget.charge(len as u64 + 128)?;
    let mut table = [None; 128];
    for (short, row) in rows {
        if let Some(slot) = short.and_then(|c| table.get_mut(c as usize)) {
            slot.get_or_insert(row);
        }
    }
    Ok(move |c| table.get(c as usize).copied().flatten())
}

/// The most letters D-P011 and `attached_values` peel from a cluster, and the
/// most repeated ones or ones outside ASCII that [`attached_tails`] looks at.
const TAIL_MAX_LETTERS: usize = 64;

/// Adds to `tails` the values attached in short cluster `word` behind an
/// unlisted letter. Any character may be such a letter, except the `/` and
/// `=` no tool has an option for: a path or a value has begun there. Every
/// ASCII letter is looked at where it comes first, since an option that takes
/// a value takes the rest there; of all others, [`TAIL_MAX_LETTERS`] are.
///
/// The readers that peel a cluster letter by letter (D-P011,
/// `attached_values`) stop after [`TAIL_MAX_LETTERS`], or at the first that
/// is no ASCII letter or digit, so only what is behind that is added here,
/// and every path; all of it when they don't read the word (`unpeeled`).
/// `letter` reads the table in one step ([`by_letter`]); `tok` is argv word
/// `word`.
fn attached_tails(
    tok: &str,
    word: usize,
    unlisted_is_path: bool,
    mut unpeeled: bool,
    letter: impl Fn(char) -> Letter,
    tails: &mut Vec<Tail>,
    budget: &mut ComputeBudget,
) -> Result<(), Exhausted> {
    let mut behind = false;
    // the unlisted ASCII letters so far, and how many others there were
    let (mut seen, mut others) = (0u128, 0);
    for (n, (at, c)) in tok.char_indices().skip(1).enumerate() {
        if matches!(c, '/' | '=') {
            break;
        }
        budget.charge(1)?;
        unpeeled |= !c.is_ascii_alphanumeric() || n >= TAIL_MAX_LETTERS;
        // (`-kf=<path>` is read as any `key=value` word is)
        let from = at + c.len_utf8();
        let (value, path) = match letter(c) {
            Letter::NoValue => continue,
            Letter::Unlisted => {
                behind = true;
                // (the bit of a letter outside ASCII is 0)
                let bit = 1u128.checked_shl(c as u32).unwrap_or(0);
                others += usize::from(seen & bit == bit);
                if seen & bit == bit && others > TAIL_MAX_LETTERS {
                    continue;
                }
                seen |= bit;
                (false, unlisted_is_path)
            }
            Letter::Value { path } => (true, path),
        };
        if behind && from < tok.len() && (unpeeled || value && path) {
            vec_push_budgeted(tails, Tail { word, from, path }, budget)?;
        }
        if value {
            break;
        }
    }
    Ok(())
}

/// The readings of a search's words so far, as a set: bit `n` is there when
/// some reading left the search in state `n`, a sum of the five flags. An
/// unknown option splits a reading in two, and equal ones join again, so
/// there are at most 32.
#[derive(Clone, Copy, PartialEq, Eq)]
struct Readings(u32);

impl Readings {
    /// One operand. It is the pattern, unless an option gives one, even
    /// later (`rg src -e pat`).
    const OPERAND: u8 = 1;
    /// A second operand: a tree in any case.
    const OPERANDS: u8 = 2;
    /// An option gave the pattern, or none is needed (`--files`).
    const PATTERN: u8 = 4;
    /// `--` ended the options.
    const ENDED: u8 = 8;
    /// The next word is the value of the option before it.
    const VALUE: u8 = 16;

    const NONE: Self = Self(0);
    const START: Self = Self(1);

    /// The readings with `flag`, and those without.
    fn split(self, flag: u8) -> (Self, Self) {
        let with = self.only(|n| n & flag != 0);
        (with, Self(self.0 & !with.0))
    }

    /// The readings whose state `is` holds for.
    fn only(self, is: impl Fn(u8) -> bool) -> Self {
        let kept = (0..32u8).filter(|&n| self.0 & (1 << n) != 0 && is(n));
        Self(kept.fold(0, |bits, n| bits | 1 << n))
    }

    fn or(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    /// Every reading, moved to the state `to` gives for its own.
    fn map(self, to: impl Fn(u8) -> u8) -> Self {
        let there = (0..32u8).filter(|n| self.0 & (1 << n) != 0);
        Self(there.fold(0, |bits, n| bits | 1 << to(n)))
    }

    fn with(self, flag: u8) -> Self {
        self.map(|n| n | flag)
    }

    /// After a word that is an operand.
    fn after_operand(self) -> Self {
        self.map(|n| {
            n | if n & Self::OPERAND == 0 {
                Self::OPERAND
            } else {
                Self::OPERANDS
            }
        })
    }

    /// Whether the next operand is the pattern in some reading, as far as
    /// the words before it say.
    fn pattern_missing(self) -> bool {
        self.only(|n| n & (Self::OPERAND | Self::PATTERN) == 0) != Self::NONE
    }

    /// Whether some reading, of the whole line, names no tree.
    fn names_no_tree(self) -> bool {
        const BOTH: u8 = Readings::OPERAND | Readings::PATTERN;
        self.only(|n| n & Self::OPERANDS == 0 && n & BOTH != BOTH) != Self::NONE
    }
}

/// Reads a search again when `effects` hold a doubt about its words:
/// `None` when every option is known and in its place, or for another tool.
///
/// It is one pass over the words, linear in the line, that follows every
/// reading at once ([`Readings`]): an unknown option takes no value, the
/// rest of its word, or the next word. What any reading does is kept: a
/// filter, recursion, followed links.
pub(crate) fn read_search_in_doubt(
    unit: &CommandUnit,
    effects: &ToolEffects,
    budget: &mut ComputeBudget,
) -> Result<Option<SearchDoubt>, Exhausted> {
    // an unknown or misplaced option always leaves a reason
    let (true, false, Some(name)) = (
        effects.search_words,
        effects.unread.is_empty(),
        effects.tool_name,
    ) else {
        return Ok(None);
    };
    match lookup_tool_budgeted(name, budget)?.map(|s| s.kind) {
        Some(ToolRowKind::Search(row)) => search_in_doubt(unit, name, row, budget),
        // `git grep` always reads trees and has no filter: only its words
        // are in doubt, and the cwd is searched when they name no tree. (It
        // has `cwd_read_too` for an unknown option only.)
        _ if effects.cwd_read_too => Ok(Some(SearchDoubt {
            filters: [Vec::new(), Vec::new()],
            recursive: effects.reads_recursively,
            links: effects.links,
            may_name_no_tree: true,
            words: words_after_options(unit, effects, budget)?,
            tails: git_grep_tails(unit, effects, budget)?,
        })),
        _ => Ok(None),
    }
}

/// The values attached behind an unlisted letter in the words of a `git
/// grep`. Its list leaves out the options that name a file (`-f`, `-O`), so
/// the value of an unlisted letter is a path, as for `attached_values`. A
/// `--` ends nothing here: beside an unknown option it is an option's value
/// (`-e --`), or may be the unknown one's. `attached_values` doesn't read
/// what is behind it.
fn git_grep_tails(
    unit: &CommandUnit,
    effects: &ToolEffects,
    budget: &mut ComputeBudget,
) -> Result<Vec<Tail>, Exhausted> {
    let mut tails = Vec::new();
    let Some(GitSubModel::TreeReader(list)) = tools::lookup_git_sub(b"grep").map(|r| r.model)
    else {
        return Ok(tails);
    };
    let short = by_letter(list.len(), list.all().map(|o| (o.short, o.arg)), budget)?;
    let letter = |c| match short(c) {
        None => Letter::Unlisted,
        Some(OptArg::Bool | OptArg::Unread) => Letter::NoValue,
        Some(
            OptArg::Required(v)
            | OptArg::Optional(v)
            | OptArg::UnreadValue(v)
            | OptArg::UnreadOptional(v),
        ) => Letter::Value {
            path: options::value_access(v).is_some(),
        },
    };
    let mut ended = false;
    for (i, word) in unit.argv.iter().enumerate().skip(1) {
        let bytes = word.literal_bytes();
        budget.charge(1)?;
        ended |= bytes == b"--";
        if !bytes.starts_with(b"-")
            || bytes.starts_with(b"--")
            || effects.roles.get(i) == Some(&OperandRole::Command)
        {
            continue;
        }
        let Some(tok) = word_as_str_budgeted(word, budget)? else {
            continue;
        };
        attached_tails(tok, i, true, ended, letter, &mut tails, budget)?;
    }
    Ok(tails)
}

/// The words of a `git grep` in doubt that may be no path: an option, the
/// word after one, and the first operands, one of which may be the pattern.
fn words_after_options(
    unit: &CommandUnit,
    effects: &ToolEffects,
    budget: &mut ComputeBudget,
) -> Result<Vec<usize>, Exhausted> {
    budget.charge(unit.argv.len() as u64 + 1)?;
    let mut words = Vec::new();
    let (mut after_option, mut maybe_pattern) = (false, true);
    for (i, word) in unit.argv.iter().enumerate().skip(1) {
        let option = word.literal_bytes().starts_with(b"-");
        if effects.roles.get(i) != Some(&OperandRole::Command) {
            if option || after_option || maybe_pattern {
                vec_push_budgeted(&mut words, i, budget)?;
            }
            maybe_pattern &= option || after_option;
        }
        after_option = option;
    }
    Ok(words)
}

/// [`read_search_in_doubt`] for `rg` and the `grep` family.
fn search_in_doubt(
    unit: &CommandUnit,
    tool_name: &'static str,
    row: SearchRow,
    budget: &mut ComputeBudget,
) -> Result<Option<SearchDoubt>, Exhausted> {
    let argc = unit.argv.len();
    let mut recursive = matches!(row.recursive, SearchRecursion::Always);
    let mut links = row.links;
    let mut fold_case = false;
    // a case toggle in doubt: the filters are matched both ways, since a
    // class like `[!k]` matches less when it ignores the case
    let mut case_in_doubt = false;
    // an option was unknown, or stood after an operand
    let mut doubt = false;
    let mut operand_seen = false;
    let mut readings = Readings::START;
    // each filter's pattern: the word and where it starts in it, and
    // whether it was read in doubt
    let mut found: Vec<(tools::FilterSpec, usize, usize, bool)> = Vec::new();
    let mut words: Vec<usize> = Vec::new();
    let mut tails: Vec<Tail> = Vec::new();
    let flags = row.flags;
    let short = by_letter(flags.len(), flags.iter().map(|f| (f.short, f)), budget)?;

    for i in 1..argc {
        let bytes = unit.argv[i].literal_bytes();
        // the word, and a few passes over the 32 readings
        budget.charge(bytes.len() as u64 + 128)?;
        let (value, rest) = readings.split(Readings::VALUE);
        let (ended, open) = rest.split(Readings::ENDED);
        // `live`: the readings in which this word is an option
        let (operand, mut live) = if !bytes.starts_with(b"-") || bytes == b"-" {
            (rest, Readings::NONE)
        } else {
            (ended, open)
        };
        if value != Readings::NONE || live != Readings::NONE || operand.pattern_missing() {
            vec_push_budgeted(&mut words, i, budget)?;
        }
        readings = value
            .map(|n| n & !Readings::VALUE)
            .or(operand.after_operand());
        operand_seen |= operand != Readings::NONE;
        if live == Readings::NONE {
            continue;
        }
        // `classify_search`'s late flag, read here as GNU does
        doubt |= operand_seen && tool_name != "rg";
        if bytes == b"--" {
            readings = readings.or(live.with(Readings::ENDED));
            continue;
        }
        let Some(tok) = word_as_str_budgeted(&unit.argv[i], budget)? else {
            doubt = true;
            readings = readings.or(live).or(live.with(Readings::VALUE));
            continue;
        };
        // the known options of this word, one after the other: a long one,
        // or each letter of a cluster up to one that takes a value
        let long = tok.strip_prefix("--");
        if long.is_none() {
            let letter = |c| match short(c).map(|f| f.kind) {
                None => Letter::Unlisted,
                Some(FlagKind::Bool | FlagKind::Optional) => Letter::NoValue,
                Some(FlagKind::Value(role)) => Letter::Value {
                    path: !matches!(role, ValueRole::Pattern | ValueRole::Text),
                },
            };
            attached_tails(tok, i, false, false, letter, &mut tails, budget)?;
        }
        let mut letters = if long.is_some() { "" } else { &tok[1..] }.char_indices();
        loop {
            let (flag, value_at) = if let Some(rest) = long {
                let eq = rest.find('=');
                let flag =
                    flag_long_budgeted(row.flags, &rest[..eq.unwrap_or(rest.len())], budget)?;
                (flag, eq.map_or(tok.len(), |eq| 2 + eq + 1))
            } else if let Some((at, letter)) = letters.next() {
                budget.charge(1)?;
                (short(letter), 1 + at + letter.len_utf8())
            } else {
                break;
            };
            let attached = long.map_or(value_at < tok.len(), |l| l.contains('='));
            let Some(flag) = flag else {
                doubt = true;
                // no value, or the rest of the word
                readings = readings.or(live);
                if !attached {
                    readings = readings.or(live.with(Readings::VALUE));
                }
                if long.is_some() {
                    break;
                }
                // the letters after it may be options too
                continue;
            };
            let eff = flag.effects();
            recursive = toggle_after(eff.recursive, recursive, doubt);
            links.at_root = toggle_after(eff.follows_links_at_root, links.at_root, doubt);
            links.below_root = toggle_after(eff.follows_links_below_root, links.below_root, doubt);
            fold_case = toggle_after(eff.filter_case_insensitive, fold_case, doubt);
            case_in_doubt |= doubt && eff.filter_case_insensitive != tools::FlagToggle::Unchanged;
            if eff.provides_pattern {
                live = live.with(Readings::PATTERN);
            }
            if let FlagKind::Value(_) = flag.kind {
                let value = if attached {
                    Some((i, value_at))
                } else if i + 1 < argc {
                    live = live.with(Readings::VALUE);
                    Some((i + 1, 0))
                } else {
                    doubt = true;
                    None
                };
                if let (Some(spec), Some((word, from))) = (eff.filter, value) {
                    vec_push_budgeted(&mut found, (spec, word, from, doubt), budget)?;
                }
                break;
            }
            if long.is_some() {
                // a value on an option that takes none
                doubt |= attached && flag.kind == FlagKind::Bool;
                break;
            }
        }
        // an unknown long option or last letter is in already
        readings = readings.or(live);
    }
    if !doubt {
        return Ok(None);
    }

    let (mut names, mut patterns) = (Vec::new(), Vec::new());
    for (spec, word, from, in_doubt) in found {
        // one read before the doubt is among the effects, as it was read
        if !in_doubt && !case_in_doubt {
            continue;
        }
        let text = &unit.argv[word].literal_bytes()[from..];
        budget.charge(text.len() as u64 + 1)?;
        let list = if text.iter().any(|b| b"*?[{!\\".contains(b)) {
            &mut patterns
        } else {
            &mut names
        };
        let cases: &[bool] = match spec.case {
            FilterCase::AlwaysSensitive => &[false],
            FilterCase::AlwaysInsensitive => &[true],
            FilterCase::FollowGlobalToggle if case_in_doubt => &[false, true],
            FilterCase::FollowGlobalToggle if fold_case => &[true],
            FilterCase::FollowGlobalToggle => &[false],
        };
        for &case_insensitive in cases {
            let pattern = slice_word_budgeted(&unit.argv[word], from, budget)?;
            vec_push_budgeted(
                list,
                SearchFilter {
                    dialect: spec.dialect,
                    pattern,
                    case_insensitive,
                    argv_index: Some(word),
                },
                budget,
            )?;
        }
    }
    Ok(Some(SearchDoubt {
        filters: [names, patterns],
        recursive,
        links,
        may_name_no_tree: readings.names_no_tree(),
        words,
        tails,
    }))
}

// ---------------------------------------------------------------------------
// Kind 3b: NestedShell (`sh`, `bash`, `dash`; §4, §6)
// ---------------------------------------------------------------------------

fn classify_nested_shell(
    unit: &CommandUnit,
    shell_name: &'static str,
    row: NestedShellRow,
    effects: &mut ToolEffects,
    budget: &mut ComputeBudget,
) -> Result<(), Exhausted> {
    if row.script_pin == ProgramPin::FirstOperand
        && unit.argv.len() >= 2
        && let Some(arg0) = word_as_str_budgeted(&unit.argv[0], budget)?
        && let Some(arg1) = word_as_str_budgeted(&unit.argv[1], budget)?
        && !arg1.is_empty()
        && !arg1.starts_with('-')
    {
        effects.roles[1] = OperandRole::ProgramFile;
        effects.operand_access[1] = AccessMode::Read;
        let mut program_words = vec_with_exact_budgeted::<String>(2, budget)?;
        program_words.push(charge_str_clone(arg0, budget)?);
        program_words.push(charge_str_clone(arg1, budget)?);
        let mut unread_words = vec_with_exact_budgeted::<String>(2, budget)?;
        unread_words.push(charge_str_clone(arg0, budget)?);
        unread_words.push(charge_str_clone(arg1, budget)?);
        effects.code = CodeExecution::Program {
            program_operand: Some(1),
            program_words,
        };
        vec_push_budgeted(
            &mut effects.unread,
            UnreadReason::Program {
                program_words: unread_words,
            },
            budget,
        )?;
        return Ok(());
    }

    let shell = charge_str_clone(shell_name, budget)?;
    vec_push_budgeted(
        &mut effects.unread,
        UnreadReason::UnsupportedNestedShellForm { shell },
        budget,
    )?;
    Ok(())
}

// ---------------------------------------------------------------------------
// Kind 4: CodeRunner (§4, §6, §11 item 8, D-141)
// ---------------------------------------------------------------------------

fn classify_code_runner(
    unit: &CommandUnit,
    spec: &'static ToolSpec,
    row: CodeRunnerRow,
    effects: &mut ToolEffects,
    budget: &mut ComputeBudget,
) -> Result<(), Exhausted> {
    // Multi-subcommand code runners (`cargo`, `pipx`).
    if !row.subcommands.is_empty() {
        if unit.argv.len() >= 2
            && let Some(sub_str) = word_as_str_budgeted(&unit.argv[1], budget)?
            && let Some(sub) = lookup_subcommand_budgeted(spec, sub_str, budget)?
            && let SubcommandKind::CodeRunner(sub_row) = sub.kind
        {
            effects.subcommand = Some(sub.name);
            effects.roles[1] = OperandRole::Command;
            effects.operand_access[1] = AccessMode::Read;
            return classify_code_runner_leaf(
                unit,
                spec.name,
                Some(sub.name),
                sub_row,
                2,
                effects,
                budget,
            );
        }
        // Bare `cargo` / `pipx` or unlisted subcommand: plain Unread.
        let tool = charge_str_clone(spec.name, budget)?;
        effects.code = CodeExecution::Inline {
            code_operands: Vec::new(),
        };
        vec_push_budgeted(
            &mut effects.unread,
            UnreadReason::CodeRunnerInlineCode { tool },
            budget,
        )?;
        return Ok(());
    }

    classify_code_runner_leaf(unit, spec.name, None, row, 1, effects, budget)
}

fn classify_code_runner_leaf(
    unit: &CommandUnit,
    tool_name: &'static str,
    sub_name: Option<&'static str>,
    row: CodeRunnerRow,
    args_start: usize,
    effects: &mut ToolEffects,
    budget: &mut ComputeBudget,
) -> Result<(), Exhausted> {
    if let Some(pin_spec) = row.program_pin {
        match pin_spec.pin {
            ProgramPin::CommandAndSubcommand => {
                if let Some(sub) = sub_name
                    && unit.argv.len() >= 2
                    && let Some(w0) = word_as_str_budgeted(&unit.argv[0], budget)?
                    && let Some(w1) = word_as_str_budgeted(&unit.argv[1], budget)?
                {
                    let _ = sub;
                    let mut p1 = vec_with_exact_budgeted::<String>(2, budget)?;
                    p1.push(charge_str_clone(w0, budget)?);
                    p1.push(charge_str_clone(w1, budget)?);
                    let mut p2 = vec_with_exact_budgeted::<String>(2, budget)?;
                    p2.push(charge_str_clone(w0, budget)?);
                    p2.push(charge_str_clone(w1, budget)?);
                    effects.code = CodeExecution::Program {
                        program_operand: None,
                        program_words: p1,
                    };
                    vec_push_budgeted(
                        &mut effects.unread,
                        UnreadReason::Program { program_words: p2 },
                        budget,
                    )?;
                    return Ok(());
                }
            }
            ProgramPin::FirstOperand => {
                if unit.argv.len() > args_start
                    && let Some(first_op) = word_as_str_budgeted(&unit.argv[args_start], budget)?
                    && !first_op.is_empty()
                    && !first_op.starts_with('-')
                {
                    // Build exact program_words = argv[0..=args_start], retaining
                    // validated `&str` views so no word is rescanned without charge (§8).
                    let count = args_start + 1;
                    let mut views = vec_with_exact_budgeted::<&str>(count, budget)?;
                    let mut valid_utf8 = true;
                    for (k, w) in unit.argv[..count].iter().enumerate() {
                        let s = if k == args_start {
                            Some(first_op)
                        } else {
                            word_as_str_budgeted(w, budget)?
                        };
                        if let Some(s) = s {
                            views.push(s);
                        } else {
                            valid_utf8 = false;
                            break;
                        }
                    }
                    if valid_utf8 {
                        effects.roles[args_start] = OperandRole::ProgramFile;
                        effects.operand_access[args_start] = AccessMode::Read;
                        let mut p1 = vec_with_exact_budgeted::<String>(count, budget)?;
                        let mut p2 = vec_with_exact_budgeted::<String>(count, budget)?;
                        for &s in &views {
                            p1.push(charge_str_clone(s, budget)?);
                            p2.push(charge_str_clone(s, budget)?);
                        }
                        effects.code = CodeExecution::Program {
                            program_operand: Some(args_start),
                            program_words: p1,
                        };
                        vec_push_budgeted(
                            &mut effects.unread,
                            UnreadReason::Program { program_words: p2 },
                            budget,
                        )?;
                        return Ok(());
                    }
                }
            }
            ProgramPin::FlagValue => {
                // `awk`/`gawk`/`mawk` `-f FILE` / `--file FILE`:
                // Pin ONLY when `argv[args_start]` is an exact listed pin flag,
                // `argv[args_start + 1]` is a non-empty, non-`-` program file,
                // and no second pin flag or inline-code flag (`-e`, `--source`,
                // `--eval`) appears before `--`.
                if unit.argv.len() > args_start + 1
                    && let Some(flag_tok) = word_as_str_budgeted(&unit.argv[args_start], budget)?
                    && pin_spec.flags.contains(&flag_tok)
                    && let Some(prog_tok) =
                        word_as_str_budgeted(&unit.argv[args_start + 1], budget)?
                    && !prog_tok.is_empty()
                    && !prog_tok.starts_with('-')
                    && !has_competing_awk_code_flags(
                        &unit.argv[args_start + 2..],
                        pin_spec.flags,
                        budget,
                    )?
                    && let Some(w0) = word_as_str_budgeted(&unit.argv[0], budget)?
                {
                    effects.roles[args_start] = OperandRole::Flag;
                    effects.operand_access[args_start] = AccessMode::Read;
                    effects.roles[args_start + 1] = OperandRole::ProgramFile;
                    effects.operand_access[args_start + 1] = AccessMode::Read;
                    let mut p1 = vec_with_exact_budgeted::<String>(3, budget)?;
                    p1.push(charge_str_clone(w0, budget)?);
                    p1.push(charge_str_clone(flag_tok, budget)?);
                    p1.push(charge_str_clone(prog_tok, budget)?);
                    let mut p2 = vec_with_exact_budgeted::<String>(3, budget)?;
                    p2.push(charge_str_clone(w0, budget)?);
                    p2.push(charge_str_clone(flag_tok, budget)?);
                    p2.push(charge_str_clone(prog_tok, budget)?);
                    effects.code = CodeExecution::Program {
                        program_operand: Some(args_start + 1),
                        program_words: p1,
                    };
                    vec_push_budgeted(
                        &mut effects.unread,
                        UnreadReason::Program { program_words: p2 },
                        budget,
                    )?;
                    return Ok(());
                }
            }
        }
    }

    // Inline code (not pinned): record candidate inline-code operand indices
    // without consuming any word as an option's value (D-156).
    let mut code_operands = Vec::new();
    match row.inline_code {
        InlineCodeSpec::None => {}
        InlineCodeSpec::Flags(inline_flags) => {
            let mut prev_may_consume_next = false;
            let mut i = args_start;
            while i < unit.argv.len() {
                let Some(tok) = word_as_str_budgeted(&unit.argv[i], budget)? else {
                    let raw = unit.argv[i].literal_bytes();
                    budget.charge(1)?;
                    prev_may_consume_next = raw.starts_with(b"-") && raw != b"-";
                    i += 1;
                    continue;
                };
                if tok == "--" {
                    if !prev_may_consume_next {
                        break;
                    }
                    prev_may_consume_next = false;
                    i += 1;
                    continue;
                }
                if !tok.starts_with('-') || tok == "-" {
                    prev_may_consume_next = false;
                    i += 1;
                    continue;
                }
                if let Some(attached) = match_inline_flag_no_arity(tok, inline_flags, budget)? {
                    let target_idx = if attached {
                        Some(i)
                    } else if i + 1 < unit.argv.len() {
                        Some(i + 1)
                    } else {
                        None
                    };
                    if let Some(op_idx) = target_idx
                        && code_operands.last() != Some(&op_idx)
                    {
                        vec_push_budgeted(&mut code_operands, op_idx, budget)?;
                    }
                }
                prev_may_consume_next = !(tok.starts_with("--") && tok.contains('='));
                i += 1;
            }
        }
        InlineCodeSpec::Operand(pos_idx) => {
            let mut pos = 0usize;
            let mut dd = false;
            for (idx, word) in unit.argv.iter().enumerate().skip(args_start) {
                let b = word.literal_bytes();
                budget.charge(b.len().max(1) as u64)?;
                if !dd && b == b"--" {
                    dd = true;
                    continue;
                }
                if !dd && b.starts_with(b"-") && b != b"-" {
                    continue;
                }
                if pos == pos_idx {
                    vec_push_budgeted(&mut code_operands, idx, budget)?;
                    break;
                }
                pos += 1;
            }
        }
        InlineCodeSpec::OperandsFrom(start_op) => {
            let first = args_start.saturating_add(start_op);
            if first < unit.argv.len() {
                let count = unit.argv.len() - first;
                code_operands = vec_with_exact_budgeted::<usize>(count, budget)?;
                budget.charge(count as u64)?;
                for idx in first..unit.argv.len() {
                    code_operands.push(idx);
                }
            }
        }
    }

    effects.code = CodeExecution::Inline { code_operands };
    let tool = match sub_name {
        Some(sub) => charge_str_join2(tool_name, " ", sub, budget)?,
        None => charge_str_clone(tool_name, budget)?,
    };
    vec_push_budgeted(
        &mut effects.unread,
        UnreadReason::CodeRunnerInlineCode { tool },
        budget,
    )?;
    Ok(())
}

/// Returns `Ok(Some(attached))` if `tok` matches any flag in `inline_flags`
/// (`--eval`, `--eval=X`, `-c`, `-Ic`, `-cX`) without modelling short-option
/// arities (D-156): any letter of a short-option cluster matching an inline
/// flag fires.
fn match_inline_flag_no_arity(
    tok: &str,
    inline_flags: &[&str],
    budget: &mut ComputeBudget,
) -> Result<Option<bool>, Exhausted> {
    budget.charge((inline_flags.len().max(1) as u64).saturating_mul(tok.len().max(1) as u64))?;
    if let Some(rest) = tok.strip_prefix("--") {
        let (name, has_eq) = match rest.split_once('=') {
            Some((n, _)) => (n, true),
            None => (rest, false),
        };
        for &f in inline_flags {
            if let Some(fl) = f.strip_prefix("--")
                && name == fl
            {
                return Ok(Some(has_eq));
            }
        }
        return Ok(None);
    }
    if let Some(cluster) = tok.strip_prefix('-')
        && !cluster.is_empty()
    {
        for (byte_off, ch) in cluster.char_indices() {
            let at_end = byte_off + ch.len_utf8() >= cluster.len();
            for &f in inline_flags {
                if f.len() == 2 && !f.starts_with("--") && f.chars().nth(1) == Some(ch) {
                    return Ok(Some(!at_end));
                }
            }
        }
    }
    Ok(None)
}

/// Extra long-option forms that can supply code to `awk`/`gawk`/`mawk` beyond
/// `pin_flags` (`-f`/`--file`): `--source`, `--eval`, `--exec`, `--include`,
/// `--load` (D-156).
const AWK_EXTRA_CODE_LONG_FLAGS: &[&str] = &["--source", "--eval", "--exec", "--include", "--load"];

/// Short-option letters that can supply code to `awk`/`gawk`/`mawk` beyond
/// `pin_flags` (`-f`): `-e` (inline source), `-E` (gawk exec file), `-i` (gawk
/// include library), `-l` (gawk load extension), `-W` (gawk/mawk `-Wsource=…`
/// and implementation options; D-156).
const AWK_EXTRA_CODE_SHORT_FLAGS: &[char] = &['e', 'E', 'i', 'l', 'W'];

fn awk_tok_supplies_code(tok: &str, pin_flags: &[&str]) -> bool {
    if let Some(rest) = tok.strip_prefix("--") {
        let name = rest.split('=').next().unwrap_or(rest);
        if name.is_empty() {
            return false;
        }
        return tools::is_forbidden_flag(pin_flags, tok)
            || tools::is_forbidden_flag(AWK_EXTRA_CODE_LONG_FLAGS, tok);
    }

    if let Some(cluster) = tok.strip_prefix('-')
        && !cluster.is_empty()
    {
        return cluster.chars().any(|ch| {
            AWK_EXTRA_CODE_SHORT_FLAGS.contains(&ch)
                || pin_flags
                    .iter()
                    .any(|&f| f.len() == 2 && !f.starts_with("--") && f.chars().nth(1) == Some(ch))
        });
    }

    false
}

/// Checks whether trailing args after `awk`/`gawk`/`mawk -f PROG` contain any
/// form that could supply additional code (`-f`, `-e`, `-E`, `-i`, `-l`,
/// `-W…`, `--file`, `--source`, `--eval`, `--exec`, `--include`, `--load`)
/// without consuming any word as an option's value (D-156).
fn has_competing_awk_code_flags(
    rest: &[Word],
    pin_flags: &[&str],
    budget: &mut ComputeBudget,
) -> Result<bool, Exhausted> {
    let mut prev_may_consume_next = false;
    for word in rest {
        let Some(tok) = word_as_str_budgeted(word, budget)? else {
            let raw = word.literal_bytes();
            budget.charge(1)?;
            if raw.starts_with(b"-") && raw != b"-" {
                // Non-UTF-8 dash-prefixed token could supply code (`-e\xff`, `-Wsource=\xff`).
                return Ok(true);
            }
            prev_may_consume_next = false;
            continue;
        };
        if tok == "--" {
            if !prev_may_consume_next {
                break;
            }
            prev_may_consume_next = false;
            continue;
        }
        if !tok.starts_with('-') || tok == "-" {
            prev_may_consume_next = false;
            continue;
        }
        let flag_count = pin_flags.len() + AWK_EXTRA_CODE_LONG_FLAGS.len();
        budget.charge((flag_count.max(1) as u64).saturating_mul(tok.len().max(1) as u64))?;
        if awk_tok_supplies_code(tok, pin_flags) {
            return Ok(true);
        }
        prev_may_consume_next = !(tok.starts_with("--") && tok.contains('='));
    }
    Ok(false)
}

/// Pure `awk`/`gawk`/`mawk -f` competing-code check shared with
/// `validate_rule_matcher` (§7, D-156). Never consumes a word as an option's
/// value.
pub(super) fn has_competing_awk_code_flags_pure(rest: &[String], pin_flags: &[&str]) -> bool {
    let mut prev_may_consume_next = false;
    for arg in rest {
        let tok = arg.as_str();
        if tok == "--" {
            if !prev_may_consume_next {
                break;
            }
            prev_may_consume_next = false;
            continue;
        }
        if !tok.starts_with('-') || tok == "-" {
            prev_may_consume_next = false;
            continue;
        }
        if awk_tok_supplies_code(tok, pin_flags) {
            return true;
        }
        prev_may_consume_next = !(tok.starts_with("--") && tok.contains('='));
    }
    false
}

/// Returns `true` iff `name` is one of `sed`'s pure zero-argument long options
/// that never consumes a separate word and never supplies code.
pub(super) fn is_sed_safe_bool_long(name: &str) -> bool {
    matches!(
        name,
        "quiet"
            | "silent"
            | "regexp-extended"
            | "separate"
            | "unbuffered"
            | "null-data"
            | "posix"
            | "sandbox"
    )
}

/// Returns `true` iff `ch` is one of `sed`'s pure zero-argument short options
/// that never consumes a value and never supplies code.
pub(super) fn is_sed_safe_bool_short(ch: char) -> bool {
    matches!(ch, 'n' | 'E' | 'r' | 's' | 'u' | 'z')
}

/// Checks whether `tok` is a competing or unmodeled flag after `sed -f PROG`.
/// Never consumes a word as an option's value and never breaks early on
/// short-option clusters (`-i`, `-i.ref`, `-l`, `-l80`, `--line-length`,
/// `--in-place`, `-e`, `-f`, etc. all return `true`; D-156).
fn sed_trailing_flag_is_competing(tok: &str) -> bool {
    if let Some(long_rest) = tok.strip_prefix("--") {
        let (name, has_eq) = match long_rest.split_once('=') {
            Some((n, _)) => (n, true),
            None => (long_rest, false),
        };
        if has_eq || name.is_empty() {
            return true;
        }
        return !is_sed_safe_bool_long(name);
    }
    if let Some(cluster) = tok.strip_prefix('-')
        && !cluster.is_empty()
    {
        return !cluster.chars().all(is_sed_safe_bool_short);
    }
    false
}

/// Budgeted `sed -f` competing/unsafe-flag check (§6, §8, D-156).
fn has_competing_sed_flags_budgeted(
    rest: &[Word],
    budget: &mut ComputeBudget,
) -> Result<bool, Exhausted> {
    for word in rest {
        let Some(tok) = word_as_str_budgeted(word, budget)? else {
            let raw = word.literal_bytes();
            budget.charge(1)?;
            if raw.starts_with(b"-") && raw != b"-" {
                return Ok(true);
            }
            continue;
        };
        if tok == "--" {
            // Only pure boolean flags can survive earlier iterations, so
            // nothing before `--` could consume `--`.
            break;
        }
        if !tok.starts_with('-') || tok == "-" {
            continue;
        }
        budget.charge(tok.len().max(1) as u64)?;
        if sed_trailing_flag_is_competing(tok) {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Pure `sed -f` competing/unsafe-flag check shared with
/// `validate_rule_matcher` (§7, D-156).
pub(super) fn has_competing_sed_flags_pure(rest: &[String]) -> bool {
    for arg in rest {
        let tok = arg.as_str();
        if tok == "--" {
            break;
        }
        if !tok.starts_with('-') || tok == "-" {
            continue;
        }
        if sed_trailing_flag_is_competing(tok) {
            return true;
        }
    }
    false
}

// ---------------------------------------------------------------------------
// Kind 5: ConditionalRunner (`find`, `git`, `sed`; §6, D-141, D-156)
// ---------------------------------------------------------------------------

#[allow(clippy::too_many_arguments)]
fn classify_conditional_runner(
    unit: &CommandUnit,
    spec: &'static ToolSpec,
    row: ConditionalRunnerRow,
    home_guards_ok: bool,
    redirect_writes: bool,
    effects: &mut ToolEffects,
    budget: &mut ComputeBudget,
) -> Result<(), Exhausted> {
    // Subcommand-bearing conditional runner (`git`).
    if !row.subcommands.is_empty() {
        classify_git(
            unit,
            spec,
            row,
            home_guards_ok,
            redirect_writes,
            effects,
            budget,
        )?;
        // D-230's git lists, base-folder options, `--output`, and `git diff`
        // of trees (M1 gate round 2, Neon findings 1 and 3; M1-59 round 2).
        return trees::apply_git(unit, effects, budget);
    }

    // Script-command / program-file conditional runner (`sed`).
    let has_script_trigger = row
        .triggers
        .iter()
        .any(|t| matches!(t, RunnerTrigger::ScriptCommands(_)));
    if has_script_trigger {
        return classify_sed(unit, spec.name, row, effects, budget);
    }

    // Flag-trigger conditional runner (`find`): scan every word without
    // consuming any word as a primary's value (D-156).
    for arg in &unit.argv[1..] {
        let Some(tok) = word_as_str_budgeted(arg, budget)? else {
            continue;
        };
        for &trigger in row.triggers {
            if let RunnerTrigger::Flag(f) = trigger {
                budget.charge(tok.len().max(1) as u64)?;
                if tok == f {
                    let tool = charge_str_clone(spec.name, budget)?;
                    effects.code = CodeExecution::Inline {
                        code_operands: Vec::new(),
                    };
                    vec_push_budgeted(
                        &mut effects.unread,
                        UnreadReason::CodeRunnerInlineCode { tool },
                        budget,
                    )?;
                    return Ok(());
                }
            }
        }
    }

    // No trigger fired: unknown-tool treatment (possible writer, every word
    // Path/ReadWrite, never Home-eligible), with D-233's closed list of
    // primaries.
    trees::apply_find(unit, effects, budget)
}

/// Applies `GIT_TRIGGERS`, `GIT_SUBCOMMANDS`, and `cat-file` CR-12 name
/// selection without modelling global or subcommand flag arities and without
/// consuming any word as an option's value (D-156).
#[allow(clippy::too_many_arguments)]
fn classify_git(
    unit: &CommandUnit,
    spec: &'static ToolSpec,
    row: ConditionalRunnerRow,
    home_guards_ok: bool,
    redirect_writes: bool,
    effects: &mut ToolEffects,
    budget: &mut ComputeBudget,
) -> Result<(), Exhausted> {
    if unit.argv.len() < 2 {
        return Ok(());
    }

    let first_arg = word_as_str_budgeted(&unit.argv[1], budget)?;

    // Case 1: No leading global options (`argv[1]` does not start with `-`).
    // `argv[1]` is unambiguously the git subcommand.
    if let Some(sname) = first_arg
        && !sname.starts_with('-')
    {
        let mut triggered_tool: Option<String> = None;
        let sub_args = &unit.argv[2..];

        for &trigger in row.triggers {
            match trigger {
                RunnerTrigger::Subcommand(target_sub) => {
                    budget.charge(sname.len().max(1) as u64)?;
                    if sname == target_sub && triggered_tool.is_none() {
                        triggered_tool =
                            Some(charge_str_join2(spec.name, " ", target_sub, budget)?);
                    }
                }
                RunnerTrigger::SubcommandWithSubarg { subcommand, subarg } => {
                    budget.charge(sname.len().max(1) as u64)?;
                    if sname == subcommand
                        && triggered_tool.is_none()
                        && git_subcommand_has_subarg_trigger_budgeted(sub_args, subarg, budget)?
                    {
                        triggered_tool =
                            Some(charge_str_join2(spec.name, " ", subcommand, budget)?);
                    }
                }
                RunnerTrigger::SubcommandWithFlag { subcommand, flag } => {
                    budget.charge(sname.len().max(1) as u64)?;
                    if sname == subcommand
                        && triggered_tool.is_none()
                        && git_subcommand_has_flag_trigger_budgeted(sub_args, flag, budget)?
                    {
                        triggered_tool =
                            Some(charge_str_join2(spec.name, " ", subcommand, budget)?);
                    }
                }
                RunnerTrigger::Flag(_)
                | RunnerTrigger::ScriptCommands(_)
                | RunnerTrigger::ProgramFileFlag { .. } => {}
            }
        }

        if let Some(sub) = lookup_subcommand_budgeted(spec, sname, budget)? {
            effects.subcommand = Some(sub.name);
            effects.roles[1] = OperandRole::Command;
            effects.operand_access[1] = AccessMode::Read;
            match sub.kind {
                SubcommandKind::HomeReadOnly(sub_row) => {
                    let sub_home_guards = home_guards_ok && triggered_tool.is_none();
                    classify_home_readonly(
                        unit,
                        sub.name,
                        sub_row,
                        2,
                        sub_home_guards,
                        redirect_writes,
                        effects,
                        budget,
                    )?;
                }
                SubcommandKind::DerivedDestinationWriter(sub_row) => {
                    let tool_label = charge_str_join2(spec.name, " ", sub.name, budget)?;
                    classify_derived_destination_writer_label(
                        unit,
                        spec.name,
                        &tool_label,
                        sub_row,
                        2,
                        effects,
                        budget,
                    )?;
                }
                SubcommandKind::CodeRunner(sub_row) => {
                    classify_code_runner_leaf(
                        unit,
                        spec.name,
                        Some(sub.name),
                        sub_row,
                        2,
                        effects,
                        budget,
                    )?;
                }
            }
        } else if sname == "cat-file" {
            effects.subcommand = Some("cat-file");
            effects.roles[1] = OperandRole::Command;
            effects.operand_access[1] = AccessMode::Read;
            effects.git_selects_by_name = true;
        }

        if let Some(tool) = triggered_tool {
            effects.writes = true;
            effects.home_readonly_eligible = false;
            effects.code = CodeExecution::Inline {
                code_operands: Vec::new(),
            };
            vec_push_budgeted(
                &mut effects.unread,
                UnreadReason::CodeRunnerInlineCode { tool },
                budget,
            )?;
        }
        return Ok(());
    }

    // Case 2: Leading global option(s) before the subcommand (`argv[1]` starts
    // with `-` or is non-UTF-8). Without global-option arities (D-156), never
    // consume any word as an option value; inspect every word in one linear
    // pass (§8) for global triggers, candidate subcommand triggers, derived
    // destination subcommands, and CR-12 name-selecting subcommands.
    let mut seen_trigger_sub = vec_with_exact_budgeted::<bool>(row.triggers.len(), budget)?;
    budget.charge(row.triggers.len().max(1) as u64)?;
    seen_trigger_sub.resize(row.triggers.len(), false);

    let mut triggered_tool: Option<String> = None;
    let mut derived_hit: Option<(&'static str, DerivedDestinationWriterRow)> = None;
    // (subcommand_name, git_selects_by_name, priority: 2 = selects_by_name, 1 = wildcard_pathspec, 0 = other)
    let mut best_subcmd: Option<(&'static str, bool, u8)> = None;

    for word in &unit.argv[1..] {
        let Some(tok) = word_as_str_budgeted(word, budget)? else {
            let raw = word.literal_bytes();
            budget.charge(
                (row.triggers.len().max(1) as u64).saturating_mul(raw.len().max(1) as u64),
            )?;
            if raw.starts_with(b"-") && raw != b"-" && triggered_tool.is_none() {
                for (t_idx, &trigger) in row.triggers.iter().enumerate() {
                    match trigger {
                        RunnerTrigger::Flag(f) if matches_flag_trigger_raw(raw, f) => {
                            triggered_tool = Some(charge_str_clone(spec.name, budget)?);
                            break;
                        }
                        RunnerTrigger::SubcommandWithFlag { subcommand, flag }
                            if seen_trigger_sub[t_idx] && matches_flag_trigger_raw(raw, flag) =>
                        {
                            triggered_tool =
                                Some(charge_str_join2(spec.name, " ", subcommand, budget)?);
                            break;
                        }
                        _ => {}
                    }
                }
            }
            continue;
        };

        budget
            .charge((row.triggers.len().max(1) as u64).saturating_mul(tok.len().max(1) as u64))?;

        if tok.starts_with('-') && tok != "-" {
            // Check global triggers (`-c`, `--config-env`, `--exec-path`) and
            // flag triggers for any candidate subcommand already seen.
            if triggered_tool.is_none() {
                for (t_idx, &trigger) in row.triggers.iter().enumerate() {
                    match trigger {
                        RunnerTrigger::Flag(f) if matches_git_flag_pure(tok, f) => {
                            triggered_tool = Some(charge_str_clone(spec.name, budget)?);
                            break;
                        }
                        RunnerTrigger::SubcommandWithFlag { subcommand, flag }
                            if seen_trigger_sub[t_idx] && matches_git_flag_pure(tok, flag) =>
                        {
                            triggered_tool =
                                Some(charge_str_join2(spec.name, " ", subcommand, budget)?);
                            break;
                        }
                        _ => {}
                    }
                }
            }
            continue;
        }

        // Non-flag word: could be a subarg of an earlier candidate subcommand,
        // or could itself be the git subcommand.
        for (t_idx, &trigger) in row.triggers.iter().enumerate() {
            match trigger {
                RunnerTrigger::Subcommand(target_sub) => {
                    if tok == target_sub && triggered_tool.is_none() {
                        triggered_tool =
                            Some(charge_str_join2(spec.name, " ", target_sub, budget)?);
                    }
                }
                RunnerTrigger::SubcommandWithSubarg { subcommand, subarg } => {
                    if seen_trigger_sub[t_idx] && tok == subarg && triggered_tool.is_none() {
                        triggered_tool =
                            Some(charge_str_join2(spec.name, " ", subcommand, budget)?);
                    }
                    if tok == subcommand {
                        seen_trigger_sub[t_idx] = true;
                    }
                }
                RunnerTrigger::SubcommandWithFlag { subcommand, .. } => {
                    if tok == subcommand {
                        seen_trigger_sub[t_idx] = true;
                    }
                }
                RunnerTrigger::Flag(_)
                | RunnerTrigger::ScriptCommands(_)
                | RunnerTrigger::ProgramFileFlag { .. } => {}
            }
        }

        if let Some(sub) = lookup_subcommand_budgeted(spec, tok, budget)? {
            match sub.kind {
                SubcommandKind::HomeReadOnly(sub_row) => {
                    let prio = if sub_row.git_selects_by_name {
                        2
                    } else if sub_row.git_wildcard_pathspec {
                        1
                    } else {
                        0
                    };
                    let prefer = best_subcmd.is_none_or(|(_, _, prev_prio)| prio > prev_prio);
                    if prefer {
                        best_subcmd = Some((sub.name, sub_row.git_selects_by_name, prio));
                    }
                }
                SubcommandKind::DerivedDestinationWriter(sub_row) => {
                    if derived_hit.is_none() {
                        derived_hit = Some((sub.name, sub_row));
                    }
                }
                SubcommandKind::CodeRunner(_) => {}
            }
        } else if tok == "cat-file" {
            let prefer = best_subcmd.is_none_or(|(_, _, prev_prio)| 2 > prev_prio);
            if prefer {
                best_subcmd = Some(("cat-file", true, 2));
            }
        }
    }

    // With leading global options, `home_readonly_eligible` stays `false` and
    // `writes` stays `true` (possible writer, since the true subcommand could
    // be an unmodeled writer). Keep every operand `Path`/`ReadWrite`.
    if let Some((sub_name, selects, _)) = best_subcmd {
        effects.subcommand = Some(sub_name);
        effects.git_selects_by_name = selects;
    }

    if let Some((sub_name, sub_row)) = derived_hit {
        if effects.subcommand.is_none() {
            effects.subcommand = Some(sub_name);
        }
        let tool_label = charge_str_join2(spec.name, " ", sub_name, budget)?;
        classify_derived_destination_writer_label(
            unit,
            spec.name,
            &tool_label,
            sub_row,
            1,
            effects,
            budget,
        )?;
    }

    if let Some(tool) = triggered_tool {
        effects.writes = true;
        effects.home_readonly_eligible = false;
        effects.code = CodeExecution::Inline {
            code_operands: Vec::new(),
        };
        vec_push_budgeted(
            &mut effects.unread,
            UnreadReason::CodeRunnerInlineCode { tool },
            budget,
        )?;
    }

    Ok(())
}

/// Matches a Git flag trigger (`-c`, `-x`, `--config-env`, `--exec-path`,
/// `--exec`, `--tool-cmd`, `--ext-diff`, `--receive-pack`) against one token
/// without modelling short-option arities (D-156):
/// - short trigger `-c`/`-x` matches any letter in a short-option cluster;
/// - long trigger `--name` matches exact `--name`/`--name=val` and unambiguous
///   abbreviations of `>= 2` chars after `--` (excluding `--tool` for
///   `--tool-cmd`, since `--tool` is a distinct option).
pub(super) fn matches_git_flag_pure(tok: &str, trigger: &str) -> bool {
    if let Some(long) = trigger.strip_prefix("--") {
        let Some(rest) = tok.strip_prefix("--") else {
            return false;
        };
        let name = rest.split('=').next().unwrap_or(rest);
        if name == long {
            return true;
        }
        return name.len() >= 2
            && long.starts_with(name)
            && !(long == "tool-cmd" && name == "tool");
    }
    if trigger.len() == 2
        && trigger.starts_with('-')
        && let Some(ch) = trigger.chars().nth(1)
        && let Some(cluster) = tok.strip_prefix('-')
        && !cluster.is_empty()
        && !tok.starts_with("--")
    {
        return cluster.contains(ch);
    }
    tok == trigger
}

/// Raw-byte fallback for matching an ASCII flag trigger against a non-UTF-8
/// dash-prefixed token.
fn matches_flag_trigger_raw(raw: &[u8], trigger: &str) -> bool {
    if let Some(long) = trigger.strip_prefix("--") {
        let Some(rest) = raw.strip_prefix(b"--") else {
            return false;
        };
        let name = rest.split(|&b| b == b'=').next().unwrap_or(rest);
        let lb = long.as_bytes();
        if name == lb {
            return true;
        }
        return name.len() >= 2 && lb.starts_with(name) && !(lb == b"tool-cmd" && name == b"tool");
    }
    if trigger.len() == 2
        && trigger.starts_with('-')
        && let Some(b) = trigger.as_bytes().get(1)
        && let Some(cluster) = raw.strip_prefix(b"-")
        && !cluster.is_empty()
        && !raw.starts_with(b"--")
    {
        return cluster.contains(b);
    }
    raw == trigger.as_bytes()
}

/// Pure subcommand flag-trigger scan used by `validate_rule_matcher` (§7,
/// D-156). Never consumes a word as an option's value; honors `--` only when
/// no preceding flag could have consumed `--`.
pub(super) fn git_subcommand_has_flag_trigger_pure(args: &[String], trigger: &str) -> bool {
    let mut prev_may_consume_next = false;
    for arg in args {
        let tok = arg.as_str();
        if tok == "--" {
            if !prev_may_consume_next {
                break;
            }
            prev_may_consume_next = false;
            continue;
        }
        if !tok.starts_with('-') || tok == "-" {
            prev_may_consume_next = false;
            continue;
        }
        if matches_git_flag_pure(tok, trigger) {
            return true;
        }
        prev_may_consume_next = !(tok.starts_with("--") && tok.contains('='));
    }
    false
}

/// Pure subcommand subarg-trigger scan (`git bisect run`, `git submodule
/// foreach`) used by `validate_rule_matcher` (§7, D-156). Never consumes a
/// word as an option's value.
pub(super) fn git_subcommand_has_subarg_trigger_pure(args: &[String], subarg: &str) -> bool {
    let mut prev_may_consume_next = false;
    for arg in args {
        let tok = arg.as_str();
        if tok == "--" {
            if !prev_may_consume_next {
                break;
            }
            prev_may_consume_next = false;
            continue;
        }
        if tok.starts_with('-') && tok != "-" {
            prev_may_consume_next = !(tok.starts_with("--") && tok.contains('='));
            continue;
        }
        prev_may_consume_next = false;
        if tok == subarg {
            return true;
        }
    }
    false
}

/// Budgeted subcommand subarg-trigger scan (`git bisect run`, `git submodule
/// foreach`) used by `classify_git` (§6, §8, D-156).
fn git_subcommand_has_subarg_trigger_budgeted(
    args: &[Word],
    subarg: &str,
    budget: &mut ComputeBudget,
) -> Result<bool, Exhausted> {
    let mut prev_may_consume_next = false;
    for arg in args {
        let Some(tok) = word_as_str_budgeted(arg, budget)? else {
            let raw = arg.literal_bytes();
            budget.charge(1)?;
            prev_may_consume_next = raw.starts_with(b"-") && raw != b"-";
            continue;
        };
        if tok == "--" {
            if !prev_may_consume_next {
                break;
            }
            prev_may_consume_next = false;
            continue;
        }
        if tok.starts_with('-') && tok != "-" {
            prev_may_consume_next = !(tok.starts_with("--") && tok.contains('='));
            continue;
        }
        prev_may_consume_next = false;
        budget.charge(tok.len().max(1) as u64)?;
        if tok == subarg {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Budgeted subcommand flag-trigger scan used by `classify_git` (§6, §8,
/// D-156). Never consumes a word as an option's value.
fn git_subcommand_has_flag_trigger_budgeted(
    args: &[Word],
    trigger: &str,
    budget: &mut ComputeBudget,
) -> Result<bool, Exhausted> {
    let mut prev_may_consume_next = false;
    for arg in args {
        let Some(tok) = word_as_str_budgeted(arg, budget)? else {
            let raw = arg.literal_bytes();
            budget.charge(raw.len().max(1) as u64)?;
            if raw.starts_with(b"-") && raw != b"-" {
                if matches_flag_trigger_raw(raw, trigger) {
                    return Ok(true);
                }
                prev_may_consume_next = !(raw.starts_with(b"--") && raw.contains(&b'='));
            } else {
                prev_may_consume_next = false;
            }
            continue;
        };
        if tok == "--" {
            if !prev_may_consume_next {
                break;
            }
            prev_may_consume_next = false;
            continue;
        }
        if !tok.starts_with('-') || tok == "-" {
            prev_may_consume_next = false;
            continue;
        }
        budget.charge(tok.len().max(1) as u64)?;
        if matches_git_flag_pure(tok, trigger) {
            return Ok(true);
        }
        prev_may_consume_next = !(tok.starts_with("--") && tok.contains('='));
    }
    Ok(false)
}

/// Classifies `sed` against `SED_TRIGGERS` (`ScriptCommands(&['e', 'w', 'r'])`
/// and `ProgramFileFlag` `-f`/`--file`) without modelling option arities
/// outside the frozen table and without skipping any word as an option's value
/// (D-156).
fn classify_sed(
    unit: &CommandUnit,
    tool_name: &'static str,
    row: ConditionalRunnerRow,
    effects: &mut ToolEffects,
    budget: &mut ComputeBudget,
) -> Result<(), Exhausted> {
    let trigger_cmds: &'static [char] = row
        .triggers
        .iter()
        .find_map(|t| match t {
            RunnerTrigger::ScriptCommands(cs) => Some(*cs),
            _ => None,
        })
        .unwrap_or(&['e', 'w', 'r']);

    // 1. Pinned program file (`sed -f PROG` / `sed --file PROG` at argv[1..=2],
    //    matching `ProgramPin::FlagValue` in frozen `tools.rs` and §7).
    if unit.argv.len() >= 2
        && let Some(w1) = word_as_str_budgeted(&unit.argv[1], budget)?
        && (w1 == "-f" || w1 == "--file")
    {
        if unit.argv.len() >= 3
            && let Some(w0) = word_as_str_budgeted(&unit.argv[0], budget)?
            && let Some(w2) = word_as_str_budgeted(&unit.argv[2], budget)?
            && !w2.is_empty()
            && !w2.starts_with('-')
            && !has_competing_sed_flags_budgeted(&unit.argv[3..], budget)?
        {
            effects.roles[1] = OperandRole::Flag;
            effects.operand_access[1] = AccessMode::Read;
            effects.roles[2] = OperandRole::ProgramFile;
            effects.operand_access[2] = AccessMode::Read;
            let mut p1 = vec_with_exact_budgeted::<String>(3, budget)?;
            p1.push(charge_str_clone(w0, budget)?);
            p1.push(charge_str_clone(w1, budget)?);
            p1.push(charge_str_clone(w2, budget)?);
            let mut p2 = vec_with_exact_budgeted::<String>(3, budget)?;
            p2.push(charge_str_clone(w0, budget)?);
            p2.push(charge_str_clone(w1, budget)?);
            p2.push(charge_str_clone(w2, budget)?);
            effects.code = CodeExecution::Program {
                program_operand: Some(2),
                program_words: p1,
            };
            vec_push_budgeted(
                &mut effects.unread,
                UnreadReason::Program { program_words: p2 },
                budget,
            )?;
            return Ok(());
        }
        let tool = charge_str_clone(tool_name, budget)?;
        effects.code = CodeExecution::Inline {
            code_operands: Vec::new(),
        };
        vec_push_budgeted(
            &mut effects.unread,
            UnreadReason::CodeRunnerInlineCode { tool },
            budget,
        )?;
        return Ok(());
    }

    // 2. Inline script(s): scan every word with `i += 1` (never skipping a
    //    word as an option's value; D-156). Any option outside the pure
    //    boolean set (`-n`/`-E`/`-r`/`-s`/`-u`/`-z` and their long names) and
    //    separate `-e`/`--expression` (whose script is inspected, never
    //    skipped) sets `uncertain = true` -> plain `Unread`.
    let mut expr_scripts: Vec<&str> = Vec::new();
    let mut positional: Vec<usize> = Vec::new();
    let mut uncertain = false;

    let mut i = 1usize;
    let mut dd = false;
    while i < unit.argv.len() {
        let Some(tok) = word_as_str_budgeted(&unit.argv[i], budget)? else {
            uncertain = true;
            i += 1;
            continue;
        };
        if dd || !tok.starts_with('-') || tok == "-" {
            vec_push_budgeted(&mut positional, i, budget)?;
            i += 1;
            continue;
        }
        if tok == "--" {
            dd = true;
            i += 1;
            continue;
        }
        if let Some(rest) = tok.strip_prefix("--") {
            budget.charge(rest.len().max(1) as u64)?;
            let (name, val) = match rest.split_once('=') {
                Some((n, v)) => (n, Some(v)),
                None => (rest, None),
            };
            if name == "expression" {
                if let Some(v) = val {
                    vec_push_budgeted(&mut expr_scripts, v, budget)?;
                } else if i + 1 < unit.argv.len() {
                    if let Some(s) = word_as_str_budgeted(&unit.argv[i + 1], budget)? {
                        vec_push_budgeted(&mut expr_scripts, s, budget)?;
                    } else {
                        uncertain = true;
                    }
                } else {
                    uncertain = true;
                }
            } else if val.is_some() || !is_sed_safe_bool_long(name) {
                uncertain = true;
            }
        } else {
            // Short option cluster `-...` (never breaks early on attached values).
            budget.charge(tok.len().max(1) as u64)?;
            for (byte_off, ch) in tok[1..].char_indices() {
                let at_end = 1 + byte_off + ch.len_utf8() >= tok.len();
                if ch == 'e' {
                    if at_end && i + 1 < unit.argv.len() {
                        if let Some(s) = word_as_str_budgeted(&unit.argv[i + 1], budget)? {
                            vec_push_budgeted(&mut expr_scripts, s, budget)?;
                        } else {
                            uncertain = true;
                        }
                    } else {
                        // Attached `-e...` or missing script operand: fail closed.
                        uncertain = true;
                    }
                } else if !is_sed_safe_bool_short(ch) {
                    uncertain = true;
                }
            }
        }
        i += 1;
    }

    if uncertain {
        let tool = charge_str_clone(tool_name, budget)?;
        effects.code = CodeExecution::Inline {
            code_operands: Vec::new(),
        };
        vec_push_budgeted(
            &mut effects.unread,
            UnreadReason::CodeRunnerInlineCode { tool },
            budget,
        )?;
        return Ok(());
    }

    if expr_scripts.is_empty() {
        let Some(sidx) = positional.first().copied() else {
            // No script operand at all -> cannot tell reliably -> Unread.
            let tool = charge_str_clone(tool_name, budget)?;
            effects.code = CodeExecution::Inline {
                code_operands: Vec::new(),
            };
            vec_push_budgeted(
                &mut effects.unread,
                UnreadReason::CodeRunnerInlineCode { tool },
                budget,
            )?;
            return Ok(());
        };
        let Some(script) = word_as_str_budgeted(&unit.argv[sidx], budget)? else {
            let tool = charge_str_clone(tool_name, budget)?;
            effects.code = CodeExecution::Inline {
                code_operands: Vec::new(),
            };
            vec_push_budgeted(
                &mut effects.unread,
                UnreadReason::CodeRunnerInlineCode { tool },
                budget,
            )?;
            return Ok(());
        };
        vec_push_budgeted(&mut expr_scripts, script, budget)?;
    }

    for script in expr_scripts {
        match inspect_sed_script(script, trigger_cmds, budget)? {
            SedParseOutcome::Safe => {}
            SedParseOutcome::Triggered | SedParseOutcome::Uncertain => {
                let tool = charge_str_clone(tool_name, budget)?;
                effects.code = CodeExecution::Inline {
                    code_operands: Vec::new(),
                };
                vec_push_budgeted(
                    &mut effects.unread,
                    UnreadReason::CodeRunnerInlineCode { tool },
                    budget,
                )?;
                return Ok(());
            }
        }
    }

    // No trigger fired: unknown-tool treatment (possible writer, every word
    // Path/ReadWrite, never Home-eligible).
    Ok(())
}

// ---------------------------------------------------------------------------
// Kind 6: DerivedDestinationWriter (§5, §6, §11 item 10, D-141, D-156)
// ---------------------------------------------------------------------------

fn classify_derived_destination_writer(
    unit: &CommandUnit,
    tool_name: &'static str,
    row: DerivedDestinationWriterRow,
    args_start: usize,
    effects: &mut ToolEffects,
    budget: &mut ComputeBudget,
) -> Result<(), Exhausted> {
    classify_derived_destination_writer_label(
        unit, tool_name, tool_name, row, args_start, effects, budget,
    )
}

fn classify_derived_destination_writer_label(
    unit: &CommandUnit,
    tool_name: &'static str,
    unread_label: &str,
    row: DerivedDestinationWriterRow,
    args_start: usize,
    effects: &mut ToolEffects,
    budget: &mut ComputeBudget,
) -> Result<(), Exhausted> {
    match row.trigger {
        DerivedDestinationTrigger::Always => {
            effects.derived_destinations = DerivedDestinations::Always;
            let tool = charge_str_clone(unread_label, budget)?;
            vec_push_budgeted(
                &mut effects.unread,
                UnreadReason::DerivedDestinations { tool },
                budget,
            )?;
        }
        DerivedDestinationTrigger::WhenSourceIsDir => {
            // P2 resolves `mv`'s source operands against `PathResolver` and
            // emits `Unread(DerivedDestinations)` only when a source is a dir.
            effects.derived_destinations = DerivedDestinations::WhenSourceIsDir;
        }
        DerivedDestinationTrigger::Flags(trigger_flags) => {
            let mut triggered = false;
            let mut old_style_tar_key = false;

            // For `tar`, old-style bundled key letters without leading `-`
            // (e.g. `tar xf a.tar`, `tar xzf a.tar.gz`) sit at `argv[args_start]`.
            // Per D-156, never skip following operands as key values.
            if tool_name == "tar"
                && args_start < unit.argv.len()
                && let Some(first_arg) = word_as_str_budgeted(&unit.argv[args_start], budget)?
                && !first_arg.is_empty()
                && !first_arg.starts_with('-')
            {
                old_style_tar_key = true;
                budget.charge(
                    (trigger_flags.len().max(1) as u64)
                        .saturating_mul(first_arg.len().max(1) as u64),
                )?;
                for ch in first_arg.chars() {
                    if trigger_flags.iter().any(|&f| {
                        f.len() == 2 && !f.starts_with("--") && f.chars().nth(1) == Some(ch)
                    }) {
                        triggered = true;
                        break;
                    }
                }
            }

            if !triggered {
                let mut prev_may_consume_next = false;
                for arg in &unit.argv[args_start..] {
                    let Some(tok) = word_as_str_budgeted(arg, budget)? else {
                        let raw = arg.literal_bytes();
                        budget.charge(
                            (trigger_flags.len().max(1) as u64)
                                .saturating_mul(raw.len().max(1) as u64),
                        )?;
                        if raw.starts_with(b"-") && raw != b"-" {
                            if trigger_flags
                                .iter()
                                .any(|&f| matches_flag_trigger_raw(raw, f))
                            {
                                triggered = true;
                                break;
                            }
                            prev_may_consume_next =
                                !(raw.starts_with(b"--") && raw.contains(&b'='));
                        } else {
                            prev_may_consume_next = false;
                        }
                        continue;
                    };
                    if tok == "--" {
                        if !prev_may_consume_next && !old_style_tar_key {
                            break;
                        }
                        prev_may_consume_next = false;
                        continue;
                    }
                    if !tok.starts_with('-') || tok == "-" {
                        prev_may_consume_next = false;
                        continue;
                    }
                    if matches_derived_writer_flag(tok, trigger_flags, budget)? {
                        triggered = true;
                        break;
                    }
                    prev_may_consume_next = !(tok.starts_with("--") && tok.contains('='));
                }
            }

            if triggered {
                effects.derived_destinations = DerivedDestinations::Always;
                let tool = charge_str_clone(unread_label, budget)?;
                vec_push_budgeted(
                    &mut effects.unread,
                    UnreadReason::DerivedDestinations { tool },
                    budget,
                )?;
            }
        }
    }
    Ok(())
}

/// Matches a `DerivedDestinationWriter` trigger flag (`cp`: `-R`/`-r`/`-a`/
/// `--recursive`/`--archive`; `tar`: `-x`/`--extract`/`--get`) against one
/// dashed token without modelling option arities (D-156):
/// - short trigger matches any letter in a short-option cluster;
/// - long trigger matches exact `--name`/`--name=val` and GNU `getopt_long`
///   prefix abbreviations (`!name.is_empty() && l.starts_with(name)`).
fn matches_derived_writer_flag(
    tok: &str,
    flags: &[&str],
    budget: &mut ComputeBudget,
) -> Result<bool, Exhausted> {
    budget.charge((flags.len().max(1) as u64).saturating_mul(tok.len().max(1) as u64))?;
    if let Some(rest) = tok.strip_prefix("--") {
        let name = rest.split('=').next().unwrap_or(rest);
        if name.is_empty() {
            return Ok(false);
        }
        return Ok(flags
            .iter()
            .any(|&f| f.strip_prefix("--").is_some_and(|l| l.starts_with(name))));
    }
    if let Some(cluster) = tok.strip_prefix('-')
        && !cluster.is_empty()
    {
        return Ok(cluster.chars().any(|ch| {
            flags
                .iter()
                .any(|&f| f.len() == 2 && !f.starts_with("--") && f.chars().nth(1) == Some(ch))
        }));
    }
    Ok(false)
}

// ---------------------------------------------------------------------------
// Public P3 entry point 2: `check_git_selection` (§6, §8, CR-12)
// ---------------------------------------------------------------------------

/// Runs CR-12 Git selection checks on `git show`/`cat-file`/`log`/`diff`:
/// committed credential names, credential-ancestor pathspecs, pathspec
/// magic/exclusion (`StoreHit`), and active wildcard pathspecs
/// (`Unread(GitWildcardPathspec)`), plus wildcard pathspec checks on
/// `git status` and `git ls-files`.
///
/// **Owned by:** P3 · **Contract:** §6, §8.
pub(crate) fn check_git_selection(
    unit: &CommandUnit,
    effects: &ToolEffects,
    folds: &FoldRules,
    budget: &mut ComputeBudget,
) -> GitSelectionOutcome {
    let mut results = Vec::new();
    let res = git::check_git_selection_into_impl(unit, effects, folds, &mut results, budget);
    GitSelectionOutcome {
        results,
        exhausted: res.err(),
    }
}

/// Sink variant of [`check_git_selection`] that appends established results
/// directly into `out` (reserving slots before checking each operand) so every
/// earlier `StoreHit` / `Unread(GitWildcardPathspec)` remains in `out` if a
/// later operand returns `Err(Exhausted)` (§6, §8, D-153).
pub(crate) fn check_git_selection_into(
    unit: &CommandUnit,
    effects: &ToolEffects,
    folds: &FoldRules,
    out: &mut Vec<PartResult>,
    budget: &mut ComputeBudget,
) -> Result<(), Exhausted> {
    git::check_git_selection_into_impl(unit, effects, folds, out, budget)
}
